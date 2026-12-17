//! Write coalescing for sockets whose writes complete asynchronously.
//!
//! A Cloudflare socket (`worker::Socket`) starts a JavaScript write on the
//! first `poll_write` and stays `Pending` until that write completes. Layers
//! above it (rustls, hyper) then see every write as "would block": rustls
//! only hands the socket one TLS record per call and, once its send buffer
//! is full, accepts a few bytes at a time, so a TLS-in-TLS upload degrades
//! into hundreds of thousands of tiny records and JavaScript round trips.
//!
//! [`WriteBuffer`] accepts bytes immediately into a bounded buffer and keeps
//! at most one write of everything buffered so far in flight. Callers get
//! backpressure once the buffer is full and must flush to wait for delivery,
//! as with any buffered writer.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Default buffer size: one rustls send buffer's worth.
pub const DEFAULT_CAPACITY: usize = 64 * 1024;

pub struct WriteBuffer<T> {
    inner: T,
    buf: Vec<u8>,
    capacity: usize,
}

impl<T> WriteBuffer<T> {
    pub fn new(inner: T) -> Self {
        Self::with_capacity(inner, DEFAULT_CAPACITY)
    }

    pub fn with_capacity(inner: T, capacity: usize) -> Self {
        WriteBuffer { inner, buf: Vec::new(), capacity: capacity.max(1) }
    }

    pub fn get_ref(&self) -> &T {
        &self.inner
    }
}

impl<T: AsyncWrite + Unpin> WriteBuffer<T> {
    /// Write buffered bytes until the buffer is empty or the inner writer
    /// is busy. The front of the buffer is never changed while a write may
    /// be in flight: the inner writer may report the length of the buffer
    /// it started with.
    fn drain(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        while !self.buf.is_empty() {
            match Pin::new(&mut self.inner).poll_write(cx, &self.buf) {
                Poll::Ready(Ok(0)) => return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into())),
                Poll::Ready(Ok(n)) => {
                    self.buf.drain(..n.min(self.buf.len()));
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(Ok(()))
    }

    fn space(&self) -> usize {
        self.capacity.saturating_sub(self.buf.len())
    }

    /// Wait for room in the buffer.
    fn poll_space(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.space() == 0 {
            std::task::ready!(self.drain(cx))?;
        }
        Poll::Ready(Ok(()))
    }

    /// Start writing what was just buffered when the inner writer is idle.
    fn kick(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        match self.drain(cx) {
            Poll::Ready(Err(e)) => Err(e),
            _ => Ok(()),
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for WriteBuffer<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for WriteBuffer<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<std::io::Result<usize>> {
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        std::task::ready!(self.poll_space(cx))?;
        let n = data.len().min(self.space());
        self.buf.extend_from_slice(&data[..n]);
        self.kick(cx)?;
        Poll::Ready(Ok(n))
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        if bufs.iter().all(|b| b.is_empty()) {
            return Poll::Ready(Ok(0));
        }
        std::task::ready!(self.poll_space(cx))?;
        let mut written = 0;
        for b in bufs {
            let n = b.len().min(self.space());
            self.buf.extend_from_slice(&b[..n]);
            written += n;
            if n < b.len() {
                break;
            }
        }
        self.kick(cx)?;
        Poll::Ready(Ok(written))
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        std::task::ready!(self.drain(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        std::task::ready!(self.drain(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::net::test_utils::FakeJsSocket;

    fn pair(capacity: usize) -> (WriteBuffer<FakeJsSocket>, tokio::io::DuplexStream) {
        let (client, server) = tokio::io::duplex(1 << 20);
        (WriteBuffer::with_capacity(FakeJsSocket::new(client), capacity), server)
    }

    fn poll_once<F: std::future::Future + Unpin>(f: &mut F) -> Poll<F::Output> {
        let waker = futures::task::noop_waker();
        Pin::new(f).poll(&mut Context::from_waker(&waker))
    }

    #[tokio::test]
    async fn writes_are_accepted_while_a_write_is_in_flight() {
        let (mut w, _server) = pair(1024);
        // The fake socket never completes a write synchronously; the buffer
        // accepts the bytes anyway.
        for _ in 0..4 {
            let mut write = Box::pin(w.write(b"0123456789"));
            assert!(matches!(poll_once(&mut write), Poll::Ready(Ok(10))));
        }
    }

    #[tokio::test]
    async fn buffered_bytes_go_out_in_few_large_writes() {
        let (mut w, mut server) = pair(64 * 1024);
        let started = w.get_ref().started.clone();
        for _ in 0..1000 {
            w.write_all(&[1u8; 30]).await.unwrap();
        }
        w.flush().await.unwrap();
        let mut got = vec![0u8; 30_000];
        server.read_exact(&mut got).await.unwrap();
        assert!(got.iter().all(|b| *b == 1));
        assert!(started.get() < 10, "{} socket writes for 1000 small writes", started.get());
    }

    #[tokio::test]
    async fn full_buffer_applies_backpressure() {
        let (client, _server) = tokio::io::duplex(16);
        let mut w = WriteBuffer::with_capacity(FakeJsSocket::new(client), 100);
        let mut write = Box::pin(w.write(&[0u8; 100]));
        assert!(matches!(poll_once(&mut write), Poll::Ready(Ok(100))));
        drop(write);
        // Nobody reads the other end: the in-flight write cannot complete and
        // the buffer is full.
        let mut write = Box::pin(w.write(&[0u8; 1]));
        assert!(poll_once(&mut write).is_pending());
        drop(write);
        let blocked = tokio::time::timeout(Duration::from_millis(100), w.write(&[0u8; 1])).await;
        assert!(blocked.is_err(), "write must wait while the buffer is full");
    }

    #[tokio::test]
    async fn partial_write_fills_remaining_space() {
        let (client, _server) = tokio::io::duplex(16);
        let mut w = WriteBuffer::with_capacity(FakeJsSocket::new(client), 100);
        let mut write = Box::pin(w.write(&[0u8; 150]));
        assert!(matches!(poll_once(&mut write), Poll::Ready(Ok(100))));
    }

    #[tokio::test]
    async fn flush_waits_for_delivery_and_preserves_order() {
        let (mut w, mut server) = pair(1000);
        let data: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        for chunk in data.chunks(777) {
            w.write_all(chunk).await.unwrap();
        }
        w.flush().await.unwrap();
        let mut got = vec![0u8; data.len()];
        tokio::time::timeout(Duration::from_secs(5), server.read_exact(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, data);
    }

    #[tokio::test]
    async fn vectored_writes_are_copied_in_order() {
        let (mut w, mut server) = pair(1000);
        let bufs = [std::io::IoSlice::new(b"hello "), std::io::IoSlice::new(b""), std::io::IoSlice::new(b"world")];
        let n = w.write_vectored(&bufs).await.unwrap();
        assert_eq!(n, 11);
        w.flush().await.unwrap();
        let mut got = [0u8; 11];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello world");
    }

    #[tokio::test]
    async fn write_errors_surface() {
        let (client, server) = tokio::io::duplex(16);
        let mut w = WriteBuffer::new(FakeJsSocket::new(client));
        drop(server);
        let mut result = Ok(());
        for _ in 0..10 {
            if let Err(e) = w.write_all(&[0u8; 1000]).await {
                result = Err(e);
                break;
            }
            if let Err(e) = w.flush().await {
                result = Err(e);
                break;
            }
        }
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn reads_pass_through() {
        let (mut w, mut server) = pair(1000);
        server.write_all(b"pong").await.unwrap();
        let mut got = [0u8; 4];
        w.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"pong");
    }
}
