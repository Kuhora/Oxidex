//! The engine pipe is strictly half duplex. A protocol error terminates the pair.
use crate::ipc::MAX_REQUEST;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::io::{self, ErrorKind, Read, Write};
use zeroize::Zeroizing;

pub const CHECK: u8 = 5;
pub const ACCEPTED: u8 = 6;
pub const STOP: u8 = 7;
pub const STOPPED: u8 = 8;
pub const CONTROL: u8 = 9;
pub const RESPONSE: u8 = 10;
pub const DATABASE: u8 = 11;
pub const DATABASE_REPLY: u8 = 12;
pub const VERSION: u8 = 8;
pub const MAX_PREVIEW: usize = 16 * 1024;
pub const MAX_EVENT: usize = MAX_REQUEST - 9;
pub const MAX_ENCODED_EVENT: usize = 16 * 1024 * 1024;
pub const MAX_FRAGMENT: usize = MAX_EVENT - 16;
const START: u8 = 1;
const CHALLENGE: u8 = 2;
const PROOF: u8 = 3;
const READY: u8 = 4;
const INVALID: ErrorKind = ErrorKind::InvalidData;

fn length(kind: u8, n: usize) -> io::Result<()> {
    match kind {
        START | PROOF if n == 32 => Ok(()),
        CHALLENGE if n == 64 => Ok(()),
        CHECK if (1..=MAX_REQUEST).contains(&n) => Ok(()),
        CONTROL if n == 33 => Ok(()),
        RESPONSE if n == 17 => Ok(()),
        DATABASE if (33..=MAX_REQUEST).contains(&n) => Ok(()),
        DATABASE_REPLY if (9..=MAX_REQUEST).contains(&n) => Ok(()),
        READY | ACCEPTED | STOP | STOPPED if n == 0 => Ok(()),
        _ => Err(INVALID.into()),
    }
}

pub fn send(out: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    length(kind, data.len())?;
    let len = u32::try_from(data.len()).map_err(|_| INVALID)?;
    let mut header = [b'O', b'X', VERSION, 0, 0, 0, 0, 0];
    header[3] = kind;
    header[4..].copy_from_slice(&len.to_be_bytes());
    out.write_all(&header)?;
    out.write_all(data)?;
    out.flush()
}

// The first byte arms the frame deadline. No user-sized allocation or read here.
pub fn header(input: &mut impl Read, first: u8) -> io::Result<(u8, usize)> {
    let mut rest = [0; 7];
    input.read_exact(&mut rest)?;
    if first != b'O' || rest[..2] != [b'X', VERSION] {
        return Err(INVALID.into());
    }
    let n =
        usize::try_from(u32::from_be_bytes(rest[3..].try_into().unwrap())).map_err(|_| INVALID)?;
    let kind = rest[2];
    length(kind, n)?;
    Ok((kind, n))
}

fn expect(input: &mut impl Read, kind: u8, body: &mut [u8]) -> io::Result<()> {
    let mut first = [0];
    input.read_exact(&mut first)?;
    if header(input, first[0])? != (kind, body.len()) {
        return Err(INVALID.into());
    }
    input.read_exact(body)
}

pub fn ack(input: &mut impl Read, kind: u8) -> io::Result<()> {
    expect(input, kind, &mut [])
}

fn random(out: &mut [u8]) -> io::Result<()> {
    SystemRandom::new()
        .fill(out)
        .map_err(|_| io::Error::from(ErrorKind::Other))
}

fn transcript(role: u8, nonce: &[u8]) -> [u8; 36] {
    let mut bytes = [0; 36];
    bytes[..4].copy_from_slice(&[b'O', b'X', VERSION, role]);
    bytes[4..].copy_from_slice(nonce);
    bytes
}

