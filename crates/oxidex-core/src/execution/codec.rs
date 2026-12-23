use std::{error::Error, ops::Range};

use bytes::{BufMut, BytesMut};
use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};

use super::{
    ArrayDimension, ArrayValue, DecodeIssue, ExecutionError, Temporal, TextFormat, Value, numeric,
};

// Finite PostgreSQL 17 ranges, excluding the two infinity sentinels.
const DAYS: Range<i32> = -2_451_545..2_145_031_949;
const MICROS: Range<i64> = -211_813_488_000_000_000..9_223_371_331_200_000_000;

type BoxError = Box<dyn Error + Send + Sync>;
pub(super) struct Raw<'a>(pub &'a [u8]);

impl<'a> FromSql<'a> for Raw<'a> {
    fn accepts(_: &Type) -> bool {
        true
    }

    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, BoxError> {
        Ok(Self(raw))
    }
}

#[derive(Debug)]
pub(super) struct Parameter<'a>(pub &'a Value);

impl ToSql for Parameter<'_> {
    fn accepts(_: &Type) -> bool {
        true
    }

    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxError> {
        if matches!(self.0, Value::Null) {
            return Ok(IsNull::Yes);
        }
        encode(self.0, ty, out)?;
        Ok(IsNull::No)
    }

    to_sql_checked!();
}

// Bound work and copies before Prepare. Six bytes cover the format and
// length words of a Bind parameter. Reserve the fixed Bind fields separately.
pub(super) fn validate_parameters(values: &[Value]) -> Result<(), ExecutionError> {
    use ExecutionError::InvalidParameters;
    if values.len() > u16::MAX as usize {
        return Err(InvalidParameters);
    }
    let mut left = super::MAX_BYTES - 64;
    for value in values {
        left = left.checked_sub(6).ok_or(InvalidParameters)?;
        if let Value::Array(array) = value {
            left = left
                .checked_sub(12 + 8 * array.dimensions.len())
                .ok_or(InvalidParameters)?;
            if array.elements.len() > left / 4 {
                return Err(InvalidParameters);
            }
            for item in &array.elements {
                left = left.checked_sub(4).ok_or(InvalidParameters)?;
                charge_scalar(&mut left, item)?;
            }
        } else {
            charge_scalar(&mut left, value)?;
        }
    }
    Ok(())
}

fn charge_scalar(left: &mut usize, value: &Value) -> Result<(), ExecutionError> {
    use ExecutionError::InvalidParameters;
    let bytes = match value {
        Value::Text(s) | Value::Json(s) => s.len(),
        Value::Jsonb(s) => s.len().checked_add(1).ok_or(InvalidParameters)?,
        Value::Bytea(bytes) => bytes.len(),
        Value::Numeric(s) => s.len().checked_add(12).ok_or(InvalidParameters)?,
        Value::Null => 0,
        Value::Unsigned(_) => 8,
        Value::Array(_)
        | Value::UnverifiedText { .. }
        | Value::ScriptField(_)
        | Value::Undecodable(_) => return Err(InvalidParameters),
        _ => 16,
    };
    *left = left.checked_sub(bytes).ok_or(InvalidParameters)?;
    Ok(())
}

fn scalar(ty: &Type) -> bool {
    matches!(
        *ty,
        Type::BOOL
            | Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::NUMERIC
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::TEXT
            | Type::VARCHAR
            | Type::BPCHAR
            | Type::NAME
            | Type::UUID
            | Type::BYTEA
            | Type::JSON
            | Type::JSONB
            | Type::DATE
            | Type::TIMESTAMP
            | Type::TIMESTAMPTZ
    )
}

