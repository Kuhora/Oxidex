use super::*;
use csv::{Decoder, Position, encode_record};
use tokio::sync::mpsc;

#[path = "transfer_csv.rs"]
mod csv;

pub const CSV_CHUNK_BYTES: usize = 64 * 1024;

pub enum CsvData {
    Import(mpsc::Receiver<Vec<u8>>),
    Export(mpsc::Sender<Vec<u8>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvIssue {
    pub record: u64,
    pub line: u64,
    pub column: u16,
}

struct Column {
    name: String,
    quoted: String,
    kind: u32,
}

const COLUMNS: &str = "
SELECT attname::text, pg_catalog.quote_ident(attname), atttypid, attgenerated <> '', attidentity = 'a', atttypmod
FROM pg_catalog.pg_attribute
WHERE attrelid = $1 AND attnum > 0 AND NOT attisdropped
ORDER BY attnum";

impl SessionManager {
    /// Start a CSV transfer on an idle, authorized Explorer session.
    pub fn transfer_csv(
        &self,
        session: crate::SessionId,
        relation: u32,
        data: CsvData,
        issue: oneshot::Sender<CsvIssue>,
    ) -> Result<ExecutionStream, ExecutionError> {
        if relation == 0 {
            return Err(ExecutionError::Unsupported);
        }
        self.start(
            session,
            RequestId(std::num::NonZeroU64::MIN),
            ExecutionOptions::new(Duration::from_secs(300), 1, 262144, 1)?,
            Work::Csv {
                relation,
                data,
                issue,
            },
        )
    }
}

pub(super) async fn run(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    relation: u32,
    data: CsvData,
    issue: oneshot::Sender<CsvIssue>,
) -> Step {
    if guard.previous_transaction != TransactionState::Idle {
        return Err(Failure::Unsupported);
    }
    let client = guard.client();
    let import = matches!(data, CsvData::Import(_));
    let begin = if import {
        "BEGIN ISOLATION LEVEL READ COMMITTED READ WRITE"
    } else {
        "BEGIN ISOLATION LEVEL READ COMMITTED READ ONLY"
    };
    phase(guard, report, Submission::Execute, async {
        Ok(client.batch_execute(begin).await?)
    })
    .await?;
    let mut location = None;
    let result = async {
        let name = browse::locked_table(guard, report, relation).await?;
        let (columns, utf8) = phase(guard, report, Submission::Execute, async {
            let rows = client.query(COLUMNS, &[&relation]).await?;
            let utf8 = client
                .query_one(
                    "SELECT pg_catalog.current_setting('server_encoding') = 'UTF8'",
                    &[],
                )
                .await?;
            Ok((rows, utf8.try_get::<_, bool>(0)?))
        })
        .await?;
        if !utf8 || columns.is_empty() {
            return Err(Failure::Unsupported);
        }
        let columns = columns
            .into_iter()
            .map(|row| {
                let kind = row.try_get::<_, u32>(2)?;
                if !matches!(kind, 16 | 20 | 21 | 23 | 25 | 1700)
                    || (kind == 1700 && row.try_get::<_, i32>(5)? != -1)
                    || (import && (row.try_get::<_, bool>(3)? || row.try_get::<_, bool>(4)?))
                {
                    return Err(Failure::Unsupported);
                }
                Ok(Column {
                    name: row.try_get(0)?,
                    quoted: row.try_get(1)?,
                    kind,
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        match data {
            CsvData::Import(input) => {
                insert(guard, report, input, &name, &columns, &mut location).await
            }
            CsvData::Export(output) => select(guard, report, output, &name, &columns).await,
        }
    }
    .await;
    if let Some(Position {
        record,
        line,
        column,
    }) = location
    {
        let _ = issue.send(CsvIssue {
            record,
            line,
            column,
        });
    }
    if guard.control.current().is_some() {
        return match result {
            Err(Failure::Unconfirmed(origin)) => Err(Failure::Unconfirmed(origin)),
            _ => Err(Failure::Protocol),
        };
    }
    let result = if guard.encoding_changed() {
        Err(Failure::Protocol)
    } else {
        result
    };
    if import && result.is_ok() {
        return phase(guard, report, Submission::Execute, async {
            Ok(client.batch_execute("COMMIT").await?)
        })
        .await
        .map_err(|error| match error {
            Failure::BeforeSubmission(_) => Failure::Protocol,
            error => error,
        });
    }
    // A local parse error or confirmed SQL failure still requires rollback before reuse.
    tokio::time::timeout(Duration::from_secs(5), client.batch_execute("ROLLBACK"))
        .await
        .map_err(|_| Failure::Protocol)?
        .map_err(|_| Failure::Protocol)?;
    result
}

async fn insert(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    mut input: mpsc::Receiver<Vec<u8>>,
    name: &str,
    columns: &[Column],
    location: &mut Option<Position>,
) -> Step {
    let names = columns
        .iter()
        .map(|column| column.quoted.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let values = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let cast = match column.kind {
                16 => "bool",
                20 => "int8",
                21 => "int2",
                23 => "int4",
                1700 => "numeric",
                _ => "text",
            };
            format!("${}::pg_catalog.text::pg_catalog.{cast}", index + 1)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("INSERT INTO {name} ({names}) VALUES ({values})");
    let client = guard.client();
    let statement = phase(guard, report, Submission::Prepare, async {
        Ok(client.prepare(&sql).await?)
    })
    .await?;
    let mut decoder = Decoder::default();
    let mut records = 0_u64;
    loop {
        let chunk = tokio::select! {
            chunk = input.recv() => chunk.ok_or(Failure::Stopped)?,
            _ = guard.control.wait() => return Err(Failure::Protocol),
        };
        let end = chunk.is_empty();
        if chunk.len() > CSV_CHUNK_BYTES {
            return Err(Failure::Unsupported);
        }
        let mut bytes = chunk.into_iter();
        loop {
            let position = decoder.position();
            let row = if end {
                decoder.finish()
            } else if let Some(byte) = bytes.next() {
                decoder.push(byte)
            } else {
                break;
            }
            .map_err(|position| {
                *location = Some(position);
                Failure::InvalidParameters
            })?;
            if let Some(row) = row {
                records = records.saturating_add(1);
                if row.len() != columns.len() {
                    *location = Some(Position {
                        column: (row.len().min(columns.len()) + 1) as u16,
                        ..position
                    });
                    return Err(Failure::InvalidParameters);
                }
                for (index, (value, column)) in row.iter().zip(columns).enumerate() {
                    let valid = if records == 1 {
                        value.as_deref() == Some(column.name.as_str())
                    } else {
                        value.as_deref().is_none_or(|text| match column.kind {
                            16 => matches!(text, "true" | "false" | "t" | "f"),
                            20 => text.parse::<i64>().is_ok(),
                            21 => text.parse::<i16>().is_ok(),
                            23 => text.parse::<i32>().is_ok(),
                            1700 => decimal(text),
                            _ => true,
                        })
                    };
                    if !valid {
                        *location = Some(Position {
                            column: (index + 1) as u16,
                            ..position
                        });
                        return Err(Failure::InvalidParameters);
                    }
                }
                if records > 1 {
                    let args = row
                        .iter()
                        .map(|value| value as &(dyn tokio_postgres::types::ToSql + Sync))
                        .collect::<Vec<_>>();
                    phase(guard, report, Submission::Execute, async {
                        let count = client.execute(&statement, &args).await?;
                        if count != 1 {
                            return Err(Failure::Unsupported);
                        }
                        Ok(())
                    })
                    .await?;
                }
            }
            if end {
                if records == 0 {
                    *location = Some(decoder.position());
                    return Err(Failure::InvalidParameters);
                }
                return Ok(());
            }
        }
    }
}

fn decimal(text: &str) -> bool {
    if matches!(text, "NaN" | "Infinity" | "-Infinity") {
        return true;
    }
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    (!whole.is_empty() || !fraction.is_empty())
        && whole.len() <= 131_072
        && fraction.len() <= 16_383
        && whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
}

async fn select(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    output: mpsc::Sender<Vec<u8>>,
    name: &str,
    columns: &[Column],
) -> Step {
    let names = columns
        .iter()
        .map(|column| format!("{}::pg_catalog.text", column.quoted))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT {names} FROM ONLY {name}");
    let client = guard.client();
    let mut rows = pin!(
        phase(guard, report, Submission::Execute, async {
            Ok(client.query_raw(&sql, std::iter::empty::<&str>()).await?)
        })
        .await?
    );
    let mut chunk = Vec::with_capacity(CSV_CHUNK_BYTES);
    buffer_record(
        guard,
        &output,
        &mut chunk,
        columns.iter().map(|column| Some(column.name.as_str())),
    )
    .await?;
    while let Some(row) = phase(guard, report, Submission::Execute, async {
        Ok(rows.as_mut().try_next().await?)
    })
    .await?
    {
        let values = (0..columns.len())
            .map(|index| row.try_get::<_, Option<&str>>(index))
            .collect::<Result<Vec<_>, _>>()?;
        buffer_record(guard, &output, &mut chunk, values).await?;
    }
    if !chunk.is_empty() {
        send_chunk(guard, &output, chunk).await?;
    }
    Ok(())
}

async fn buffer_record<'a>(
    guard: &ExecutionGuard,
    output: &mpsc::Sender<Vec<u8>>,
    chunk: &mut Vec<u8>,
    fields: impl IntoIterator<Item = Option<&'a str>>,
) -> Step {
    let record = encode_record(fields).ok_or(Failure::Unsupported)?;
    let mut remainder = record.as_slice();
    while !remainder.is_empty() {
        let available = (CSV_CHUNK_BYTES - chunk.len()).min(remainder.len());
        let (head, tail) = remainder.split_at(available);
        chunk.extend_from_slice(head);
        remainder = tail;
        if chunk.len() == CSV_CHUNK_BYTES {
            let ready = std::mem::replace(chunk, Vec::with_capacity(CSV_CHUNK_BYTES));
            send_chunk(guard, output, ready).await?;
        }
    }
    Ok(())
}

async fn send_chunk(
    guard: &ExecutionGuard,
    output: &mpsc::Sender<Vec<u8>>,
    bytes: Vec<u8>,
) -> Step {
    tokio::select! {
        sent = output.send(bytes) => sent.map_err(|_| Failure::Stopped),
        _ = guard.control.wait() => Err(Failure::Protocol),
    }
}
