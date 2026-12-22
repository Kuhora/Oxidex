//! Single producer. The driver remains polled after display limits are hit.
use super::{
    codec::Fault,
    executor::{Failure, Step},
    *,
};
use tokio::sync::mpsc;

const MAX_COMMANDS: u64 = 128;
const MAX_COLUMNS: usize = 2048;
const DESCRIPTION_BYTES: usize = 256 * 1024;
const METADATA_BYTES: usize = 1024 * 1024;
const EXECUTION_ROWS: usize = 4096;
const EXECUTION_BYTES: usize = 32 * 1024 * 1024;
const STALL: Duration = Duration::from_secs(5);

pub(super) struct Output {
    tx: mpsc::Sender<ExecutionEventKind>,
    control: Control,
    pending: Option<ExecutionEventKind>,
    pub(super) incomplete: bool,
    options: ExecutionOptions,
    command: CommandIndex,
    width: Option<usize>,
    rows: usize,
    remaining: usize,
    truncated: bool,
    batch: Vec<Vec<Value>>,
    batch_bytes: usize,
    metadata_left: usize,
    total_left: usize,
    rows_left: usize,
    until_yield: usize,
    pub(super) omitted: Option<(CommandIndex, Omission)>,
}

impl Output {
    pub(super) fn new(
        tx: mpsc::Sender<ExecutionEventKind>,
        options: ExecutionOptions,
        control: Control,
    ) -> Self {
        Self {
            tx,
            control,
            pending: None,
            incomplete: false,
            options,
            command: CommandIndex(0),
            width: None,
            rows: 0,
            remaining: options.max_bytes(),
            truncated: false,
            batch: Vec::new(),
            batch_bytes: 0,
            metadata_left: METADATA_BYTES,
            total_left: EXECUTION_BYTES,
            rows_left: EXECUTION_ROWS,
            until_yield: 100,
            omitted: None,
        }
    }

    // One driver buffer can contain many messages, including discarded rows.
    async fn cooperate(&mut self) {
        self.until_yield -= 1;
        if self.until_yield == 0 {
            self.until_yield = 100;
            tokio::task::yield_now().await;
        }
    }

    pub(super) fn described(&self) -> bool {
        self.width.is_some()
    }

    fn omit(&mut self, reason: Omission) {
        self.omitted.get_or_insert((self.command, reason));
    }

    async fn emit(&mut self, kind: ExecutionEventKind) -> Step {
        if self.omitted.is_some() {
            return Ok(());
        }
        // Keep ownership across await. Shutdown may drop this future at any poll.
        if self.pending.is_some() {
            self.omit(Omission::Interrupted);
            return Ok(());
        }
        self.pending = Some(kind);
        let permit = tokio::select! {
            biased;
            permit = self.tx.reserve() => permit.map_err(|_| Failure::Stopped)?,
            _ = self.control.wait() => return Ok(()),
            _ = tokio::time::sleep(STALL) => {
                self.pending = None;
                self.omitted = Some((self.command, Omission::ConsumerStalled));
                return Ok(());
            }
        };
        permit.send(self.pending.take().expect("pending event"));
        Ok(())
    }

    // The completion record can carry one final event without waiting on the queue.
    pub(super) fn tail(&mut self) -> Option<ExecutionEventKind> {
        if let Some(event) = self.pending.take() {
            if !self.batch.is_empty() {
                self.omit(Omission::Interrupted);
            }
            return Some(event);
        }
        if self.batch.is_empty() || self.omitted.is_some() {
            return None;
        }
        Some(ExecutionEventKind::Batch {
            command: self.command,
            rows: RowBatch(std::mem::take(&mut self.batch)),
        })
    }

    // Size labels before copying anything out of the driver.
    pub(super) async fn describe(
        &mut self,
        width: usize,
        sizes: impl Iterator<Item = usize>,
        build: impl FnOnce() -> ResultColumns,
    ) -> Step {
        if self.width.is_some() {
            return Err(Failure::Protocol);
        }
        self.width = Some(width);
        if self.omitted.is_some() {
            return Ok(());
        }
        if self.command.0 >= MAX_COMMANDS {
            self.omit(Omission::CommandLimit);
            return Ok(());
        }
        let mut sizes = sizes;
        let Some(bytes) = sizes
            .try_fold(0usize, usize::checked_add)
            .filter(|&n| width <= MAX_COLUMNS && n <= DESCRIPTION_BYTES.min(self.metadata_left))
        else {
            self.omit(Omission::MetadataLimit);
            return Ok(());
        };
        self.metadata_left -= bytes;
        self.emit(ExecutionEventKind::Described {
            command: self.command,
            columns: build(),
        })
        .await
    }

    pub(super) async fn flush(&mut self) -> Step {
        if self.batch.is_empty() {
            return Ok(());
        }
        let rows = RowBatch::new(
            std::mem::take(&mut self.batch),
            self.width.ok_or(Failure::Protocol)?,
            self.options,
        )
        .map_err(|_| Failure::Protocol)?;
        self.batch_bytes = 0;
        self.emit(ExecutionEventKind::Batch {
            command: self.command,
            rows,
        })
        .await
    }

