use oxidex_core::{SessionState, execution as core};
use serde::{Serialize, Serializer, ser::SerializeSeq};

use super::PublicError;

macro_rules! wire_enum {
    ($name:ident, $source:ident, $($variant:ident),+) => {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($variant),+ }

        impl From<$source> for $name {
            fn from(value: $source) -> Self {
                match value { $($source::$variant => Self::$variant),+ }
            }
        }
    };
}

use core::{
    CancelDelivery, CancelOrigin, DecodeIssue, Omission, SessionDisposition, Submission,
    TextFormat, TransactionState, Truncation, UnknownReason,
};

wire_enum!(
    Session,
    SessionState,
    Disconnected,
    Connecting,
    Connected,
    Closing,
    Closed
);
wire_enum!(
    Transaction,
    TransactionState,
    Idle,
    InTransaction,
    FailedTransaction,
    Unknown
);
wire_enum!(Disposition, SessionDisposition, Reusable, Retired);
wire_enum!(Origin, CancelOrigin, User, Timeout);
wire_enum!(
    Delivery,
    CancelDelivery,
    Unknown,
    NotAttempted,
    Interrupted,
    Failed,
    TimedOut,
    Sent,
    Acknowledged
);
wire_enum!(Stage, Submission, Unknown, None, Prepare, Execute);
wire_enum!(
    Unknown,
    UnknownReason,
    TransportLost,
    ServerUncertain,
    DeadlineExpired,
    CancellationUnconfirmed,
    ProtocolLost,
    SessionClosing
);
wire_enum!(
    Issue,
    DecodeIssue,
    UnsupportedType,
    UnsupportedFormat,
    InvalidEncoding
);
wire_enum!(Format, TextFormat, Text, Script, Json, Jsonb);
wire_enum!(
    Truncated,
    Truncation,
    RowBudget,
    ByteBudget,
    BatchBytes,
    ExecutionBudget
);
wire_enum!(
    Omitted,
    Omission,
    CommandLimit,
    MetadataLimit,
    ConsumerStalled,
    Interrupted
);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Cancellation {
    NotActive,
    Requested(Origin),
}

impl From<core::CancelStatus> for Cancellation {
    fn from(value: core::CancelStatus) -> Self {
        match value {
            core::CancelStatus::NotActive => Self::NotActive,
            core::CancelStatus::Requested(origin) => Self::Requested(origin.into()),
        }
    }
}

impl From<core::ExecutionError> for PublicError {
    fn from(value: core::ExecutionError) -> Self {
        use core::ExecutionError::*;
        match value {
            InvalidOptions | InvalidArray => Self::InvalidInput,
            InvalidBatch | Protocol => Self::Protocol,
            SessionUnavailable | RuntimeUnavailable | LoggingPolicy => Self::Unavailable,
            Busy => Self::Busy,
            InvalidParameters => Self::InvalidParameters,
            InvalidSql => Self::InvalidSql,
            Unsupported => Self::Unsupported,
            ServerRejected(_) => Self::ServerRejected,
        }
    }
}

impl From<oxidex_core::SessionError> for PublicError {
    fn from(error: oxidex_core::SessionError) -> Self {
        use oxidex_core::{ConnectionError as Failure, SessionError::*};
        match error {
            Connection(Failure::Authentication) => Self::Authentication,
            Connection(Failure::ReadOnlyRole) => Self::ReadOnlyRoleRequired,
            Connection(Failure::Tls) => Self::Tls,
            Connection(Failure::Timeout) => Self::Timeout,
            Connection(Failure::Transport) => Self::Transport,
            Connection(Failure::Shutdown) | ShuttingDown => Self::Shutdown,
            ProfileLimit | GlobalLimit => Self::LimitExceeded,
            Busy | AlreadyConnected => Self::Busy,
            InvalidLimits => Self::InvalidInput,
            Connection(Failure::Connection) | RuntimeUnavailable | Closed => Self::Unavailable,
        }
    }
}

pub struct Hex<'a>(&'a [u8]);

impl std::fmt::Display for Hex<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut buffer = [0; 512];
        for chunk in self.0.chunks(256) {
            for (index, byte) in chunk.iter().copied().enumerate() {
                buffer[2 * index] = DIGITS[(byte >> 4) as usize];
                buffer[2 * index + 1] = DIGITS[(byte & 15) as usize];
            }
            formatter.write_str(
                std::str::from_utf8(&buffer[..2 * chunk.len()]).expect("hex is ASCII"),
            )?;
        }
        Ok(())
    }
}

impl Serialize for Hex<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

pub struct Values<'a>(&'a [core::Value], core::TextInterpretation);

