//! Response body streaming, abort signalling and connection lifetime.
//!
//! * [`Abort`] is a cloneable, wasm-independent abort signal (the binding layer
//!   fires it from a JS `AbortSignal`).
//! * [`ConnectionGuard`] keeps a connection's background task alive; dropping
//!   it tears the connection down (which closes the socket).
//! * [`ResponseBody`] streams (and decodes, in bounded chunks of at most
//!   [`MAX_DECODED_CHUNK`](super::decode::MAX_DECODED_CHUNK) bytes) a response body. It owns the
//!   guard, so cancelling/dropping the body closes the connection, and it
//!   fails with [`BodyError::Aborted`] once the abort signal fires.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_channel::oneshot;
use futures_util::future::{FutureExt, Shared};
use futures_util::Stream;
use http_body::Body;

use super::decode::{ContentDecoder, DecodeError};

// ---------------------------------------------------------------------------
// Abort
// ---------------------------------------------------------------------------

/// Fires the associated [`Abort`] signal.
pub struct AbortTrigger(oneshot::Sender<()>);

impl AbortTrigger {
    pub fn fire(self) {
        let _ = self.0.send(());
    }
}

/// Cloneable abort signal. Never fires if its trigger is dropped unfired.
#[derive(Clone)]
pub struct Abort(Shared<oneshot::Receiver<()>>);

impl Abort {
    pub fn new() -> (AbortTrigger, Abort) {
        let (tx, rx) = oneshot::channel();
        (AbortTrigger(tx), Abort(rx.shared()))
    }

    pub fn is_aborted(&self) -> bool {
        matches!(self.0.clone().now_or_never(), Some(Ok(())))
    }

    /// Resolves once the signal fires (pending forever otherwise).
    pub fn fired(&self) -> impl Future<Output = ()> + 'static {
        let rx = self.0.clone();
        async move {
            if rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Error returned when an operation was aborted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aborted;

/// Run `future` unless/until `abort` fires (dropping the future on abort).
pub async fn abortable<F: Future>(future: F, abort: Option<&Abort>) -> Result<F::Output, Aborted> {
    let Some(abort) = abort else {
        return Ok(future.await);
    };
    if abort.is_aborted() {
        return Err(Aborted);
    }
    let future = std::pin::pin!(future);
    let fired = std::pin::pin!(abort.fired());
    match futures_util::future::select(future, fired).await {
        futures_util::future::Either::Left((output, _)) => Ok(output),
        futures_util::future::Either::Right(((), _)) => Err(Aborted),
    }
}

// ---------------------------------------------------------------------------
// Connection guard
// ---------------------------------------------------------------------------

/// What happens to a connection once its response has been read.
pub trait Release {
    /// The response body was read to its end: the connection may carry
    /// another request. (Dropping without calling this closes it.)
    fn reuse(self: Box<Self>);
}

/// Keeps a connection open while alive; dropping it closes the connection,
/// [`complete`](ConnectionGuard::complete) offers it for reuse.
pub struct ConnectionGuard(Box<dyn Release>);

impl ConnectionGuard {
    pub fn new(release: impl Release + 'static) -> Self {
        ConnectionGuard(Box::new(release))
    }

    /// The exchange finished cleanly.
    pub fn complete(self) {
        self.0.reuse();
    }
}

impl std::fmt::Debug for ConnectionGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectionGuard")
    }
}