pub fn client(input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    let mut secret = Zeroizing::new([0; 32]);
    random(&mut *secret)?;
    send(out, START, &*secret)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, &*secret);
    let mut reply = [0; 64];
    expect(input, CHALLENGE, &mut reply)?;
    let (nonce, tag) = reply.split_at(32);
    hmac::verify(&key, &transcript(CHALLENGE, nonce), tag)
        .map_err(|_| ErrorKind::PermissionDenied)?;
    send(
        out,
        PROOF,
        hmac::sign(&key, &transcript(PROOF, nonce)).as_ref(),
    )?;
    ack(input, READY)
}

pub fn authenticate(input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    let mut secret = Zeroizing::new([0; 32]);
    expect(input, START, &mut *secret)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, &*secret);
    let mut reply = [0; 64];
    let (nonce, tag) = reply.split_at_mut(32);
    random(nonce)?;
    tag.copy_from_slice(hmac::sign(&key, &transcript(CHALLENGE, nonce)).as_ref());
    send(out, CHALLENGE, &reply)?;
    let mut proof = [0; 32];
    expect(input, PROOF, &mut proof)?;
    hmac::verify(&key, &transcript(PROOF, &reply[..32]), &proof)
        .map_err(|_| io::Error::from(ErrorKind::PermissionDenied))
}

