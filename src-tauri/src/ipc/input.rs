use std::{num::NonZeroU64, time::Duration};

use oxidex_core::{
    PostgresConfig, SessionId, TlsPolicy,
    execution::{
        ArrayDimension, ArrayValue, ExecutionOptions, ExecutionRequest, RequestId, Sql as CoreSql,
        Temporal, Value,
    },
};
use serde::Deserialize;
use zeroize::Zeroizing;

use super::{
    PublicError::{self, InvalidInput, Unauthorized},
    Target,
};

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Id(NonZeroU64);

impl TryFrom<String> for Id {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        integer(&text).map(Self).map_err(|_| "invalid ID")
    }
}

#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Connect {
        profile_id: Id,
        config: Config,
    },
    Execute {
        session_id: Id,
        request_id: Id,
        sql: Sql,
        options: Options,
    },
    Cancel {
        session_id: Id,
        query_id: Id,
    },
    Close {
        session_id: Id,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    host: String,
    database: String,
    username: String,
    password: Option<Zeroizing<String>>,
    port: u16,
    tls: String,
    private_ca_hex: Option<String>,
    timeout_ms: u32,
    frame_bytes: usize,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    mysql: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Sql {
    Statement {
        text: String,
        parameters: Vec<Option<Parameter>>,
    },
    Script(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    timeout_ms: u32,
    max_rows: usize,
    max_bytes: usize,
    batch_rows: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Dimension {
    lower_bound: i32,
    length: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Parameter {
    Bool(bool),
    Int16(i16),
    Int32(i32),
    BigInt(String),
    Numeric(String),
    Float32Bits(u32),
    Float64Bits(String),
    Text(String),
    Uuid(String),
    Bytea(String),
    Json(String),
    Jsonb(String),
    Date(String),
    Timestamp(String),
    TimestampTz(String),
    Array {
        dimensions: Vec<Dimension>,
        elements: Vec<Option<Parameter>>,
    },
}

fn hex(text: &str) -> Result<Vec<u8>, PublicError> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(InvalidInput);
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| InvalidInput))
        .collect()
}

fn numeric(text: &str) -> bool {
    if matches!(text, "NaN" | "Infinity" | "-Infinity") {
        return true;
    }
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    !whole.is_empty()
        && !unsigned.ends_with('.')
        && fraction.len() <= 16383
        && whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
}

fn integer<T: std::str::FromStr + ToString>(text: &str) -> Result<T, PublicError> {
    let value = text.parse::<T>().map_err(|_| InvalidInput)?;
    if value.to_string() != text {
        return Err(InvalidInput);
    }
    Ok(value)
}

fn temporal<T: std::str::FromStr + ToString + PartialOrd>(
    text: &str,
    range: std::ops::Range<T>,
) -> Result<Temporal<T>, PublicError> {
    match text {
        "-Infinity" => Ok(Temporal::NegativeInfinity),
        "Infinity" => Ok(Temporal::PositiveInfinity),
        _ => {
            let number = integer(text)?;
            if !range.contains(&number) {
                return Err(InvalidInput);
            }
            Ok(Temporal::Finite(number))
        }
    }
}

pub(super) fn bind(parameter: Option<Parameter>) -> Result<Value, PublicError> {
    let Some(parameter) = parameter else {
        return Ok(Value::Null);
    };
    use Parameter::*;
    Ok(match parameter {
        Bool(v) => Value::Bool(v),
        Int16(v) => Value::Int16(v),
        Int32(v) => Value::Int32(v),
        BigInt(s) => Value::BigInt(integer(&s)?),
        Numeric(s) if numeric(&s) => Value::Numeric(s),
        Float32Bits(v) => Value::Float32Bits(v),
        Float64Bits(s) => Value::Float64Bits(integer(&s)?),
        Text(s) if !s.contains('\0') => Value::Text(s),
        Uuid(s) if s.len() == 32 => Value::Uuid(hex(&s)?.try_into().map_err(|_| InvalidInput)?),
        Bytea(s) => Value::Bytea(hex(&s)?),
        Json(s) if serde_json::from_str::<serde::de::IgnoredAny>(&s).is_ok() => Value::Json(s),
        Jsonb(s) if serde_json::from_str::<serde::de::IgnoredAny>(&s).is_ok() => Value::Jsonb(s),
        Date(s) => Value::Date(temporal(&s, -2_451_545..2_145_031_949)?),
        Timestamp(s) => Value::Timestamp(temporal(
            &s,
            -211_813_488_000_000_000..9_223_371_331_200_000_000,
        )?),
        TimestampTz(s) => Value::TimestampTz(temporal(
            &s,
            -211_813_488_000_000_000..9_223_371_331_200_000_000,
        )?),
        Array {
            dimensions,
            elements,
        } => {
            let dimensions = dimensions
                .into_iter()
                .map(|d| ArrayDimension {
                    length: d.length as usize,
                    lower_bound: d.lower_bound,
                })
                .collect();
            let elements = elements
                .into_iter()
                .map(bind)
                .collect::<Result<Vec<_>, _>>()?;
            Value::Array(ArrayValue::new(dimensions, elements).map_err(|_| InvalidInput)?)
        }
        _ => return Err(InvalidInput),
    })
}

impl Config {
    fn into_core(self) -> Result<PostgresConfig, PublicError> {
        let tls = match self.tls.as_str() {
            "verifyFull" => TlsPolicy::VerifyFull,
            "disable" if self.private_ca_hex.is_none() => TlsPolicy::Disable,
            _ => return Err(InvalidInput),
        };
        let password = self.password.map(|mut s| std::mem::take(&mut *s));
        let config = PostgresConfig::new(self.host, self.database, self.username, password)
            .and_then(|c| c.with_port(self.port))
            .and_then(|c| c.with_connect_timeout(Duration::from_millis(self.timeout_ms.into())))
            .and_then(|c| c.with_backend_frame_limit(self.frame_bytes))
            .map_err(|_| InvalidInput)?
            .with_tls_policy(tls)
            .with_read_only(self.read_only);
        if let Some(ca) = self.private_ca_hex {
            return config
                .with_private_ca_der(&hex(&ca)?)
                .map_err(|_| InvalidInput);
        }
        Ok(config)
    }
}

pub(super) fn connect_config(
    bytes: &[u8],
    profile: u64,
) -> Result<super::NativeConfig, PublicError> {
    match serde_json::from_slice(bytes).map_err(|_| InvalidInput)? {
        Request::Connect { profile_id, config } if profile_id.0.get() == profile => {
            if config.mysql {
                let private_ca = config.private_ca_hex.as_deref().map(hex).transpose()?;
                let endpoint = config.into_core()?;
                if endpoint.tls_policy() != TlsPolicy::VerifyFull {
                    return Err(InvalidInput);
                }
                Ok(super::NativeConfig::Mysql(
                    oxidex_core::execution::MysqlConfig {
                        endpoint,
                        private_ca,
                        catalog: false,
                    },
                ))
            } else {
                config.into_core().map(super::NativeConfig::Postgres)
            }
        }
        _ => Err(Unauthorized),
    }
}

pub(super) fn validate(bytes: &[u8], target: &Target) -> Result<(), PublicError> {
    let request: Request = serde_json::from_slice(bytes).map_err(|_| InvalidInput)?;
    match (&request, target) {
        (Request::Connect { profile_id, .. }, Target::Profile(profile))
            if profile_id.0 == *profile => {}
        (
            Request::Execute { session_id, .. } | Request::Close { session_id },
            Target::Session { session, .. },
        ) if session_id.0 == *session => {}
        (
            Request::Cancel {
                session_id,
                query_id,
            },
            Target::Session {
                session,
                active_query,
            },
        ) if session_id.0 == *session && Some(query_id.0) == *active_query => {}
        _ => return Err(Unauthorized),
    }
    match request {
        Request::Connect { config, .. } => config.into_core().map(drop),
        Request::Execute { sql, options, .. } => compile(sql, options).map(drop),
        Request::Cancel { .. } | Request::Close { .. } => Ok(()),
    }
}

fn compile(sql: Sql, options: Options) -> Result<(CoreSql, ExecutionOptions), PublicError> {
    let options = ExecutionOptions::new(
        Duration::from_millis(options.timeout_ms.into()),
        options.max_rows,
        options.max_bytes,
        options.batch_rows,
    )
    .map_err(|_| InvalidInput)?;
    let sql = match sql {
        Sql::Statement { text, parameters } if !text.contains('\0') => CoreSql::Statement {
            sql: text,
            parameters: parameters.into_iter().map(bind).collect::<Result<_, _>>()?,
        },
        Sql::Script(text) if !text.contains('\0') => CoreSql::Script(text),
        _ => return Err(InvalidInput),
    };
    Ok((sql, options))
}

pub(super) fn execution(
    bytes: &[u8],
    wire: u64,
    core: SessionId,
) -> Result<ExecutionRequest, PublicError> {
    match serde_json::from_slice(bytes).map_err(|_| InvalidInput)? {
        Request::Execute {
            session_id,
            request_id,
            sql,
            options,
        } if session_id.0.get() == wire => {
            let (sql, options) = compile(sql, options)?;
            Ok(ExecutionRequest {
                session_id: core,
                request_id: RequestId(request_id.0),
                sql,
                options,
            })
        }
        _ => Err(Unauthorized),
    }
}