struct CloseOnRelease(#[allow(dead_code)] oneshot::Sender<()>);

impl Release for CloseOnRelease {
    fn reuse(self: Box<Self>) {}
}

/// Create a guard (never reused) and a future that resolves when the guard
/// is dropped or completed.
pub fn connection_guard() -> (ConnectionGuard, impl Future<Output = ()> + 'static) {
    let (tx, rx) = oneshot::channel::<()>();
    (ConnectionGuard::new(CloseOnRelease(tx)), rx.map(|_| ()))
}

// ---------------------------------------------------------------------------
// Response body
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BodyError {
    #[error("The operation was aborted")]
    Aborted,

    #[error("Network connection lost: {0}")]
    Transport(String),

    #[error("{0}")]
    Decode(#[from] DecodeError),
}

/// Streaming response body: yields decoded chunks, owns the connection.
pub struct ResponseBody<B> {
    inner: Option<B>,
    decoder: Option<ContentDecoder>,
    guard: Option<ConnectionGuard>,
    abort: Option<Pin<Box<dyn Future<Output = ()>>>>,
}

impl<B> ResponseBody<B> {
    pub fn new(
        inner: B,
        decoder: Option<ContentDecoder>,
        guard: Option<ConnectionGuard>,
        abort: Option<&Abort>,
    ) -> Self {
        ResponseBody {
            inner: Some(inner),
            decoder,
            guard,
            abort: abort.map(|a| Box::pin(a.fired()) as Pin<Box<dyn Future<Output = ()>>>),
        }
    }

    /// The body ended cleanly: hand the connection back for reuse.
    fn finish(&mut self) {
        if let Some(guard) = self.guard.take() {
            guard.complete();
        }
        self.release();
    }

    /// Drop the underlying body and connection.
    fn release(&mut self) {
        self.inner = None;
        self.guard = None;
        self.abort = None;
        self.decoder = None;
    }

    fn fail(&mut self, err: BodyError) -> Poll<Option<Result<Bytes, BodyError>>> {
        self.release();
        Poll::Ready(Some(Err(err)))
    }
}

impl<B> Stream for ResponseBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    type Item = Result<Bytes, BodyError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        if let Some(abort) = this.abort.as_mut() {
            if abort.as_mut().poll(cx).is_ready() {
                return this.fail(BodyError::Aborted);
            }
        }

        loop {
            // Drain decoded output (in bounded chunks) before reading more.
            if let Some(decoder) = this.decoder.as_mut() {
                match decoder.next_chunk() {
                    Err(e) => return this.fail(e.into()),
                    Ok(Some(chunk)) => return Poll::Ready(Some(Ok(chunk))),
                    Ok(None) if decoder.is_done() => {
                        // Reusable only if nothing is left of the body.
                        match this.inner.as_mut().map(|inner| Pin::new(inner).poll_frame(cx)) {
                            None | Some(Poll::Ready(None)) => this.finish(),
                            _ => this.release(),
                        }
                        return Poll::Ready(None);
                    }
                    Ok(None) => {} // needs more input
                }
            }
            let Some(inner) = this.inner.as_mut() else {
                this.release();
                return Poll::Ready(None);
            };
            match Pin::new(inner).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Err(e))) => return this.fail(BodyError::Transport(e.to_string())),
                Poll::Ready(Some(Ok(frame))) => {
                    let Ok(data) = frame.into_data() else {
                        continue; // trailers
                    };
                    match this.decoder.as_mut() {
                        Some(decoder) => decoder.push(data),
                        None if data.is_empty() => {}
                        None => return Poll::Ready(Some(Ok(data))),
                    }
                }
                Poll::Ready(None) => match this.decoder.as_mut() {
                    Some(decoder) => {
                        decoder.finish_input();
                        // The body is fully read; keep the connection only
                        // if the decoder also ends cleanly.
                        this.inner = None;
                    }
                    None => {
                        this.finish();
                        return Poll::Ready(None);
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::decode::tests::{gzip, BROTLI_4MIB_OF_A};
    use crate::net::decode::MAX_DECODED_CHUNK;
    use futures_util::StreamExt;
    use http_body_util::StreamBody;

    type TestBody = StreamBody<futures_util::stream::Iter<std::vec::IntoIter<Result<http_body::Frame<Bytes>, String>>>>;

    fn body(chunks: Vec<Result<&[u8], &str>>) -> TestBody {
        let frames: Vec<Result<http_body::Frame<Bytes>, String>> = chunks
            .into_iter()
            .map(|c| c.map(|b| http_body::Frame::data(Bytes::copy_from_slice(b))).map_err(|e| e.to_string()))
            .collect();
        StreamBody::new(futures_util::stream::iter(frames))
    }

    async fn collect<B>(mut b: ResponseBody<B>) -> Result<Vec<u8>, BodyError>
    where
        B: Body<Data = Bytes> + Unpin,
        B::Error: std::fmt::Display,
    {
        let mut out = Vec::new();
        while let Some(chunk) = b.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(out)
    }

    #[tokio::test]
    async fn passes_chunks_through() {
        let b = ResponseBody::new(body(vec![Ok(b"ab"), Ok(b""), Ok(b"cd")]), None, None, None);
        assert_eq!(collect(b).await.unwrap(), b"abcd");
    }

    #[tokio::test]
    async fn yields_chunks_separately() {
        let mut b = ResponseBody::new(body(vec![Ok(b"ab"), Ok(b"cd")]), None, None, None);
        assert_eq!(&b.next().await.unwrap().unwrap()[..], b"ab");
        assert_eq!(&b.next().await.unwrap().unwrap()[..], b"cd");
        assert!(b.next().await.is_none());
        assert!(b.next().await.is_none());
    }

    #[tokio::test]
    async fn decodes_gzip_across_chunks() {
        let compressed = gzip(b"hello decoded world");
        let (a, rest) = compressed.split_at(5);
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(a), Ok(rest)]), decoder, None, None);
        assert_eq!(collect(b).await.unwrap(), b"hello decoded world");
    }

    /// Collect every yielded chunk, asserting none exceeds the decode cap.
    async fn collect_bounded<B>(mut b: ResponseBody<B>) -> Result<(usize, usize), BodyError>
    where
        B: Body<Data = Bytes> + Unpin,
        B::Error: std::fmt::Display,
    {
        let (mut total, mut chunks) = (0, 0);
        while let Some(chunk) = b.next().await {
            let chunk = chunk?;
            assert!(!chunk.is_empty(), "empty chunks must not be yielded");
            assert!(chunk.len() <= MAX_DECODED_CHUNK, "chunk of {} bytes exceeds the cap", chunk.len());
            total += chunk.len();
            chunks += 1;
        }
        Ok((total, chunks))
    }

    #[tokio::test]
    async fn gzip_bomb_is_decoded_in_bounded_chunks() {
        // ~4 KB of gzip that inflates to 4 MiB, delivered as a single frame.
        let plain = vec![b'a'; 4 << 20];
        let compressed = gzip(&plain);
        assert!(compressed.len() < 64 * 1024);
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(&compressed)]), decoder, None, None);
        let (total, chunks) = collect_bounded(b).await.unwrap();
        assert_eq!(total, plain.len());
        assert!(chunks >= plain.len() / MAX_DECODED_CHUNK);
    }

    #[tokio::test]
    async fn brotli_bomb_is_decoded_in_bounded_chunks() {
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"br"[..]));
        let b = ResponseBody::new(body(vec![Ok(BROTLI_4MIB_OF_A)]), decoder, None, None);
        assert_eq!(collect_bounded(b).await.unwrap().0, 4 << 20);
    }

    #[tokio::test]
    async fn bounded_gzip_decoding_with_many_small_frames() {
        let plain: Vec<u8> = (0..300_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        let compressed = gzip(&plain);
        let frames: Vec<Result<&[u8], &str>> = compressed.chunks(7).map(Ok).collect();
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let mut b = ResponseBody::new(body(frames), decoder, None, None);
        let mut out = Vec::new();
        while let Some(chunk) = b.next().await {
            let chunk = chunk.unwrap();
            assert!(chunk.len() <= MAX_DECODED_CHUNK);
            out.extend_from_slice(&chunk);
        }
        assert_eq!(out, plain);
    }

    #[tokio::test]
    async fn truncated_gzip_body_fails_stream() {
        let compressed = gzip(&b"truncated body ".repeat(1000));
        let cut = &compressed[..compressed.len() - 4];
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(cut)]), decoder, None, None);
        assert!(matches!(collect(b).await, Err(BodyError::Decode(_))));
    }

    #[tokio::test]
    async fn empty_gzip_body_is_empty() {
        let (guard, dropped) = connection_guard();
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![]), decoder, Some(guard), None);
        assert_eq!(collect(b).await.unwrap(), b"");
        dropped.await;
    }

    #[tokio::test]
    async fn decode_error_fails_stream() {
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(b"garbage garbage garbage")]), decoder, None, None);
        assert!(matches!(collect(b).await, Err(BodyError::Decode(_))));
    }

    #[tokio::test]
    async fn transport_error_fails_stream_and_releases_connection() {
        let (guard, dropped) = connection_guard();
        let mut b = ResponseBody::new(body(vec![Ok(b"a"), Err("reset")]), None, Some(guard), None);
        assert!(b.next().await.unwrap().is_ok());
        assert!(matches!(b.next().await, Some(Err(BodyError::Transport(_)))));
        dropped.await; // guard released
        assert!(b.next().await.is_none());
    }

    #[tokio::test]
    async fn end_of_body_releases_connection() {
        let (guard, dropped) = connection_guard();
        let mut b = ResponseBody::new(body(vec![Ok(b"a")]), None, Some(guard), None);
        while b.next().await.is_some() {}
        dropped.await;
    }

    #[tokio::test]
    async fn dropping_body_releases_connection() {
        let (guard, dropped) = connection_guard();
        let b = ResponseBody::new(body(vec![Ok(b"a")]), None, Some(guard), None);
        drop(b);
        dropped.await;
    }

    #[tokio::test]
    async fn abort_fails_stream_and_releases_connection() {
        let (guard, dropped) = connection_guard();
        let (trigger, abort) = Abort::new();
        let mut b = ResponseBody::new(body(vec![Ok(b"a"), Ok(b"b")]), None, Some(guard), Some(&abort));
        assert!(b.next().await.unwrap().is_ok());
        trigger.fire();
        assert_eq!(b.next().await, Some(Err(BodyError::Aborted)));
        dropped.await;
        assert!(b.next().await.is_none());
    }

    #[tokio::test]
    async fn abortable_returns_output_when_not_aborted() {
        let (_trigger, abort) = Abort::new();
        assert_eq!(abortable(async { 5 }, Some(&abort)).await, Ok(5));
        assert_eq!(abortable(async { 6 }, None).await, Ok(6));
    }

    #[tokio::test]
    async fn abortable_pre_aborted() {
        let (trigger, abort) = Abort::new();
        trigger.fire();
        assert!(abort.is_aborted());
        assert_eq!(abortable(async { 5 }, Some(&abort)).await, Err(Aborted));
    }

    #[tokio::test]
    async fn abortable_aborts_pending_future() {
        let (trigger, abort) = Abort::new();
        let pending = std::future::pending::<u8>();
        let (result, ()) = tokio::join!(abortable(pending, Some(&abort)), async move {
            tokio::task::yield_now().await;
            trigger.fire();
        });
        assert_eq!(result, Err(Aborted));
    }

    #[tokio::test]
    async fn dropped_trigger_never_aborts() {
        let (trigger, abort) = Abort::new();
        drop(trigger);
        assert!(!abort.is_aborted());
        assert_eq!(abortable(async { 1 }, Some(&abort)).await, Ok(1));
    }

    // --- connection reuse ------------------------------------------------

    struct Recorder(Rc<Cell<&'static str>>);

    impl Release for Recorder {
        fn reuse(self: Box<Self>) {
            self.0.set("reused");
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            if self.0.get() == "open" {
                self.0.set("closed");
            }
        }
    }

    fn recorder() -> (ConnectionGuard, Rc<Cell<&'static str>>) {
        let state = Rc::new(Cell::new("open"));
        (ConnectionGuard::new(Recorder(state.clone())), state)
    }

    use std::cell::Cell;
    use std::rc::Rc;

    #[tokio::test]
    async fn fully_read_body_offers_the_connection_for_reuse() {
        let (guard, state) = recorder();
        let b = ResponseBody::new(body(vec![Ok(b"ab"), Ok(b"cd")]), None, Some(guard), None);
        assert_eq!(collect(b).await.unwrap(), b"abcd");
        assert_eq!(state.get(), "reused");
    }

    #[tokio::test]
    async fn fully_decoded_body_offers_the_connection_for_reuse() {
        let (guard, state) = recorder();
        let compressed = gzip(b"hello");
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(&compressed)]), decoder, Some(guard), None);
        assert_eq!(collect(b).await.unwrap(), b"hello");
        assert_eq!(state.get(), "reused");
    }

    #[tokio::test]
    async fn partially_read_body_closes_the_connection() {
        let (guard, state) = recorder();
        let mut b = ResponseBody::new(body(vec![Ok(b"ab"), Ok(b"cd")]), None, Some(guard), None);
        b.next().await.unwrap().unwrap();
        drop(b);
        assert_eq!(state.get(), "closed");
    }

    #[tokio::test]
    async fn failed_body_closes_the_connection() {
        let (guard, state) = recorder();
        let b = ResponseBody::new(body(vec![Ok(b"a"), Err("reset")]), None, Some(guard), None);
        assert!(collect(b).await.is_err());
        assert_eq!(state.get(), "closed");
    }

    #[tokio::test]
    async fn undecodable_body_closes_the_connection() {
        let (guard, state) = recorder();
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(b"not gzip at all")]), decoder, Some(guard), None);
        assert!(collect(b).await.is_err());
        assert_eq!(state.get(), "closed");
    }

    #[tokio::test]
    async fn body_with_data_after_the_compressed_stream_closes_the_connection() {
        let (guard, state) = recorder();
        let mut compressed = gzip(b"hello");
        compressed.extend_from_slice(b"");
        let decoder = ContentDecoder::for_content_encoding(std::iter::once(&b"gzip"[..]));
        let b = ResponseBody::new(body(vec![Ok(&compressed), Ok(b"trailing junk")]), decoder, Some(guard), None);
        let _ = collect(b).await;
        assert_eq!(state.get(), "closed");
    }

    #[tokio::test]
    async fn aborted_body_closes_the_connection() {
        let (guard, state) = recorder();
        let (trigger, abort) = Abort::new();
        let mut b = ResponseBody::new(body(vec![Ok(b"a"), Ok(b"b")]), None, Some(guard), Some(&abort));
        b.next().await.unwrap().unwrap();
        trigger.fire();
        assert_eq!(b.next().await.unwrap().unwrap_err(), BodyError::Aborted);
        assert_eq!(state.get(), "closed");
    }
}
