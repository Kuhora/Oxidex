//! PostgreSQL execution requests, events and driver integration.

mod codec;
mod control;
pub(crate) use control::Control;
mod executor;
mod logging;
mod numeric;
mod output;
pub use executor::{
    CSV_CHUNK_BYTES, CsvData, CsvIssue, ExecutionStream, MysqlConfig, MysqlSessions,
};
pub use logging::DriverLogFilter;

pub const MAX_BATCH_BYTES: usize = 2 * 1024 * 1024;
/// One queued event, one batch being assembled/sent and one decoded lookahead row.
pub const MAX_PENDING_BYTES: usize = 3 * MAX_BATCH_BYTES;
const MAX_ROWS: usize = 1000;
const MAX_BYTES: usize = 16 * 1024 * 1024;

use std::{fmt, num::NonZeroU64, time::Duration};

use thiserror::Error;

use crate::SessionId;

/// A process-local attempt ID assigned by the manager at admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryId(pub(crate) NonZeroU64);

impl QueryId {
    pub fn get(self) -> u64 {
        self.0.get()
    }
}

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
    pub session_id: SessionId,
    pub sql: Sql,
    pub options: ExecutionOptions,
}

pub struct RecordEdit {
    pub relation: u32,
    pub column: i16,
    pub version: String,
    pub value: Option<String>,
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
            max_rows: MAX_ROWS,
            max_bytes: MAX_BYTES,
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
            || control::deadline(tokio::time::Instant::now(), timeout).is_none()
            || !(1..=MAX_ROWS).contains(&max_rows)
            || !(1..=MAX_BYTES).contains(&max_bytes)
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
    Script(Vec<ScriptColumn>),
    Mysql(Vec<MysqlColumn>),
}

#[derive(Debug)]
pub struct MysqlColumn {
    pub name: ColumnName,
    pub type_code: u8,
    pub flags: u16,
    pub collation: u16,
}

/// Simple Query describes a type by OID without resolving custom catalog names.
#[derive(Debug)]
pub struct ScriptColumn {
    pub name: ColumnName,
    pub oid: u32,
    pub type_modifier: i32,
    pub builtin_type: Option<String>,
}

/// Driver-provided label bytes. Encoding changes inside a command can go unreported.
pub struct ColumnName(pub Vec<u8>);

/// Explicit display policy for unverified fields and driver-supplied labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextInterpretation {
    #[default]
    PreserveBytes,
    AssumeUtf8,
}