    pub(super) async fn complete(&mut self, driver_count: Option<u64>) -> Step {
        let prior = self.incomplete;
        self.incomplete = true;
        self.cooperate().await;
        self.flush().await?;
        if self.command.0 >= MAX_COMMANDS {
            self.omit(Omission::CommandLimit);
        }
        self.emit(ExecutionEventKind::CommandComplete {
            command: self.command,
            completion: CommandCompletion { driver_count },
        })
        .await?;
        self.command.0 = self.command.0.checked_add(1).ok_or(Failure::Protocol)?;
        self.width = None;
        self.rows = 0;
        self.remaining = self.options.max_bytes();
        self.truncated = false;
        self.incomplete = prior;
        Ok(())
    }

    async fn truncate(&mut self, reason: Truncation) -> Step {
        self.flush().await?;
        self.truncated = true;
        self.incomplete = true;
        self.emit(ExecutionEventKind::Truncated {
            command: self.command,
            reason,
        })
        .await
    }

    pub(super) async fn row(
        &mut self,
        width: usize,
        mut field: impl FnMut(usize, &mut usize) -> Result<Value, Fault>,
    ) -> Step {
        self.cooperate().await;
        if self.width != Some(width) {
            return Err(Failure::Protocol);
        }
        if self.truncated || self.omitted.is_some() {
            return Ok(());
        }
        if self.pending.is_some() {
            self.omit(Omission::Interrupted);
            return Ok(());
        }
        if self.rows == self.options.max_rows() {
            return self.truncate(Truncation::RowBudget).await;
        }
        // Even an empty string or a NULL occupies a Value slot. One row
        // can be held while a previous full batch awaits channel capacity.
        let base = width
            .checked_mul(size_of::<Value>())
            .and_then(|n| n.checked_add(size_of::<Vec<Value>>()))
            .ok_or(Failure::Protocol)?;
        if self.rows_left == 0 || base > self.total_left {
            return self.truncate(Truncation::ExecutionBudget).await;
        }
        let batch_limit = MAX_BATCH_BYTES.checked_sub(base).ok_or(Failure::Protocol)?;
        let execution_limit = self.total_left - base;
        let allowance = self.remaining.min(batch_limit).min(execution_limit);
        let mut left = allowance;
        let mut values = Vec::with_capacity(width);
        for index in 0..width {
            values.push(match field(index, &mut left) {
                Ok(value) => value,
                Err(Fault::Invalid(issue)) => Value::Undecodable(issue),
                Err(Fault::Limit) => {
                    let reason = if allowance == self.remaining {
                        Truncation::ByteBudget
                    } else if allowance == execution_limit {
                        Truncation::ExecutionBudget
                    } else {
                        Truncation::BatchBytes
                    };
                    return self.truncate(reason).await;
                }
            });
        }
        let payload = allowance - left;
        let bytes = base + payload;
        if bytes > MAX_BATCH_BYTES - self.batch_bytes {
            self.flush().await?;
            if self.omitted.is_some() {
                return Ok(());
            }
        }
        self.rows += 1;
        self.rows_left -= 1;
        self.remaining -= payload;
        self.total_left -= bytes;
        self.batch_bytes += bytes;
        self.batch.push(values);
        if self.batch.len() == self.options.batch_rows() || self.batch_bytes == MAX_BATCH_BYTES {
            self.flush().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExecutionEventKind as Event;
    use futures_util::FutureExt;

    async fn described(width: usize) -> (Output, mpsc::Receiver<Event>) {
        let (tx, mut rx) = mpsc::channel(1);
        let mut out = Output::new(
            tx,
            ExecutionOptions::default(),
            Control::new(Duration::from_secs(60)).unwrap(),
        );
        assert!(
            out.describe(
                width,
                [width * size_of::<ScriptColumn>()].into_iter(),
                || {
                    ResultColumns::Script(
                        (0..width)
                            .map(|_| ScriptColumn {
                                name: ColumnName(vec![]),
                                oid: 25,
                                type_modifier: -1,
                                builtin_type: None,
                            })
                            .collect(),
                    )
                }
            )
            .await
            .is_ok()
        );
        assert!(matches!(rx.recv().await, Some(Event::Described { .. })));
        (out, rx)
    }

    #[tokio::test]
    async fn producer_checks_description_width_and_whole_metadata_budget_before_copying() {
        let (mut out, mut rx) = described(1).await;
        assert!(out.row(2, |_, _| unreachable!()).await.is_err());
        assert!(
            out.describe(1, [0].into_iter(), || unreachable!())
                .await
                .is_err()
        );
        assert!(out.complete(None).await.is_ok());
        rx.recv().await.unwrap();
        assert!(out.row(1, |_, _| unreachable!()).await.is_err());
        for (width, sizes) in [
            (MAX_COLUMNS + 1, vec![1]),
            (1, vec![usize::MAX, 1]),
            (1, vec![DESCRIPTION_BYTES + 1]),
        ] {
            let (tx, _rx) = mpsc::channel(1);
            let mut limited = Output::new(
                tx,
                ExecutionOptions::default(),
                Control::new(Duration::from_secs(60)).unwrap(),
            );
            assert!(
                limited
                    .describe(width, sizes.into_iter(), || unreachable!())
                    .await
                    .is_ok()
            );
            assert_eq!(
                limited.omitted,
                Some((CommandIndex(0), Omission::MetadataLimit))
            );
        }
        let (tx, mut rx) = mpsc::channel(1);
        let mut out = Output::new(
            tx,
            ExecutionOptions::default(),
            Control::new(Duration::from_secs(60)).unwrap(),
        );
        for _ in 0..4 {
            assert!(
                out.describe(
                    1,
                    [DESCRIPTION_BYTES].into_iter(),
                    || ResultColumns::Script(vec![ScriptColumn {
                        name: ColumnName(vec![0; DESCRIPTION_BYTES - size_of::<ScriptColumn>()]),
                        oid: 25,
                        type_modifier: -1,
                        builtin_type: None,
                    }])
                )
                .await
                .is_ok()
            );
            rx.recv().await.unwrap();
            assert!(out.complete(None).await.is_ok());
            rx.recv().await.unwrap();
        }
        assert!(
            out.describe(1, [1].into_iter(), || unreachable!())
                .await
                .is_ok()
        );
        assert_eq!(
            out.omitted,
            Some((CommandIndex(4), Omission::MetadataLimit))
        );
    }

    #[tokio::test]
    async fn empty_and_null_cells_still_consume_structure_budget() {
        let (mut out, mut rx) = described(MAX_COLUMNS).await;
        let size = MAX_COLUMNS * size_of::<Value>() + size_of::<Vec<Value>>();
        let mut delivered = 0;
        let producer = async {
            for _ in 0..1000 {
                assert!(
                    out.row(MAX_COLUMNS, |index, _| Ok(if index % 2 == 0 {
                        Value::Null
                    } else {
                        Value::Text(String::new())
                    }))
                    .await
                    .is_ok()
                );
            }
            assert!(out.complete(None).await.is_ok());
        };
        let consumer = async {
            let mut truncated = false;
            while let Some(event) = rx.recv().await {
                match event {
                    Event::Batch { rows, .. } => {
                        assert!(!truncated);
                        assert!(rows.rows().len() * size <= MAX_BATCH_BYTES);
                        delivered += rows.rows().len();
                    }
                    Event::Truncated {
                        reason: Truncation::ExecutionBudget,
                        ..
                    } => {
                        assert!(!truncated);
                        truncated = true;
                    }
                    Event::CommandComplete { .. } => {
                        assert!(truncated);
                        break;
                    }
                    _ => panic!("unexpected event"),
                }
            }
        };
        tokio::join!(producer, consumer);
        assert_eq!(delivered, EXECUTION_BYTES / size);
    }

    #[tokio::test]
    async fn full_channel_stops_polling_with_one_building_batch_and_one_lookahead() {
        let (mut out, mut rx) = described(1).await;
        let base = size_of::<Vec<Value>>() + size_of::<Value>();
        let len = MAX_BATCH_BYTES - base - 1;
        let decoded = std::cell::Cell::new(0usize);
        let producer = async {
            for n in 0..4 {
                assert!(
                    out.row(1, |_, remaining| {
                        decoded.set(decoded.get() + 1);
                        codec::charge(remaining, len)?;
                        Ok(Value::Bytea(vec![n; len]))
                    })
                    .await
                    .is_ok()
                );
            }
            assert!(out.flush().await.is_ok());
        };
        tokio::pin!(producer);
        for _ in 0..3 {
            assert!(producer.as_mut().now_or_never().is_none());
        }
        assert_eq!(rx.len(), 1);
        assert_eq!(decoded.get(), 3);
        assert!(decoded.get() * (len + base) <= MAX_PENDING_BYTES);
        let consumer = async {
            for n in 0..4 {
                let Event::Batch { rows, .. } = rx.recv().await.unwrap() else {
                    panic!("missing batch")
                };
                assert!(
                    matches!(rows.rows()[0].as_slice(),[Value::Bytea(b)] if b[0]==n && b.len()==len)
                );
            }
        };
        tokio::join!(producer, consumer);
        assert_eq!(decoded.get(), 4);
    }

    #[tokio::test]
    async fn oversized_array_rejected_before_allocating_decoded_elements() {
        use bytes::{BufMut, BytesMut};
        use tokio_postgres::types::Type;
        let count = MAX_BATCH_BYTES / size_of::<Value>() + 1;
        let mut array = BytesMut::new();
        for n in [1, 1, 23, count as i32, 1] {
            array.put_i32(n);
        }
        array.resize(20 + count * 4, 255);
        let (mut out, mut rx) = described(1).await;
        assert!(
            out.row(1, |_, left| codec::decode(&Type::INT4_ARRAY, &array, left))
                .await
                .is_ok()
        );
        assert!(matches!(
            rx.recv().await,
            Some(Event::Truncated {
                reason: Truncation::BatchBytes,
                ..
            })
        ));
        assert_eq!(out.rows, 0);
    }
}
