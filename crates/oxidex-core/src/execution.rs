//! PostgreSQL execution requests and events. These types perform no database I/O.

use std::{
    fmt,
    num::NonZeroU64,
    time::{Duration, Instant},
};

use thiserror::Error;

use crate::SessionId;

/// Correlates one execution attempt. The caller assigns unique IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryId(pub NonZeroU64);

/// Correlates a caller request independently of the execution it addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestId(pub NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionMode {
    Statement,
    Script,
}

/// Script has no bind parameters. The caller chooses the protocol explicitly.
pub enum Sql {
    Statement { sql: String, parameters: Vec<Value> },
    Script(String),
}

impl Sql {
    pub fn mode(&self) -> ExecutionMode {
        match self {
            Self::Statement { .. } => ExecutionMode::Statement,
            Self::Script(_) => ExecutionMode::Script,
        }
    }
}

#[derive(Debug)]
pub struct ExecutionRequest {
    pub request_id: RequestId,
    pub query_id: QueryId,
    pub session_id: SessionId,
    pub sql: Sql,
    pub options: ExecutionOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionOptions {
    timeout: Duration,
    max_rows: usize,
    max_bytes: usize,
    batch_rows: usize,
}

impl Default for ExecutionOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_rows: 1_000,
            max_bytes: 16 * 1024 * 1024,
            batch_rows: 100,
        }
    }
}

impl ExecutionOptions {
    /// The row and byte budgets apply separately to each result set.
    pub fn new(
        timeout: Duration,
        max_rows: usize,
        max_bytes: usize,
        batch_rows: usize,
    ) -> Result<Self, ExecutionError> {
        if timeout.is_zero()
            || Instant::now().checked_add(timeout).is_none()
            || max_rows == 0
            || max_bytes == 0
            || !(1..=100.min(max_rows)).contains(&batch_rows)
        {
            return Err(ExecutionError::InvalidOptions);
        }
        Ok(Self {
            timeout,
            max_rows,
            max_bytes,
            batch_rows,
        })
    }

    pub fn timeout(self) -> Duration {
        self.timeout
    }
    pub fn max_rows(self) -> usize {
        self.max_rows
    }
    pub fn max_bytes(self) -> usize {
        self.max_bytes
    }
    pub fn batch_rows(self) -> usize {
        self.batch_rows
    }
}

/// Zero-based command position in the observed protocol stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommandIndex(pub u64);

#[derive(Debug)]
pub enum ResultColumns {
    Statement(Vec<StatementColumn>),
    Script(Vec<ColumnName>),
}

pub struct ColumnName(pub String);

#[derive(Debug)]
pub struct StatementColumn {
    pub name: ColumnName,
    pub data_type: PgType,
    pub type_modifier: i32,
    pub table_oid: Option<u32>,
    pub column_id: Option<i16>,
}

pub struct PgType {
    pub oid: u32,
    pub schema: String,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Temporal<T> {
    NegativeInfinity,
    Finite(T),
    PositiveInfinity,
}

impl<T> fmt::Debug for Temporal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Temporal").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeIssue {
    UnsupportedType,
    UnsupportedFormat,
    InvalidEncoding,
}

/// PostgreSQL value representations. Producers validate and convert wire data.
/// Floats store IEEE bits. Dates use days and timestamps use microseconds
/// relative to 2000-01-01.
/// Timestamp is local wall time. TimestampTz stores a UTC instant.
pub enum Value {
    Null,
    Bool(bool),
    Int16(i16),
    Int32(i32),
    BigInt(i64),
    /// Exact decimal text, including PostgreSQL numeric special values.
    Numeric(String),
    Float32Bits(u32),
    Float64Bits(u64),
    Text(String),
    /// A UTF-8 field from the driver's simple-query accessor, with no inferred type.
    ScriptField(String),
    Uuid([u8; 16]),
    Bytea(Vec<u8>),
    Json(String),
    Jsonb(String),
    Date(Temporal<i32>),
    Timestamp(Temporal<i64>),
    TimestampTz(Temporal<i64>),
    Array(ArrayValue),
    /// Column metadata carries the original type when available.
    Undecodable(DecodeIssue),
}

