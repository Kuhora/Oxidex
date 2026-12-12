use std::{ops::ControlFlow, pin::pin};

use futures_util::TryStreamExt;
use tokio_postgres::{Client, SimpleQueryMessage, Statement};

use super::codec::{self, Fault, Parameter, Raw};
use super::*;
use crate::SessionManager;

enum Failure {
    Driver(tokio_postgres::Error),
    InvalidParameters,
    Protocol,
    Stopped,
}

impl From<tokio_postgres::Error> for Failure {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Driver(error)
    }
}

type Step = Result<(), Failure>;

impl SessionManager {
    /// Run a single attempt on an already connected session. The callback
    /// must return promptly. Break or dropping the future retires an unfinished
    /// connection. Admission errors produce no events. Read Terminal for SQL status.
    pub async fn execute(
        &self,
        request: ExecutionRequest,
        mut consume: impl FnMut(ExecutionEvent) -> ControlFlow<()> + Send,
    ) -> Result<(), ExecutionError> {
        logging::require_filter()?;
        let ceiling = ExecutionOptions::default();
        if request.options.max_rows() > ceiling.max_rows()
            || request.options.max_bytes() > ceiling.max_bytes()
        {
            return Err(ExecutionError::InvalidOptions);
        }
        let sql = match &request.sql {
            Sql::Statement { sql, .. } | Sql::Script(sql) => sql,
        };
        if sql.contains('\0') || sql.len() > i32::MAX as usize - 64 {
            return Err(ExecutionError::InvalidSql);
        }
        let mut guard = self.admit_execution(request.session_id)?;
        let mut output = Output {
            consume: &mut consume,
            query_id: guard.query,
            request_id: request.request_id,
            command: CommandIndex(0),
            options: request.options,
            width: None,
            rows: 0,
            remaining: request.options.max_bytes(),
            truncated: false,
        };
        if output.emit(ExecutionEventKind::Started).is_err() {
            guard.synchronized = true; // Nothing submitted.
            return Err(ExecutionError::ConsumerStopped);
        }
        let result = match &request.sql {
            Sql::Statement { sql, parameters } => {
                statement(guard.client(), sql, parameters, &mut output).await
            }
            Sql::Script(sql) => script(guard.client(), sql, &mut output).await,
        };
        let outcome = match result {
            Ok(()) => ExecutionOutcome::Succeeded,
            Err(Failure::Stopped) => return Err(ExecutionError::ConsumerStopped),
            Err(Failure::InvalidParameters) => {
                ExecutionOutcome::Failed(ExecutionError::InvalidParameters)
            }
            Err(Failure::Driver(error)) if error.as_db_error().is_some() => {
                let state = error.code().and_then(|code| SqlState::parse(code.code()));
                ExecutionOutcome::Failed(ExecutionError::ServerRejected(state))
            }
            Err(Failure::Driver(error)) if error.is_closed() => {
                ExecutionOutcome::Unknown(UnknownReason::TransportLost)
            }
            Err(Failure::Driver(_) | Failure::Protocol) => {
                ExecutionOutcome::Unknown(UnknownReason::ProtocolLost)
            }
        };
        // Errors can arrive before ReadyForQuery. Dropping a named statement
        // also queues Close+Sync. Fence both cases before permitting reuse.
        guard.synchronized = match outcome {
            ExecutionOutcome::Succeeded if request.sql.mode() == ExecutionMode::Script => true,
            ExecutionOutcome::Succeeded | ExecutionOutcome::Failed(_) => matches!(
                tokio::time::timeout(Duration::from_secs(5), guard.client().check_connection())
                    .await,
                Ok(Ok(()))
            ),
            _ => false,
        };
        output
            .emit(ExecutionEventKind::Terminal(outcome))
            .map_err(|_| ExecutionError::ConsumerStopped)
    }
}

struct Output<'a> {
    consume: &'a mut (dyn FnMut(ExecutionEvent) -> ControlFlow<()> + Send),
    query_id: QueryId,
    request_id: RequestId,
    command: CommandIndex,
    options: ExecutionOptions,
    width: Option<usize>,
    rows: usize,
    remaining: usize,
    truncated: bool,
}