impl Serialize for Values<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for value in self.0 {
            sequence.serialize_element(&field(value, self.1))?;
        }
        sequence.end()
    }
}

struct Rows<'a>(&'a [Vec<core::Value>], core::TextInterpretation);

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0 {
            sequence.serialize_element(&Values(row, self.1))?;
        }
        sequence.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Label<'a> {
    Ascii(&'a str),
    AssumedUtf8(&'a str),
    Uninterpreted(Hex<'a>),
    InvalidUtf8(Hex<'a>),
}

fn label(bytes: &[u8], policy: core::TextInterpretation) -> Label<'_> {
    match policy.interpret(bytes) {
        core::TextView::Ascii(text) => Label::Ascii(text),
        core::TextView::AssumedUtf8(text) => Label::AssumedUtf8(text),
        core::TextView::Uninterpreted(raw) => Label::Uninterpreted(Hex(raw)),
        core::TextView::InvalidUtf8(raw) => Label::InvalidUtf8(Hex(raw)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dimension {
    lower_bound: i32,
    length: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Field<'a> {
    Bool(bool),
    Int16(i16),
    Int32(i32),
    BigInt(String),
    Unsigned(String),
    Numeric(&'a str),
    Float32Bits(u32),
    Float64Bits(String),
    Text(&'a str),
    UnverifiedText {
        format: Format,
        view: Label<'a>,
    },
    ScriptField(&'a str),
    Uuid(Hex<'a>),
    Bytea(Hex<'a>),
    Json(&'a str),
    Jsonb(&'a str),
    Date(String),
    Timestamp(String),
    TimestampTz(String),
    Array {
        dimensions: Vec<Dimension>,
        elements: Values<'a>,
    },
    Undecodable(Issue),
}

fn temporal<T: ToString>(value: &core::Temporal<T>) -> String {
    match value {
        core::Temporal::Finite(number) => number.to_string(),
        core::Temporal::NegativeInfinity => "-Infinity".into(),
        core::Temporal::PositiveInfinity => "Infinity".into(),
    }
}

pub fn field(value: &core::Value, policy: core::TextInterpretation) -> Option<Field<'_>> {
    use core::Value::*;
    Some(match value {
        Null => return None,
        Bool(v) => Field::Bool(*v),
        Int16(v) => Field::Int16(*v),
        Int32(v) => Field::Int32(*v),
        BigInt(v) => Field::BigInt(v.to_string()),
        Unsigned(v) => Field::Unsigned(v.to_string()),
        Numeric(v) => Field::Numeric(v),
        Float32Bits(v) => Field::Float32Bits(*v),
        Float64Bits(v) => Field::Float64Bits(v.to_string()),
        Text(v) => Field::Text(v),
        UnverifiedText { format, bytes } => Field::UnverifiedText {
            format: (*format).into(),
            view: label(bytes, policy),
        },
        ScriptField(v) => Field::ScriptField(v),
        Uuid(v) => Field::Uuid(Hex(v)),
        Bytea(v) => Field::Bytea(Hex(v)),
        Json(v) => Field::Json(v),
        Jsonb(v) => Field::Jsonb(v),
        Date(v) => Field::Date(temporal(v)),
        Timestamp(v) => Field::Timestamp(temporal(v)),
        TimestampTz(v) => Field::TimestampTz(temporal(v)),
        Array(v) => Field::Array {
            dimensions: v
                .dimensions()
                .iter()
                .map(|d| Dimension {
                    lower_bound: d.lower_bound,
                    length: d.length,
                })
                .collect(),
            elements: Values(v.elements(), policy),
        },
        Undecodable(issue) => Field::Undecodable((*issue).into()),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column<'a> {
    name: Label<'a>,
    oid: u32,
    schema: Label<'a>,
    type_name: Label<'a>,
    type_modifier: i32,
    table_oid: Option<u32>,
    column_id: Option<i16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Columns<'a> {
    Statement(Vec<Column<'a>>),
    Script(Vec<ScriptColumn<'a>>),
    Mysql(Vec<MysqlColumn<'a>>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MysqlColumn<'a> {
    name: Label<'a>,
    type_code: u8,
    flags: u16,
    collation: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptColumn<'a> {
    name: Label<'a>,
    oid: u32,
    type_modifier: i32,
    builtin_type: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    CancelledBeforeSubmission,
    StoppedBeforeBind,
    Succeeded,
    Failed(PublicError),
    TimedOutBeforeSubmission,
    Cancelled,
    Unknown(Unknown),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    submission: Stage,
    cancellation: Option<Origin>,
    delivery: Delivery,
    sqlstate: Option<String>,
    output_complete: bool,
    previous_transaction: Transaction,
    transaction: Transaction,
    session: Disposition,
}

impl From<core::ExecutionReport> for Report {
    fn from(report: core::ExecutionReport) -> Self {
        Self {
            submission: report.submission.into(),
            cancellation: report.cancellation.map(Into::into),
            delivery: report.delivery.into(),
            sqlstate: report.sqlstate.map(|state| state.code().to_owned()),
            output_complete: report.output_complete,
            previous_transaction: report.previous_transaction.into(),
            transaction: report.transaction.into(),
            session: report.session.into(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event<'a> {
    request_id: String,
    query_id: String,
    kind: Kind<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Kind<'a> {
    Started,
    Described {
        command: String,
        columns: Columns<'a>,
    },
    Batch {
        command: String,
        rows: Rows<'a>,
    },
    Truncated {
        command: String,
        reason: Truncated,
    },
    CommandComplete {
        command: String,
        driver_count: Option<String>,
    },
    OutputOmitted {
        from: String,
        reason: Omitted,
    },
    EncodingChanged,
    CancelRequested(Origin),
    Terminal {
        outcome: Outcome,
        report: Report,
    },
}

impl From<core::ExecutionOutcome> for Outcome {
    fn from(value: core::ExecutionOutcome) -> Self {
        use core::ExecutionOutcome::*;
        match value {
            CancelledBeforeSubmission => Self::CancelledBeforeSubmission,
            StoppedBeforeBind => Self::StoppedBeforeBind,
            Succeeded => Self::Succeeded,
            Failed(error) => Self::Failed(error.into()),
            TimedOutBeforeSubmission => Self::TimedOutBeforeSubmission,
            Cancelled => Self::Cancelled,
            Unknown(reason) => Self::Unknown(reason.into()),
        }
    }
}

pub fn event(
    value: &core::ExecutionEvent,
    report: Option<core::ExecutionReport>,
    policy: core::TextInterpretation,
) -> Result<Event<'_>, PublicError> {
    use core::ExecutionEventKind::*;
    if matches!(value.kind, Terminal(_)) != report.is_some() {
        return Err(PublicError::Protocol);
    }
    let kind = match &value.kind {
        Started => Kind::Started,
        Described { command, columns } => {
            let columns = match columns {
                core::ResultColumns::Statement(cols) => Columns::Statement(
                    cols.iter()
                        .map(|c| Column {
                            name: label(&c.name.0, policy),
                            oid: c.data_type.oid,
                            schema: label(&c.data_type.schema.0, policy),
                            type_name: label(&c.data_type.name.0, policy),
                            type_modifier: c.type_modifier,
                            table_oid: c.table_oid,
                            column_id: c.column_id,
                        })
                        .collect(),
                ),
                core::ResultColumns::Mysql(cols) => Columns::Mysql(
                    cols.iter()
                        .map(|col| MysqlColumn {
                            name: label(&col.name.0, policy),
                            type_code: col.type_code,
                            flags: col.flags,
                            collation: col.collation,
                        })
                        .collect(),
                ),
                core::ResultColumns::Script(cols) => Columns::Script(
                    cols.iter()
                        .map(|col| ScriptColumn {
                            name: label(&col.name.0, policy),
                            oid: col.oid,
                            type_modifier: col.type_modifier,
                            builtin_type: col.builtin_type.as_deref(),
                        })
                        .collect(),
                ),
            };
            Kind::Described {
                command: command.0.to_string(),
                columns,
            }
        }
        Batch { command, rows } => Kind::Batch {
            command: command.0.to_string(),
            rows: Rows(rows.rows(), policy),
        },
        Truncated { command, reason } => Kind::Truncated {
            command: command.0.to_string(),
            reason: (*reason).into(),
        },
        CommandComplete {
            command,
            completion,
        } => Kind::CommandComplete {
            command: command.0.to_string(),
            driver_count: completion.driver_count.map(|count| count.to_string()),
        },
        OutputOmitted { from, reason } => Kind::OutputOmitted {
            from: from.0.to_string(),
            reason: (*reason).into(),
        },
        EncodingChanged => Kind::EncodingChanged,
        CancelRequested(origin) => Kind::CancelRequested((*origin).into()),
        Terminal(outcome) => Kind::Terminal {
            outcome: (*outcome).into(),
            report: report.ok_or(PublicError::Protocol)?.into(),
        },
    };
    Ok(Event {
        request_id: value.request_id.0.to_string(),
        query_id: value.query_id.get().to_string(),
        kind,
    })
}