pub fn ready(out: &mut impl Write) -> io::Result<()> {
    send(out, READY, &[])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Document(u64),
    Open(u64),
    Start(u64, u64, u64),
    Status(u64, u64, u64),
    Cancel(u64, u64, u64),
    Close(u64, u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Created(u64),
    Pending,
    Done,
    Cancelled,
    Busy,
    Denied,
    Invalid,
}

fn word(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

use crate::ipc::PublicError;
use oxidex_core::SessionState;
use oxidex_core::execution::{CancelOrigin, CancelStatus, TransactionState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TransactionAction {
    Observe = 0,
    Begin = 1,
    Commit = 2,
    Rollback = 3,
}

#[derive(Clone, Copy)]
pub enum SessionOp<'a> {
    Open {
        profile: u64,
        config: &'a [u8],
    },
    OpenCatalog {
        profile: u64,
        config: &'a [u8],
    },
    Browse {
        session: u64,
        relation: u32,
        page: u32,
    },
    CsvStart {
        session: u64,
        relation: u32,
        import: bool,
    },
    CsvInput {
        session: u64,
        query: u64,
        data: &'a [u8],
    },
    CsvPoll {
        session: u64,
        query: u64,
    },
    Design {
        session: u64,
        apply: bool,
        request: &'a [u8],
    },
    EditRecord {
        session: u64,
        relation: u32,
        request: &'a [u8],
    },
    State {
        session: u64,
    },
    Transaction {
        session: u64,
        action: TransactionAction,
    },
    Execute {
        session: u64,
        request: &'a [u8],
    },
    Poll {
        session: u64,
        query: u64,
    },
    Report {
        session: u64,
        query: u64,
    },
    Cancel {
        session: u64,
        query: u64,
    },
    Abandon {
        session: u64,
        query: u64,
    },
    Close {
        session: u64,
    },
}

impl<'a> SessionOp<'a> {
    pub fn validate(self, document: u64) -> Result<(), PublicError> {
        if document == 0 {
            return Err(PublicError::Unauthorized);
        }
        match self {
            Self::Open { profile, config }
            | Self::OpenCatalog { profile, config }
            | Self::Execute {
                session: profile,
                request: config,
            } if profile != 0 && !config.is_empty() => {
                if config.len() > MAX_REQUEST - 33 {
                    return Err(PublicError::LimitExceeded);
                }
                crate::ipc::check_native_config(config)
            }
            Self::State { session }
            | Self::Close { session }
            | Self::Transaction { session, .. }
                if session != 0 =>
            {
                Ok(())
            }
            Self::Browse {
                session, relation, ..
            }
            | Self::CsvStart {
                session, relation, ..
            } if session != 0 && relation != 0 => Ok(()),
            Self::CsvInput {
                session,
                query,
                data,
            } if session != 0
                && query != 0
                && data.len() <= oxidex_core::execution::CSV_CHUNK_BYTES =>
            {
                Ok(())
            }
            Self::Design {
                session, request, ..
            } if session != 0 && !request.is_empty() && request.len() <= 32768 => {
                crate::ipc::check_native_config(request)
            }
            Self::EditRecord {
                session,
                relation,
                request,
            } if session != 0 && relation != 0 => {
                if request.len() > 32768 {
                    return Err(PublicError::LimitExceeded);
                }
                crate::ipc::check_native_config(request)
            }
            Self::Poll { session, query }
            | Self::CsvPoll { session, query }
            | Self::Report { session, query }
            | Self::Cancel { session, query }
            | Self::Abandon { session, query }
                if session != 0 && query != 0 =>
            {
                Ok(())
            }
            _ => Err(PublicError::InvalidInput),
        }
    }

    pub(crate) fn kind(self) -> u8 {
        match self {
            Self::Open { .. } => 1,
            Self::OpenCatalog { .. } => 9,
            Self::Browse { .. } => 15,
            Self::CsvStart { .. } => 21,
            Self::CsvInput { .. } => 22,
            Self::CsvPoll { .. } => 23,
            Self::EditRecord { .. } => 17,
            Self::Design { .. } => 18,
            Self::State { .. } => 2,
            Self::Transaction { .. } => 16,
            Self::Execute { .. } => 3,
            Self::Poll { .. } => 4,
            Self::Report { .. } => 5,
            Self::Cancel { .. } => 6,
            Self::Abandon { .. } => 8,
            Self::Close { .. } => 7,
        }
    }

    pub fn encode(self, serial: u64, document: u64) -> zeroize::Zeroizing<Vec<u8>> {
        let (target, query, payload) = match self {
            Self::Open { profile, config } | Self::OpenCatalog { profile, config } => {
                (profile, 0, config)
            }
            Self::Design {
                session,
                apply,
                request,
            } => (session, u64::from(apply), request),
            Self::CsvStart {
                session,
                relation,
                import,
            } => (
                session,
                (u64::from(relation) << 1) | u64::from(import),
                &[][..],
            ),
            Self::CsvInput {
                session,
                query,
                data,
            } => (session, query, data),
            Self::Execute { session, request } => (session, 0, request),
            Self::EditRecord {
                session,
                relation,
                request,
            } => (session, u64::from(relation), request),
            Self::Browse {
                session,
                relation,
                page,
            } => (
                session,
                (u64::from(relation) << 32) | u64::from(page),
                &[][..],
            ),
            Self::State { session } | Self::Close { session } => (session, 0, &[][..]),
            Self::Transaction { session, action } => (session, u64::from(action as u8), &[][..]),
            Self::Poll { session, query }
            | Self::CsvPoll { session, query }
            | Self::Report { session, query }
            | Self::Cancel { session, query }
            | Self::Abandon { session, query } => (session, query, &[][..]),
        };
        let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(33 + payload.len()));
        bytes.push(self.kind());
        for value in [serial, document, target, query] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(payload);
        bytes
    }

    pub fn decode(bytes: &'a [u8]) -> io::Result<(u64, u64, Self)> {
        if bytes.len() < 33 {
            return Err(INVALID.into());
        }
        let target = word(&bytes[17..25]);
        let query = word(&bytes[25..33]);
        let op = match bytes[0] {
            1 if bytes.len() > 33 && query == 0 => Self::Open {
                profile: target,
                config: &bytes[33..],
            },
            9 if bytes.len() > 33 && query == 0 => Self::OpenCatalog {
                profile: target,
                config: &bytes[33..],
            },
            15 if bytes.len() == 33 && query >> 32 != 0 => Self::Browse {
                session: target,
                relation: (query >> 32) as u32,
                page: query as u32,
            },
            18 if (34..=33 + 32768).contains(&bytes.len()) && query <= 1 => Self::Design {
                session: target,
                apply: query == 1,
                request: &bytes[33..],
            },
            17 if (34..=33 + 32768).contains(&bytes.len())
                && (1..=u64::from(u32::MAX)).contains(&query) =>
            {
                Self::EditRecord {
                    session: target,
                    relation: query as u32,
                    request: &bytes[33..],
                }
            }
            21 if bytes.len() == 33 && (1..=u64::from(u32::MAX)).contains(&(query >> 1)) => {
                Self::CsvStart {
                    session: target,
                    relation: (query >> 1) as u32,
                    import: query & 1 != 0,
                }
            }
            22 if bytes.len() <= 33 + oxidex_core::execution::CSV_CHUNK_BYTES && query != 0 => {
                Self::CsvInput {
                    session: target,
                    query,
                    data: &bytes[33..],
                }
            }
            23 if bytes.len() == 33 && query != 0 => Self::CsvPoll {
                session: target,
                query,
            },
            2 if bytes.len() == 33 && query == 0 => Self::State { session: target },
            16 if bytes.len() == 33 => Self::Transaction {
                session: target,
                action: match query {
                    0 => TransactionAction::Observe,
                    1 => TransactionAction::Begin,
                    2 => TransactionAction::Commit,
                    3 => TransactionAction::Rollback,
                    _ => return Err(INVALID.into()),
                },
            },
            3 if bytes.len() > 33 && query == 0 => Self::Execute {
                session: target,
                request: &bytes[33..],
            },
            4 if bytes.len() == 33 && query != 0 => Self::Poll {
                session: target,
                query,
            },
            5 if bytes.len() == 33 && query != 0 => Self::Report {
                session: target,
                query,
            },
            6 if bytes.len() == 33 && query != 0 => Self::Cancel {
                session: target,
                query,
            },
            8 if bytes.len() == 33 && query != 0 => Self::Abandon {
                session: target,
                query,
            },
            7 if bytes.len() == 33 && query == 0 => Self::Close { session: target },
            _ => return Err(INVALID.into()),
        };
        Ok((word(&bytes[1..9]), word(&bytes[9..17]), op))
    }
}

/// Native-only operations. The renderer decoder accepts only SessionOp.
#[derive(Clone, Copy)]
pub enum MongoOp<'a> {
    Open { profile: u64, config: &'a [u8] },
    Start { session: u64, request: &'a [u8] },
    Poll { session: u64, query: u64 },
    Cancel { session: u64, query: u64 },
}

impl<'a> MongoOp<'a> {
    pub fn recognizes(bytes: &[u8]) -> bool {
        matches!(bytes.first(), Some(24..=27))
    }

    pub fn validate(self, document: u64) -> Result<(), PublicError> {
        if document == 0 {
            return Err(PublicError::Unauthorized);
        }
        match self {
            Self::Open { profile, config }
                if profile != 0 && (1..=MAX_REQUEST - 33).contains(&config.len()) =>
            {
                crate::ipc::check_native_config(config)
            }
            Self::Start { session, request }
                if session != 0 && (1..=32768).contains(&request.len()) =>
            {
                crate::ipc::check_native_document(request)
            }
            Self::Poll { session, query } | Self::Cancel { session, query }
                if session != 0 && query != 0 =>
            {
                Ok(())
            }
            _ => Err(PublicError::InvalidInput),
        }
    }

    pub fn encode(self, serial: u64, document: u64) -> zeroize::Zeroizing<Vec<u8>> {
        let (kind, target, query, payload) = match self {
            Self::Open { profile, config } => (24, profile, 0, config),
            Self::Start { session, request } => (25, session, 0, request),
            Self::Poll { session, query } => (26, session, query, &[][..]),
            Self::Cancel { session, query } => (27, session, query, &[][..]),
        };
        let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(33 + payload.len()));
        bytes.push(kind);
        for value in [serial, document, target, query] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(payload);
        bytes
    }

    pub fn decode(bytes: &'a [u8]) -> io::Result<(u64, u64, Self)> {
        if bytes.len() < 33 {
            return Err(INVALID.into());
        }
        let target = word(&bytes[17..25]);
        let query = word(&bytes[25..33]);
        let payload = &bytes[33..];
        let op = match bytes[0] {
            24 if query == 0 && (1..=MAX_REQUEST - 33).contains(&payload.len()) => Self::Open {
                profile: target,
                config: payload,
            },
            25 if query == 0 && (1..=32768).contains(&payload.len()) => Self::Start {
                session: target,
                request: payload,
            },
            26 if payload.is_empty() && query != 0 => Self::Poll {
                session: target,
                query,
            },
            27 if payload.is_empty() && query != 0 => Self::Cancel {
                session: target,
                query,
            },
            _ => return Err(INVALID.into()),
        };
        Ok((word(&bytes[1..9]), word(&bytes[9..17]), op))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CsvResult {
    Complete,
    Rejected,
    Unsupported,
    Unknown,
    Cancelled,
    Interrupted,
    FileError,
    Input { record: u64, line: u64, column: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CsvCompletion {
    pub result: CsvResult,
    pub retired: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionReply {
    Opening(u64),
    State(SessionState),
    Transaction(TransactionState),
    Closing,
    Error(PublicError),
    Preview(Vec<u8>),
    Started(u64),
    Pending,
    CsvAccepted,
    CsvChunk(Vec<u8>),
    CsvFinished(CsvCompletion),
    Event(Vec<u8>),
    Omitted,
    End,
    Terminal(Vec<u8>),
    Fragment {
        event: u64,
        offset: u32,
        total: u32,
        bytes: Vec<u8>,
    },
    Cancellation(CancelStatus),
    Abandoned,
}

impl SessionReply {
    pub fn encode(self, serial: u64) -> Vec<u8> {
        let mut frame = serial.to_be_bytes().to_vec();
        match self {
            Self::Preview(bytes) => {
                frame.push(15);
                frame.extend(bytes);
            }
            Self::Opening(id) => {
                frame.push(1);
                frame.extend(id.to_be_bytes());
            }
            Self::State(state) => frame.extend([
                2,
                match state {
                    SessionState::Disconnected => 0,
                    SessionState::Connecting => 1,
                    SessionState::Connected => 2,
                    SessionState::Closing => 3,
                    SessionState::Closed => 4,
                },
            ]),
            Self::Closing => frame.push(5),
            Self::Transaction(state) => frame.extend([
                14,
                match state {
                    TransactionState::Unknown => 0,
                    TransactionState::Idle => 1,
                    TransactionState::InTransaction => 2,
                    TransactionState::FailedTransaction => 3,
                },
            ]),
            Self::Started(query) => {
                frame.push(3);
                frame.extend(query.to_be_bytes());
            }
            Self::Pending => frame.push(4),
            Self::CsvAccepted => frame.push(16),
            Self::CsvChunk(data) => {
                frame.push(17);
                frame.extend(data);
            }
            Self::CsvFinished(result) => {
                frame.push(18);
                frame.extend(serde_json::to_vec(&result).expect("fixed CSV status"));
            }
            Self::Omitted => frame.push(6),
            Self::End => frame.push(7),
            Self::Event(data) => {
                frame.push(8);
                frame.extend(data);
            }
            Self::Terminal(data) => {
                frame.push(10);
                frame.extend(data);
            }
            Self::Fragment {
                event,
                offset,
                total,
                bytes,
            } => {
                frame.push(11);
                frame.extend(event.to_be_bytes());
                frame.extend(offset.to_be_bytes());
                frame.extend(total.to_be_bytes());
                frame.extend(bytes);
            }
            Self::Cancellation(status) => frame.extend([
                12,
                match status {
                    CancelStatus::NotActive => 0,
                    CancelStatus::Requested(CancelOrigin::User) => 1,
                    CancelStatus::Requested(CancelOrigin::Timeout) => 2,
                },
            ]),
            Self::Abandoned => frame.push(13),
            Self::Error(error) => {
                frame.push(9);
                frame.extend(serde_json::to_vec(&error).expect("fixed public error tag"));
            }
        }
        frame
    }
}

pub fn session_response(
    input: &mut impl Read,
    serial: u64,
    operation: u8,
) -> io::Result<SessionReply> {
    let mut first = [0];
    input.read_exact(&mut first)?;
    let (kind, n) = header(input, first[0])?;
    if kind != DATABASE_REPLY {
        return Err(INVALID.into());
    }
    let mut prefix = [0; 9];
    input.read_exact(&mut prefix)?;
    if word(&prefix[..8]) != serial {
        return Err(INVALID.into());
    }
    let len = n - 9;
    let tag = prefix[8];
    if tag == 18 && len > 128 {
        return Err(INVALID.into());
    }
    if operation == 26 && tag == 8 && !(5..=oxidex_core::mongo::MAX_DOCUMENT_BYTES).contains(&len) {
        return Err(INVALID.into());
    }
    if len > 64
        && !matches!(
            (tag, operation),
            (8 | 11, 4) | (8, 26) | (10, 5) | (15, 18) | (17 | 18, 23)
        )
    {
        return Err(INVALID.into());
    }
    if tag == 17 && !(1..=oxidex_core::execution::CSV_CHUNK_BYTES).contains(&len) {
        return Err(INVALID.into());
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body)?;
    Ok(match (tag, body.as_slice(), operation) {
        (1, bytes, 1 | 9 | 24) if bytes.len() == 8 && word(bytes) == serial => {
            SessionReply::Opening(serial)
        }
        (2, &[code], 2) => SessionReply::State(match code {
            0 => SessionState::Disconnected,
            1 => SessionState::Connecting,
            2 => SessionState::Connected,
            3 => SessionState::Closing,
            4 => SessionState::Closed,
            _ => return Err(INVALID.into()),
        }),
        (5, [], 7) => SessionReply::Closing,
        (15, data, 18) if (1..=MAX_PREVIEW).contains(&data.len()) => SessionReply::Preview(body),
        (3, bytes, 3 | 15..=18 | 21 | 25) if bytes.len() == 8 && word(bytes) != 0 => {
            SessionReply::Started(word(bytes))
        }
        (4, [], 4 | 5 | 22 | 23 | 26) => SessionReply::Pending,
        (16, [], 22) => SessionReply::CsvAccepted,
        (17, _, 23) => SessionReply::CsvChunk(body),
        (18, _, 23) => {
            SessionReply::CsvFinished(serde_json::from_slice(&body).map_err(|_| INVALID)?)
        }
        (6, [], 4) => SessionReply::Omitted,
        (7, [], 4) => SessionReply::End,
        (8, data, 4 | 26) if !data.is_empty() => SessionReply::Event(body),
        (10, data, 5) if !data.is_empty() => SessionReply::Terminal(body),
        (10, _, 26)
            if serde_json::from_slice::<oxidex_core::mongo::MongoOutcome>(&body).is_ok() =>
        {
            SessionReply::Terminal(body)
        }
        (11, data, 4) if data.len() > 16 => {
            let event = word(&data[..8]);
            let offset = u32::from_be_bytes(data[8..12].try_into().unwrap());
            let total = u32::from_be_bytes(data[12..16].try_into().unwrap());
            if event == 0
                || total as usize > MAX_ENCODED_EVENT
                || offset
                    .checked_add((data.len() - 16) as u32)
                    .is_none_or(|end| end > total)
            {
                return Err(INVALID.into());
            }
            SessionReply::Fragment {
                event,
                offset,
                total,
                bytes: body.split_off(16),
            }
        }
        (12, &[status], 6 | 27) => SessionReply::Cancellation(match status {
            0 => CancelStatus::NotActive,
            1 => CancelStatus::Requested(CancelOrigin::User),
            2 => CancelStatus::Requested(CancelOrigin::Timeout),
            _ => return Err(INVALID.into()),
        }),
        (13, [], 8) => SessionReply::Abandoned,
        (14, &[state], 16) => SessionReply::Transaction(match state {
            0 => TransactionState::Unknown,
            1 => TransactionState::Idle,
            2 => TransactionState::InTransaction,
            3 => TransactionState::FailedTransaction,
            _ => return Err(INVALID.into()),
        }),
        (9, _, _) => SessionReply::Error(serde_json::from_slice(&body).map_err(|_| INVALID)?),
        _ => return Err(INVALID.into()),
    })
}

impl Control {
    pub fn encode(self, serial: u64) -> [u8; 33] {
        let (kind, a, b, c) = match self {
            Self::Document(a) => (1, a, 0, 0),
            Self::Open(a) => (2, a, 0, 0),
            Self::Start(a, b, c) => (3, a, b, c),
            Self::Status(a, b, c) => (4, a, b, c),
            Self::Cancel(a, b, c) => (5, a, b, c),
            Self::Close(a, b) => (6, a, b, 0),
        };
        let mut bytes = [0; 33];
        bytes[0] = kind;
        for (field, value) in bytes[1..]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip([serial, a, b, c])
        {
            *field = value.to_be_bytes();
        }
        bytes
    }

    pub fn decode(bytes: &[u8; 33]) -> io::Result<(u64, Self)> {
        let a = word(&bytes[9..17]);
        let b = word(&bytes[17..25]);
        let c = word(&bytes[25..33]);
        let control = match bytes[0] {
            1 if b == 0 && c == 0 => Self::Document(a),
            2 if b == 0 && c == 0 => Self::Open(a),
            3 => Self::Start(a, b, c),
            4 => Self::Status(a, b, c),
            5 => Self::Cancel(a, b, c),
            6 if c == 0 => Self::Close(a, b),
            _ => return Err(INVALID.into()),
        };
        Ok((word(&bytes[1..9]), control))
    }
}

impl Reply {
    pub fn encode(self, serial: u64) -> [u8; 17] {
        let (kind, value) = match self {
            Self::Ok => (1, 0),
            Self::Created(id) => (2, id),
            Self::Pending => (3, 0),
            Self::Done => (4, 0),
            Self::Cancelled => (5, 0),
            Self::Busy => (6, 0),
            Self::Denied => (7, 0),
            Self::Invalid => (8, 0),
        };
        let mut bytes = [0; 17];
        bytes[0] = kind;
        bytes[1..9].copy_from_slice(&serial.to_be_bytes());
        bytes[9..].copy_from_slice(&value.to_be_bytes());
        bytes
    }
}

pub fn response(input: &mut impl Read, serial: u64, control: Control) -> io::Result<Reply> {
    let mut bytes = [0; 17];
    expect(input, RESPONSE, &mut bytes)?;
    if word(&bytes[1..9]) != serial {
        return Err(INVALID.into());
    }
    let value = word(&bytes[9..]);
    match (bytes[0], value, control) {
        (1, 0, Control::Document(_) | Control::Cancel(..) | Control::Close(..)) => Ok(Reply::Ok),
        (2, id, Control::Open(_) | Control::Start(..)) if id == serial => Ok(Reply::Created(id)),
        (3, 0, Control::Status(..)) => Ok(Reply::Pending),
        (4, 0, Control::Status(..)) => Ok(Reply::Done),
        (5, 0, Control::Status(..)) => Ok(Reply::Cancelled),
        (6, 0, Control::Open(_) | Control::Start(..)) => Ok(Reply::Busy),
        (7, 0, _) => Ok(Reply::Denied),
        (8, 0, Control::Start(..)) => Ok(Reply::Invalid),
        _ => Err(INVALID.into()),
    }
}