fn encode(value: &Value, ty: &Type, out: &mut BytesMut) -> Result<(), ExecutionError> {
    use ExecutionError::InvalidParameters;
    match (value, ty) {
        (Value::Bool(n), &Type::BOOL) => out.put_u8(u8::from(*n)),
        (Value::Int16(n), &Type::INT2) => out.put_i16(*n),
        (Value::Int32(n), &Type::INT4) => out.put_i32(*n),
        (Value::BigInt(n), &Type::INT8) => out.put_i64(*n),
        (Value::Numeric(text), &Type::NUMERIC) => numeric::encode(text, out)?,
        (Value::Float32Bits(bits), &Type::FLOAT4) => out.put_u32(*bits),
        (Value::Float64Bits(bits), &Type::FLOAT8) => out.put_u64(*bits),
        (Value::Uuid(bytes), &Type::UUID) => out.extend_from_slice(bytes),
        (Value::Bytea(bytes), &Type::BYTEA) => out.extend_from_slice(bytes),
        (Value::Text(s), &Type::TEXT | &Type::VARCHAR | &Type::BPCHAR)
        | (Value::Json(s), &Type::JSON)
        | (Value::Jsonb(s), &Type::JSONB) => {
            if s.contains('\0') {
                return Err(InvalidParameters);
            }
            if *ty == Type::JSONB {
                out.put_u8(1);
            }
            // PostgreSQL validates the complete JSON grammar at Bind, before Execute.
            out.extend_from_slice(s.as_bytes());
        }
        (Value::Date(date), &Type::DATE) => out.put_i32(match date {
            Temporal::NegativeInfinity => i32::MIN,
            Temporal::PositiveInfinity => i32::MAX,
            Temporal::Finite(n) if DAYS.contains(n) => *n,
            _ => return Err(InvalidParameters),
        }),
        (Value::Timestamp(t), &Type::TIMESTAMP) | (Value::TimestampTz(t), &Type::TIMESTAMPTZ) => {
            out.put_i64(match t {
                Temporal::NegativeInfinity => i64::MIN,
                Temporal::PositiveInfinity => i64::MAX,
                Temporal::Finite(n) if MICROS.contains(n) => *n,
                _ => return Err(InvalidParameters),
            })
        }
        (Value::Array(array), _) => {
            let Kind::Array(element) = ty.kind() else {
                return Err(InvalidParameters);
            };
            if !scalar(element) || *element == Type::NAME {
                return Err(InvalidParameters);
            }
            out.put_i32(array.dimensions.len() as i32);
            out.put_i32(i32::from(
                array.elements.iter().any(|v| matches!(v, Value::Null)),
            ));
            out.put_u32(element.oid());
            for dimension in &array.dimensions {
                out.put_i32(dimension.length as i32);
                out.put_i32(dimension.lower_bound);
            }
            for item in &array.elements {
                if matches!(item, Value::Null) {
                    out.put_i32(-1);
                } else {
                    let start = out.len();
                    out.put_i32(0);
                    encode(item, element, out)?;
                    let len =
                        i32::try_from(out.len() - start - 4).map_err(|_| InvalidParameters)?;
                    out[start..start + 4].copy_from_slice(&len.to_be_bytes());
                }
            }
        }
        _ => return Err(InvalidParameters),
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Invalid(DecodeIssue),
    Limit,
}

const INVALID: Fault = Fault::Invalid(DecodeIssue::InvalidEncoding);

pub(super) fn charge(remaining: &mut usize, amount: usize) -> Result<(), Fault> {
    *remaining = remaining.checked_sub(amount).ok_or(Fault::Limit)?;
    Ok(())
}

fn fixed<const N: usize>(raw: &[u8]) -> Result<[u8; N], Fault> {
    raw.try_into().map_err(|_| INVALID)
}

pub(super) fn text(raw: &[u8], format: TextFormat) -> Result<Value, Fault> {
    if !raw.is_ascii() || raw.contains(&0) {
        return Ok(Value::UnverifiedText {
            format,
            bytes: raw.to_vec(),
        });
    }
    let value = std::str::from_utf8(raw).map_err(|_| INVALID)?.to_owned();
    Ok(match format {
        TextFormat::Text => Value::Text(value),
        TextFormat::Script => Value::ScriptField(value),
        TextFormat::Json => Value::Json(value),
        TextFormat::Jsonb => Value::Jsonb(value),
    })
}

pub(super) fn decode(ty: &Type, raw: &[u8], remaining: &mut usize) -> Result<Value, Fault> {
    if let Kind::Array(element) = ty.kind() {
        return decode_array(element, raw, remaining);
    }
    if *ty == Type::NUMERIC {
        let number = numeric::decode(raw).map_err(Fault::Invalid)?;
        charge(remaining, number.len())?;
        return Ok(Value::Numeric(number.into_boxed_str().into_string()));
    }
    charge(remaining, raw.len())?;
    Ok(match *ty {
        Type::BOOL => match raw {
            [0] => Value::Bool(false),
            [1] => Value::Bool(true),
            _ => return Err(INVALID),
        },
        Type::INT2 => Value::Int16(i16::from_be_bytes(fixed(raw)?)),
        Type::INT4 => Value::Int32(i32::from_be_bytes(fixed(raw)?)),
        Type::INT8 => Value::BigInt(i64::from_be_bytes(fixed(raw)?)),
        Type::FLOAT4 => Value::Float32Bits(u32::from_be_bytes(fixed(raw)?)),
        Type::FLOAT8 => Value::Float64Bits(u64::from_be_bytes(fixed(raw)?)),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => text(raw, TextFormat::Text)?,
        Type::UUID => Value::Uuid(fixed(raw)?),
        Type::BYTEA => Value::Bytea(raw.to_vec()),
        Type::JSON => text(raw, TextFormat::Json)?,
        Type::JSONB => match raw {
            [1, payload @ ..] => text(payload, TextFormat::Jsonb)?,
            _ => return Err(Fault::Invalid(DecodeIssue::UnsupportedFormat)),
        },
        Type::DATE => Value::Date(match i32::from_be_bytes(fixed(raw)?) {
            i32::MIN => Temporal::NegativeInfinity,
            i32::MAX => Temporal::PositiveInfinity,
            n if DAYS.contains(&n) => Temporal::Finite(n),
            _ => return Err(INVALID),
        }),
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            let time = match i64::from_be_bytes(fixed(raw)?) {
                i64::MIN => Temporal::NegativeInfinity,
                i64::MAX => Temporal::PositiveInfinity,
                n if MICROS.contains(&n) => Temporal::Finite(n),
                _ => return Err(INVALID),
            };
            if *ty == Type::TIMESTAMP {
                Value::Timestamp(time)
            } else {
                Value::TimestampTz(time)
            }
        }
        _ => return Err(Fault::Invalid(DecodeIssue::UnsupportedType)),
    })
}

