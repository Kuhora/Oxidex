use super::PublicError::{self, InvalidInput, LimitExceeded};

pub(super) const MESSAGE: usize = 256 * 1024;
pub(super) const STRING: usize = 64 * 1024;
pub(super) const PARAMETER: usize = 96 * 1024;
pub(super) const DEPTH: usize = 12;
pub(super) const MEMBERS: usize = 16;
pub(super) const PARAMETERS: usize = 128;
pub(super) const ELEMENTS: usize = 1024;
pub(super) const SLOTS: usize = 4096;

type Result<T> = std::result::Result<T, PublicError>;

// No tree, unescaping or input-sized scratch buffer. Serde checks the JSON grammar
// after this pass, including escapes, scalar syntax and duplicate struct fields.
pub(super) fn check(bytes: &[u8]) -> Result<()> {
    bounded(bytes, false)
}

pub(super) fn check_document(bytes: &[u8]) -> Result<()> {
    bounded(bytes, true)
}

fn bounded(bytes: &[u8], document: bool) -> Result<()> {
    if bytes.len() > MESSAGE {
        return Err(LimitExceeded);
    }
    let mut scan = Scan {
        rest: bytes,
        slots: SLOTS,
        document,
    };
    scan.value(0, b"")?;
    scan.whitespace();
    if !scan.rest.is_empty() {
        return Err(InvalidInput);
    }
    Ok(())
}

struct Scan<'a> {
    rest: &'a [u8],
    slots: usize,
    document: bool,
}

impl<'a> Scan<'a> {
    fn whitespace(&mut self) {
        self.rest = self.rest.trim_ascii_start();
    }

    fn take(&mut self, byte: u8) -> bool {
        if let Some(rest) = self.rest.strip_prefix(&[byte]) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn string(&mut self, limit: usize) -> Result<&'a [u8]> {
        if !self.take(b'"') {
            return Err(InvalidInput);
        }
        let start = self.rest;
        while let Some((&byte, rest)) = self.rest.split_first() {
            let size = start.len() - self.rest.len();
            if size > limit {
                return Err(LimitExceeded);
            }
            self.rest = rest;
            if byte == b'"' {
                return Ok(&start[..size]);
            }
            if byte == b'\\' {
                self.rest = self.rest.get(1..).ok_or(InvalidInput)?;
            }
        }
        Err(InvalidInput)
    }

    fn value(&mut self, depth: usize, key: &[u8]) -> Result<()> {
        self.whitespace();
        self.slots = self.slots.checked_sub(1).ok_or(LimitExceeded)?;
        match self.rest.first().ok_or(InvalidInput)? {
            b'{' | b'[' => {
                if depth >= DEPTH {
                    return Err(LimitExceeded);
                }
                let object = self.take(b'{');
                let (end, mut left) = if object {
                    (b'}', if self.document { 32 } else { MEMBERS })
                } else {
                    self.take(b'[');
                    // Reject positional forms of named structs, including escaped aliases.
                    let limit = match key {
                        _ if self.document => 128,
                        b"columns" if depth == 1 => 64,
                        b"columns" if matches!(depth, 3 | 4) => 32,
                        b"parameters" => PARAMETERS,
                        b"dimensions" => 6,
                        b"elements" => ELEMENTS,
                        _ => return Err(InvalidInput),
                    };
                    (b']', limit)
                };
                self.whitespace();
                if self.take(end) {
                    return Ok(());
                }
                loop {
                    left = left.checked_sub(1).ok_or(LimitExceeded)?;
                    self.whitespace();
                    let field = if object {
                        self.slots = self.slots.checked_sub(1).ok_or(LimitExceeded)?;
                        let name = self.string(if self.document { 256 } else { 32 })?;
                        self.whitespace();
                        if !self.take(b':') || (!self.document && name.contains(&b'\\')) {
                            return Err(InvalidInput);
                        }
                        name
                    } else {
                        &[][..]
                    };
                    let start = self.rest.len();
                    self.value(depth + 1, field)?;
                    if !object && start - self.rest.len() > PARAMETER {
                        return Err(LimitExceeded);
                    }
                    self.whitespace();
                    if self.take(end) {
                        return Ok(());
                    }
                    if !self.take(b',') {
                        return Err(InvalidInput);
                    }
                }
            }
            b'"' => {
                self.string(STRING)?;
            }
            _ => {
                let len = self
                    .rest
                    .iter()
                    .take_while(|byte| {
                        !byte.is_ascii_whitespace() && !matches!(byte, b',' | b']' | b'}')
                    })
                    .count();
                if len == 0 || len > 32 {
                    return Err(InvalidInput);
                }
                self.rest = &self.rest[len..];
            }
        }
        Ok(())
    }
}
