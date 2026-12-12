use bytes::{Buf, Bytes, BytesMut};
use fallible_iterator::FallibleIterator;
use postgres_protocol::message::backend;
use postgres_protocol::message::frontend::CopyData;
use std::io;
use tokio_util::codec::{Decoder, Encoder};

pub enum FrontendMessage {
    Raw(Bytes),
    CopyData(CopyData<Box<dyn Buf + Send>>),
}

pub enum BackendMessage {
    Normal {
        messages: BackendMessages,
        request_complete: bool,
    },
    Async(backend::Message),
}

pub struct BackendMessages(BytesMut);

impl BackendMessages {
    pub fn empty() -> BackendMessages {
        BackendMessages(BytesMut::new())
    }
}

impl FallibleIterator for BackendMessages {
    type Item = backend::Message;
    type Error = io::Error;

    fn next(&mut self) -> io::Result<Option<backend::Message>> {
        backend::Message::parse(&mut self.0)
    }
}

pub struct PostgresCodec {
    frame_limit: usize,
    large_read: bool,
}

impl PostgresCodec {
    pub(crate) fn new(frame_limit: usize) -> Self {
        Self {
            frame_limit,
            large_read: false,
        }
    }
}

impl Encoder<FrontendMessage> for PostgresCodec {
    type Error = io::Error;

    fn encode(&mut self, item: FrontendMessage, dst: &mut BytesMut) -> io::Result<()> {
        match item {
            FrontendMessage::Raw(buf) => dst.extend_from_slice(&buf),
            FrontendMessage::CopyData(data) => data.write(dst),
        }

        Ok(())
    }
}

impl Decoder for PostgresCodec {
    type Item = BackendMessage;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BackendMessage>, io::Error> {
        // Release excess read capacity after draining large messages. Do not
        // copy a large incomplete body or keep its allocation for a tiny tail.
        // split_to can leave a small slice backed by a much larger allocation.
        self.large_read |= src.capacity() > 64 * 1024;
        if self.large_read && src.len() <= 8192 {
            let mut small = BytesMut::with_capacity(8192);
            small.extend_from_slice(src);
            *src = small;
            self.large_read = false;
        }
        let mut idx = 0;
        let mut request_complete = false;

        while src.len() - idx >= 5 {
            // Deliver a valid prefix first. Revisit the offending header at
            // offset zero on the next poll, without requesting more bytes.
            let header = match backend::Header::parse(&src[idx..]) {
                Ok(Some(header)) => header,
                Ok(None) => break,
                Err(_) if idx > 0 => break,
                Err(e) => return Err(e),
            };
            let len = header.len() as usize + 1;
            if len > self.frame_limit || (header.tag() == backend::READY_FOR_QUERY_TAG && len != 6)
            {
                if idx > 0 {
                    break;
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid backend frame size",
                ));
            }
            if src[idx..].len() < len {
                // Avoid a geometric growth step beyond the configured limit.
                // Only size for a validated frame after filling the existing buffer.
                if idx == 0 && src.len() == src.capacity() && src.len() > self.frame_limit / 2 {
                    let mut exact = BytesMut::with_capacity(len);
                    exact.extend_from_slice(src);
                    *src = exact;
                }
                break;
            }
            if header.tag() == backend::READY_FOR_QUERY_TAG
                && !matches!(src[idx + 5], b'I' | b'T' | b'E')
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid transaction status",
                ));
            }

            match header.tag() {
                backend::NOTICE_RESPONSE_TAG
                | backend::NOTIFICATION_RESPONSE_TAG
                | backend::PARAMETER_STATUS_TAG => {
                    if idx == 0 {
                        let message = backend::Message::parse(src)?.unwrap();
                        return Ok(Some(BackendMessage::Async(message)));
                    } else {
                        break;
                    }
                }
                _ => {}
            }

            idx += len;

            if header.tag() == backend::READY_FOR_QUERY_TAG {
                request_complete = true;
                break;
            }
        }

        if idx == 0 {
            Ok(None)
        } else {
            Ok(Some(BackendMessage::Normal {
                messages: BackendMessages(src.split_to(idx)),
                request_complete,
            }))
        }
    }
}
