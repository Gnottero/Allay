//! Reading and writing frames on an async stream.

use std::future::Future;
use std::io;
use std::time::Duration;

use allay_proto::{FrameKind, HEADER_LEN, MAX_DATA_LEN, Message, header, parse_header};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufWriter};
use tokio::time::timeout;

use crate::{Error, IDLE_TIMEOUT};

async fn within<T>(limit: Duration, io: impl Future<Output = io::Result<T>>) -> Result<T, Error> {
    Ok(timeout(limit, io).await.map_err(|_| Error::Timeout)??)
}

/// Reads frames into a single reused buffer.
pub(crate) struct Reader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Vec::new(),
        }
    }

    /// The next frame. `limit` applies to each of header and payload.
    pub(crate) async fn frame(&mut self, limit: Duration) -> Result<(FrameKind, &[u8]), Error> {
        let mut head = [0; HEADER_LEN];
        within(limit, self.inner.read_exact(&mut head)).await?;
        let (kind, len) = parse_header(head)?;
        self.buf.resize(len, 0);
        within(limit, self.inner.read_exact(&mut self.buf)).await?;
        Ok((kind, &self.buf))
    }

    /// The payload of the next frame, which must be a control frame.
    pub(crate) async fn control(&mut self, limit: Duration) -> Result<&[u8], Error> {
        match self.frame(limit).await? {
            (FrameKind::Control, payload) => Ok(payload),
            (FrameKind::Data, _) => Err(Error::Protocol("unexpected data".into())),
        }
    }

    /// The next frame as a transfer message.
    pub(crate) async fn message(&mut self, limit: Duration) -> Result<Message, Error> {
        Ok(Message::decode(self.control(limit).await?)?)
    }

    /// Discards input until the peer closes. Closing a socket with unread input
    /// resets the connection, which could lose the last message we sent.
    pub(crate) async fn drain(&mut self) {
        self.buf.resize(MAX_DATA_LEN, 0);
        let _ = timeout(Duration::from_secs(5), async {
            while matches!(self.inner.read(&mut self.buf).await, Ok(n) if n > 0) {}
        })
        .await;
    }
}

/// Writes frames, coalescing small ones.
pub(crate) struct Writer<W> {
    inner: BufWriter<W>,
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self {
            inner: BufWriter::with_capacity(64 * 1024, inner),
        }
    }

    pub(crate) async fn message(&mut self, message: &Message) -> Result<(), Error> {
        self.control(&message.encode()).await
    }

    pub(crate) async fn control(&mut self, payload: &[u8]) -> Result<(), Error> {
        let head = header(FrameKind::Control, payload.len())?;
        within(IDLE_TIMEOUT, self.inner.write_all(&head)).await?;
        within(IDLE_TIMEOUT, self.inner.write_all(payload)).await
    }

    /// Writes a data frame. The first [`HEADER_LEN`] bytes of `frame` are
    /// overwritten with the header, so that no copy is needed.
    pub(crate) async fn data(&mut self, frame: &mut [u8]) -> Result<(), Error> {
        let head = header(FrameKind::Data, frame.len() - HEADER_LEN)?;
        frame[..HEADER_LEN].copy_from_slice(&head);
        within(IDLE_TIMEOUT, self.inner.write_all(frame)).await
    }

    pub(crate) async fn flush(&mut self) -> Result<(), Error> {
        within(IDLE_TIMEOUT, self.inner.flush()).await
    }

    /// Flushes and closes the sending direction.
    pub(crate) async fn close(&mut self) -> Result<(), Error> {
        within(IDLE_TIMEOUT, self.inner.shutdown()).await
    }
}
