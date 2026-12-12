//! PostgreSQL NUMERIC uses big-endian base-10000 digits and an independent
//! decimal display scale. No conversion through a floating-point type.
use bytes::{BufMut, BytesMut};
use std::fmt::Write;

use super::{DecodeIssue, ExecutionError};

const SPECIAL: [(u16, &str); 3] = [(0xc000, "NaN"), (0xd000, "Infinity"), (0xf000, "-Infinity")];

pub(super) fn decode(raw: &[u8]) -> Result<String, DecodeIssue> {
    let invalid = DecodeIssue::InvalidEncoding;
    let ([a, b, c, d, e, f, g, h], digits) = raw.split_first_chunk::<8>().ok_or(invalid)?;
    let count = u16::from_be_bytes([*a, *b]) as usize;
    let weight = i16::from_be_bytes([*c, *d]) as i32;
    let sign = u16::from_be_bytes([*e, *f]);
    let scale = u16::from_be_bytes([*g, *h]) as usize;
    if digits.len() != count * 2 || scale > 16383 {
        return Err(invalid);
    }
    if let Some((_, name)) = SPECIAL.iter().find(|(code, _)| *code == sign) {
        // The infinity flag overlaps bit 5 of the short header's scale.
        let valid_scale = scale == 0 || (sign != 0xc000 && scale == 32);
        return if count == 0 && weight == 0 && valid_scale {
            Ok(name.to_string())
        } else {
            Err(invalid)
        };
    }
    if !matches!(sign, 0 | 0x4000) || (count == 0 && weight != 0) {
        return Err(invalid);
    }
    let fraction = scale.div_ceil(4) as i32;
    // Nonzero groups below the declared scale would silently lose precision.
    if count > 0 && count as i32 > weight + 1 + fraction {
        return Err(invalid);
    }
    let mut text = String::new();
    if sign == 0x4000 {
        text.push('-');
    }
    // i16 weight and 14-bit scale bound output to 131072 + 16383 digits.
    for power in (-fraction..=weight.max(0)).rev() {
        if power == -1 {
            text.push('.');
        }
        let index = weight - power;
        let digit = if (0..count as i32).contains(&index) {
            let offset = index as usize * 2;
            u16::from_be_bytes([digits[offset], digits[offset + 1]])
        } else {
            0
        };
        if digit >= 10_000 {
            return Err(invalid);
        }
        if power == weight.max(0) {
            write!(text, "{digit}").unwrap();
        } else {
            write!(text, "{digit:04}").unwrap();
        }
    }
    let len = text.len() - (fraction as usize * 4 - scale);
    if !text.as_bytes()[len..].iter().all(|b| *b == b'0') {
        return Err(invalid);
    }
    text.truncate(len);
    Ok(text)
}

pub(super) fn encode(text: &str, out: &mut BytesMut) -> Result<(), ExecutionError> {
    if let Some((sign, _)) = SPECIAL.iter().find(|(_, name)| *name == text) {
        out.put_u32(0);
        out.put_u16(*sign);
        out.put_u16(0);
        return Ok(());
    }
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if whole.is_empty()
        || unsigned.ends_with('.')
        || whole.len() > 131072
        || fraction.len() > 16383
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(ExecutionError::InvalidParameters);
    }

    let groups = whole.len().div_ceil(4);
    out.put_u16((groups + fraction.len().div_ceil(4)) as u16);
    out.put_i16((groups - 1) as i16);
    out.put_u16(if text.starts_with('-') { 0x4000 } else { 0 });
    out.put_u16(fraction.len() as u16);
    let mut group = 0;
    let mut width = groups * 4 - whole.len();
    for byte in whole.bytes().chain(fraction.bytes()) {
        group = group * 10 + u16::from(byte - b'0');
        width += 1;
        if width == 4 {
            out.put_u16(group);
            group = 0;
            width = 0;
        }
    }
    if width > 0 {
        out.put_u16(group * 10_u16.pow((4 - width) as u32));
    }
    Ok(())
}
