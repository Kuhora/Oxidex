//! V1 is strictly half duplex. A protocol error terminates this pipe pair.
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
pub const VERSION: u8 = 2;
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