/// A borrowed display view. An assumption never changes the original value.
#[derive(PartialEq, Eq)]
pub enum TextView<'a> {
    Ascii(&'a str),
    AssumedUtf8(&'a str),
    Uninterpreted(&'a [u8]),
    InvalidUtf8(&'a [u8]),
}

impl TextInterpretation {
    pub fn interpret(self, bytes: &[u8]) -> TextView<'_> {
        match std::str::from_utf8(bytes) {
            Err(_) => TextView::InvalidUtf8(bytes),
            Ok(_) if bytes.contains(&0) => TextView::Uninterpreted(bytes),
            Ok(text) if bytes.is_ascii() => TextView::Ascii(text),
            Ok(text) if self == Self::AssumeUtf8 => TextView::AssumedUtf8(text),
            Ok(_) => TextView::Uninterpreted(bytes),
        }
    }
}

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
    pub schema: ColumnName,
    pub name: ColumnName,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    Text,
    Script,
    Json,
    Jsonb,
}

/// PostgreSQL value representations. Producers validate and convert wire data.
/// Floats store IEEE bits. Dates use days and timestamps use microseconds
/// relative to 2000-01-01.
/// Timestamp is local wall time. TimestampTz stores a UTC instant.
#[derive(PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Int16(i16),
    Int32(i32),
    BigInt(i64),
    Unsigned(u64),
    /// Exact decimal text, including PostgreSQL numeric special values.
    Numeric(String),
    Float32Bits(u32),
    Float64Bits(u64),
    Text(String),
    /// Exact textual payload, including invalid UTF-8. Never bind it back.
    /// Non-ASCII output cannot be attributed to an encoding from ParameterStatus alone.
    UnverifiedText {
        format: TextFormat,
        bytes: Vec<u8>,
    },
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
#[derive(PartialEq, Eq)]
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
        if dimensions.len() > 6
            || dimensions.iter().any(|d| {
                d.length == 0
                    || i32::try_from(d.length)
                        .ok()
                        .and_then(|len| d.lower_bound.checked_add(len))
                        .is_none()
            })
            || count != Some(elements.len())
            || elements.iter().any(|v| matches!(v, Value::Array(_)))
        {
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
    BatchBytes,
    ExecutionBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Omission {
    CommandLimit,
    MetadataLimit,
    ConsumerStalled,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    TransportLost,
    ServerUncertain,
    DeadlineExpired,
    CancellationUnconfirmed,
    ProtocolLost,
    SessionClosing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelOrigin {
    User,
    Timeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelStatus {
    NotActive,
    Requested(CancelOrigin),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelDelivery {
    Unknown,
    NotAttempted,
    Interrupted,
    Failed,
    TimedOut,
    /// The local write completed. PostgreSQL sends no acknowledgement.
    Sent,
    /// The separate native control connection acknowledged the request.
    Acknowledged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionState {
    Idle,
    InTransaction,
    FailedTransaction,
    Unknown,
}

impl TransactionState {
    pub(crate) fn from_ready(byte: u8) -> Self {
        match byte {
            b'I' => Self::Idle,
            b'T' => Self::InTransaction,
            b'E' => Self::FailedTransaction,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionDisposition {
    Reusable,
    Retired,
}

/// Furthest driver call started. This does not prove server receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    Unknown,
    None,
    Prepare,
    Execute,
}

/// Independent evidence available when the stream delivers Terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionReport {
    pub submission: Submission,
    pub cancellation: Option<CancelOrigin>,
    pub delivery: CancelDelivery,
    pub sqlstate: Option<SqlState>,
    pub output_complete: bool,
    /// Last synchronized state when this execution was admitted.
    pub previous_transaction: TransactionState,
    /// State at the final synchronization boundary, independent of later session reuse.
    pub transaction: TransactionState,
    pub session: SessionDisposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    CancelledBeforeSubmission,
    /// Parse was attempted, but Bind/Execute was suppressed.
    StoppedBeforeBind,
    Succeeded,
    Failed(ExecutionError),
    /// The deadline elapsed before SQL was submitted.
    TimedOutBeforeSubmission,
    /// The original operation returned 57014 after a local attempt. Cause is unproven.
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
    pub request_id: RequestId,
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
    /// The remainder of this command and all later commands were omitted.
    OutputOmitted {
        from: CommandIndex,
        reason: Omission,
    },
    /// A non-UTF8 status was observed. The connection is retired.
    EncodingChanged,
    CancelRequested(CancelOrigin),
    Terminal(ExecutionOutcome),
}

/// Only the five ASCII SQLSTATE characters may cross the error boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SqlState([u8; 5]);

impl SqlState {
    pub(crate) fn parse(code: &str) -> Option<Self> {
        let bytes = code.as_bytes().try_into().ok()?;
        code.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .then_some(Self(bytes))
    }

    pub fn code(&self) -> &str {
        std::str::from_utf8(&self.0).expect("validated ASCII")
    }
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
    ServerRejected(Option<SqlState>),
    #[error("invalid PostgreSQL bind parameters")]
    InvalidParameters,
    #[error("invalid SQL input")]
    InvalidSql,
    #[error("the driver log filter must be installed before execution")]
    LoggingPolicy,
    #[error("execution requires a running Tokio runtime")]
    RuntimeUnavailable,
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