fn read_i32(raw: &mut &[u8]) -> Result<i32, Fault> {
    Ok(i32::from_be_bytes(fixed(
        raw.split_off(..4).ok_or(INVALID)?,
    )?))
}

fn decode_array(element: &Type, mut raw: &[u8], remaining: &mut usize) -> Result<Value, Fault> {
    if !scalar(element) {
        return Err(Fault::Invalid(DecodeIssue::UnsupportedType));
    }
    let ndim = read_i32(&mut raw)?;
    let flags = read_i32(&mut raw)?;
    if !(0..=6).contains(&ndim)
        || !matches!(flags, 0 | 1)
        || read_i32(&mut raw)? as u32 != element.oid()
    {
        return Err(INVALID);
    }
    charge(remaining, ndim as usize * size_of::<ArrayDimension>())?;
    let mut dimensions = Vec::with_capacity(ndim as usize);
    let mut count = usize::from(ndim != 0);
    for _ in 0..ndim {
        let length = read_i32(&mut raw)?;
        let lower_bound = read_i32(&mut raw)?;
        if length <= 0 || lower_bound.checked_add(length).is_none() {
            return Err(INVALID);
        }
        count = count.checked_mul(length as usize).ok_or(INVALID)?;
        dimensions.push(ArrayDimension {
            lower_bound,
            length: length as usize,
        });
    }
    // Each element must have at least a four-byte length. Check the wire
    // and the decoded storage budget before reserving from an untrusted count.
    if count > raw.len() / 4 {
        return Err(INVALID);
    }
    charge(
        remaining,
        count.checked_mul(size_of::<Value>()).ok_or(INVALID)?,
    )?;
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(count)
        .map_err(|_| Fault::Limit)?;
    for _ in 0..count {
        let len = read_i32(&mut raw)?;
        if len == -1 && flags == 1 {
            elements.push(Value::Null);
        } else {
            let len = usize::try_from(len).map_err(|_| INVALID)?;
            let data = raw.split_off(..len).ok_or(INVALID)?;
            elements.push(decode(element, data, remaining)?);
        }
    }
    if !raw.is_empty() {
        return Err(INVALID);
    }
    Ok(Value::Array(
        ArrayValue::new(dimensions, elements).map_err(|_| INVALID)?,
    ))
}
