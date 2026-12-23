//! The CSV wire dialect uses an unquoted \N for SQL NULL.
pub(super) const MAX_RECORD: usize = 128 * 1024;
const MAX_COLUMNS: usize = 1600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Position {
    pub(super) record: u64,
    pub(super) line: u64,
    pub(super) column: u16,
}

#[derive(Default)]
enum Field {
    #[default]
    Start,
    Bare,
    Quoted,
    AfterQuote,
}

#[derive(Default)]
pub(super) struct Decoder {
    field: Field,
    value: Vec<u8>,
    values: Vec<Option<String>>,
    completed: u64,
    line_breaks: u64,
    record_start: u64,
    previous_cr: bool,
    bytes: usize,
    skip_lf: bool,
}

impl Decoder {
    pub(super) fn position(&self) -> Position {
        Position {
            record: self.completed.saturating_add(1),
            line: self.record_start.saturating_add(1),
            column: (self.values.len() + 1) as u16,
        }
    }

    fn end_field(&mut self) -> Result<(), Position> {
        let pos = self.position();
        if self.values.len() == MAX_COLUMNS {
            return Err(pos);
        }
        let value = std::mem::take(&mut self.value);
        self.values
            .push(if matches!(self.field, Field::Bare) && value == b"\\N" {
                None
            } else {
                Some(String::from_utf8(value).map_err(|_| pos)?)
            });
        self.field = Field::Start;
        Ok(())
    }

    fn end_record(&mut self) -> Result<Vec<Option<String>>, Position> {
        self.end_field()?;
        self.completed = self.completed.saturating_add(1);
        self.record_start = self.line_breaks;
        self.bytes = 0;
        Ok(std::mem::take(&mut self.values))
    }

    pub(super) fn push(&mut self, byte: u8) -> Result<Option<Vec<Option<String>>>, Position> {
        let previous_cr = std::mem::replace(&mut self.previous_cr, byte == b'\r');
        if byte == b'\r' || (byte == b'\n' && !previous_cr) {
            self.line_breaks = self.line_breaks.saturating_add(1);
        }
        if std::mem::take(&mut self.skip_lf) && byte == b'\n' {
            return Ok(None);
        }
        if self.bytes == MAX_RECORD || byte == 0 {
            return Err(self.position());
        }
        self.bytes += 1;

        if matches!(self.field, Field::Quoted) {
            if byte == b'"' {
                self.field = Field::AfterQuote;
            } else {
                self.value.push(byte);
            }
            return Ok(None);
        }
        match byte {
            b',' => self.end_field()?,
            b'\r' | b'\n' => {
                self.skip_lf = byte == b'\r';
                return self.end_record().map(Some);
            }
            b'"' => match self.field {
                Field::Start => self.field = Field::Quoted,
                Field::AfterQuote => {
                    self.value.push(byte);
                    self.field = Field::Quoted;
                }
                _ => return Err(self.position()),
            },
            _ if matches!(self.field, Field::AfterQuote) => return Err(self.position()),
            _ => {
                self.field = Field::Bare;
                self.value.push(byte);
            }
        }
        Ok(None)
    }

    pub(super) fn finish(&mut self) -> Result<Option<Vec<Option<String>>>, Position> {
        if matches!(self.field, Field::Quoted) {
            return Err(self.position());
        }
        if self.bytes == 0 {
            return Ok(None);
        }
        self.end_record().map(Some)
    }
}

pub(super) fn encode_record<'a>(
    fields: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    for (index, field) in fields.into_iter().enumerate() {
        if index != 0 {
            output.push(b',');
        }
        if let Some(field) = field {
            if field.len() >= MAX_RECORD.saturating_sub(output.len()) {
                return None;
            }
            output.push(b'"');
            for byte in field.bytes() {
                if byte == b'"' {
                    output.push(byte);
                }
                output.push(byte);
            }
            output.push(b'"');
        } else {
            output.extend_from_slice(b"\\N");
        }
        if output.len() >= MAX_RECORD {
            return None;
        }
    }
    output.push(b'\n');
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_null_empty_literal_marker_quotes_and_multiline_utf8() {
        let values = [None, Some(""), Some("\\N"), Some("a,\"b\"\r\nç")];
        let bytes = encode_record(values).unwrap();
        let mut decoder = Decoder::default();
        let rows = bytes
            .into_iter()
            .filter_map(|byte| decoder.push(byte).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [values.map(|value| value.map(str::to_owned)).to_vec()]
        );
        assert_eq!(decoder.finish(), Ok(None));
    }

    #[test]
    fn tracks_logical_records_across_crlf_and_quoted_newlines() {
        let mut decoder = Decoder::default();
        for byte in b"a,b\r\n\"two\nlines\",x\r\nc,\"d\"".iter().copied() {
            decoder.push(byte).unwrap();
        }
        assert_eq!(
            decoder.push(b'e'),
            Err(Position {
                record: 3,
                line: 4,
                column: 2
            })
        );
    }

    #[test]
    fn bounds_records_and_rejects_partial_quotes_and_invalid_utf8() {
        let mut decoder = Decoder::default();
        for _ in 0..MAX_RECORD {
            assert_eq!(decoder.push(b'a'), Ok(None));
        }
        assert_eq!(
            decoder.push(b'\n'),
            Err(Position {
                record: 1,
                line: 1,
                column: 1
            })
        );
        for bytes in [&b"\"oops"[..], &b"\xff"[..]] {
            let mut decoder = Decoder::default();
            for &byte in bytes {
                decoder.push(byte).unwrap();
            }
            assert_eq!(
                decoder.finish(),
                Err(Position {
                    record: 1,
                    line: 1,
                    column: 1
                })
            );
        }
    }
}