impl Output<'_> {
    fn emit(&mut self, kind: ExecutionEventKind) -> Step {
        let event = ExecutionEvent {
            query_id: self.query_id,
            request_id: self.request_id,
            kind,
        };
        match (self.consume)(event) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(Failure::Stopped),
        }
    }

    fn describe(&mut self, columns: ResultColumns) -> Step {
        if self.width.is_some() {
            return Err(Failure::Protocol);
        }
        self.width = Some(match &columns {
            ResultColumns::Statement(cols) => cols.len(),
            ResultColumns::Script(cols) => cols.len(),
        });
        self.emit(ExecutionEventKind::Described {
            command: self.command,
            columns,
        })
    }

    fn complete(&mut self, driver_count: Option<u64>) -> Step {
        self.emit(ExecutionEventKind::CommandComplete {
            command: self.command,
            completion: CommandCompletion { driver_count },
        })?;
        self.command.0 = self.command.0.checked_add(1).ok_or(Failure::Protocol)?;
        self.width = None;
        self.rows = 0;
        self.remaining = self.options.max_bytes();
        self.truncated = false;
        Ok(())
    }

    fn truncate(&mut self, reason: Truncation) -> Step {
        self.truncated = true;
        self.emit(ExecutionEventKind::Truncated {
            command: self.command,
            reason,
        })
    }

    fn row(
        &mut self,
        width: usize,
        mut field: impl FnMut(usize, &mut usize) -> Result<Value, Fault>,
    ) -> Step {
        if self.width != Some(width) {
            return Err(Failure::Protocol);
        }
        if self.truncated {
            return Ok(());
        }
        if self.rows == self.options.max_rows() {
            return self.truncate(Truncation::RowBudget);
        }
        let mut values = Vec::with_capacity(width);
        for index in 0..width {
            values.push(match field(index, &mut self.remaining) {
                Ok(value) => value,
                Err(Fault::Invalid(issue)) => Value::Undecodable(issue),
                Err(Fault::Limit) => return self.truncate(Truncation::ByteBudget),
            });
        }
        self.rows += 1;
        let rows =
            RowBatch::new(vec![values], width, self.options).map_err(|_| Failure::Protocol)?;
        self.emit(ExecutionEventKind::Batch {
            command: self.command,
            rows,
        })
    }
}

fn columns(statement: &Statement) -> ResultColumns {
    ResultColumns::Statement(
        statement
            .columns()
            .iter()
            .map(|column| {
                let ty = column.type_();
                StatementColumn {
                    name: ColumnName(column.name().into()),
                    data_type: PgType {
                        oid: ty.oid(),
                        schema: ty.schema().into(),
                        name: ty.name().into(),
                    },
                    type_modifier: column.type_modifier(),
                    table_oid: column.table_oid(),
                    column_id: column.column_id(),
                }
            })
            .collect(),
    )
}

async fn statement(
    client: &Client,
    sql: &str,
    parameters: &[Value],
    output: &mut Output<'_>,
) -> Step {
    use std::error::Error;
    let prepared = client.prepare(sql).await?;
    if prepared.params().len() != parameters.len() {
        return Err(Failure::InvalidParameters);
    }
    let rows = client
        .query_raw(&prepared, parameters.iter().map(Parameter))
        .await
        .map_err(|error| {
            if error
                .source()
                .and_then(|e| e.downcast_ref::<ExecutionError>())
                == Some(&ExecutionError::InvalidParameters)
            {
                Failure::InvalidParameters
            } else {
                Failure::Driver(error)
            }
        })?;
    let mut rows = pin!(rows);
    if !prepared.columns().is_empty() {
        output.describe(columns(&prepared))?;
    }
    loop {
        let row = match rows.try_next().await {
            Ok(Some(row)) => row,
            Ok(None) => return output.complete(rows.rows_affected()),
            Err(error) => {
                // A deferred error can follow CommandComplete but precede ReadyForQuery.
                if let Some(count) = rows.rows_affected() {
                    output.complete(Some(count))?;
                }
                return Err(error.into());
            }
        };
        // The driver collapses NoData and a zero-column RowDescription.
        if output.width.is_none() {
            output.describe(columns(&prepared))?;
        }
        output.row(row.len(), |i, remaining| {
            match row.try_get::<_, Option<Raw<'_>>>(i) {
                Ok(None) => Ok(Value::Null),
                Ok(Some(raw)) => codec::decode(row.columns()[i].type_(), raw.0, remaining),
                Err(_) => Err(Fault::Invalid(DecodeIssue::InvalidEncoding)),
            }
        })?;
    }
}

async fn script(client: &Client, sql: &str, output: &mut Output<'_>) -> Step {
    let mut stream = pin!(client.simple_query_raw(sql).await?);
    while let Some(message) = stream.try_next().await? {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                output.describe(ResultColumns::Script(
                    columns
                        .iter()
                        .map(|col| ColumnName(col.name().into()))
                        .collect(),
                ))?;
            }
            SimpleQueryMessage::Row(row) => {
                output.row(row.len(), |i, remaining| match row.try_get(i) {
                    Ok(None) => Ok(Value::Null),
                    Ok(Some(text)) => {
                        codec::charge(remaining, text.len())?;
                        Ok(Value::ScriptField(text.to_owned()))
                    }
                    Err(_) => Err(Fault::Invalid(DecodeIssue::InvalidEncoding)),
                })?
            }
            SimpleQueryMessage::CommandComplete(count) => output.complete(Some(count))?,
            _ => return Err(Failure::Protocol),
        }
    }
    if output.width.is_some() {
        return Err(Failure::Protocol);
    }
    Ok(())
}
