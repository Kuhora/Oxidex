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
        READY | ACCEPTED | STOP | STOPPED if n == 0 => Ok(()),
        _ => Err(INVALID.into()),
    }
}

pub fn send(out: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    length(kind, data.len())?;
    let len = u32::try_from(data.len()).map_err(|_| INVALID)?;
    let mut header = *b"OX\x01\0\0\0\0\0";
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
    if first != b'O' || rest[..2] != [b'X', 1] {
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
    bytes[..4].copy_from_slice(&[b'O', b'X', 1, role]);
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