/// A PostgreSQL array with dimensions, lower bounds and nullable elements.
pub struct ArrayValue {
    dimensions: Vec<ArrayDimension>,
    elements: Vec<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrayDimension {
    pub lower_bound: i32,
    pub length: usize,
}

impl ArrayValue {
    /// Elements are in PostgreSQL row-major order.
    pub fn new(
        dimensions: Vec<ArrayDimension>,
        elements: Vec<Value>,
    ) -> Result<Self, ExecutionError> {
        let count = if dimensions.is_empty() {
            Some(0)
        } else {
            dimensions
                .iter()
                .try_fold(1usize, |count, dim| count.checked_mul(dim.length))
        };
        if count != Some(elements.len()) {
            return Err(ExecutionError::InvalidArray);
        }
        Ok(Self {
            dimensions,
            elements,
        })
    }

    pub fn dimensions(&self) -> &[ArrayDimension] {
        &self.dimensions
    }
    pub fn elements(&self) -> &[Value] {
        &self.elements
    }
}

pub struct RowBatch(Vec<Vec<Value>>);

impl RowBatch {
    /// Validates the batch shape against its description and configured row limit.
    pub fn new(
        rows: Vec<Vec<Value>>,
        column_count: usize,
        options: ExecutionOptions,
    ) -> Result<Self, ExecutionError> {
        if rows.is_empty()
            || rows.len() > options.batch_rows()
            || rows.iter().any(|row| row.len() != column_count)
        {
            return Err(ExecutionError::InvalidBatch);
        }
        Ok(Self(rows))
    }

    pub fn rows(&self) -> &[Vec<Value>] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Truncation {
    RowBudget,
    ByteBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    TransportLost,
    DeadlineExpired,
    CancellationUnconfirmed,
    ProtocolLost,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Succeeded,
    Failed(ExecutionError),
    /// The deadline elapsed before SQL was submitted.
    TimedOutBeforeSubmission,
    /// The original operation returned server evidence of cancellation.
    Cancelled,
    Unknown(UnknownReason),
}

/// Completion counts describe what the driver reported, not transaction durability.
#[derive(Debug)]
pub struct CommandCompletion {
    pub driver_count: Option<u64>,
}

/// The producer delivers Started first and exactly one Terminal last. It
/// advances the command index after each observed completion. Descriptions
/// precede batches and optional truncation. Commands without row sets can
/// report completion alone. A failed request can end mid-command.
#[derive(Debug)]
pub struct ExecutionEvent {
    pub query_id: QueryId,
    pub kind: ExecutionEventKind,
}

#[derive(Debug)]
pub enum ExecutionEventKind {
    Started,
    Described {
        command: CommandIndex,
        columns: ResultColumns,
    },
    Batch {
        command: CommandIndex,
        rows: RowBatch,
    },
    Truncated {
        command: CommandIndex,
        reason: Truncation,
    },
    CommandComplete {
        command: CommandIndex,
        completion: CommandCompletion,
    },
    CancelRequested,
    Terminal(ExecutionOutcome),
}

/// Fixed messages with no driver source, SQL or bind values.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ExecutionError {
    #[error("invalid execution limits")]
    InvalidOptions,
    #[error("invalid result batch shape")]
    InvalidBatch,
    #[error("invalid array shape")]
    InvalidArray,
    #[error("session is unavailable for execution")]
    SessionUnavailable,
    #[error("session already has an operation in progress")]
    Busy,
    #[error("PostgreSQL rejected the operation")]
    ServerRejected,
    #[error("operation is unsupported")]
    Unsupported,
    #[error("execution protocol failed")]
    Protocol,
}

macro_rules! redact_debug {
    ($($kind:ty),+ $(,)?) => {
        $(impl fmt::Debug for $kind {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($kind)).finish_non_exhaustive()
            }
        })+
    };
}

redact_debug!(Sql, Value, ArrayValue, RowBatch, PgType, ColumnName);

#[cfg(test)]
mod tests;
