//! Request bodies: what the fetch core is given ([`RequestBody`]) and what it
//! hands to hyper for one request hop ([`OutgoingBody`]).
//!
//! * Buffered bodies (string, `ArrayBuffer`, `Blob`, `FormData`, ...) are
//!   replayable: they are resent on 307/308 redirects and when a request is
//!   retried on a fresh connection. They are sent with a `Content-Length`.
//! * Stream bodies are one-shot and pulled only as fast as the connection
//!   accepts data (hyper polls the body when it can write). Without a known
//!   length they are sent with `Transfer-Encoding: chunked`; with a known length
//!   (e.g. a forwarded request with `Content-Length`) the stream must produce
//!   exactly that many bytes.
//!
//! wasm-independent: the binding layer adapts a JS `ReadableStream` into a
//! [`ByteStream`]; unit tests use in-memory streams.

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_util::Stream;
use http_body::{Body, Frame, SizeHint};

/// A request body source: chunks of bytes, or an error message.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, String>>>>;

/// The body of a fetch request.
#[derive(Clone, Default)]
pub enum RequestBody {
    /// No body (`null`).
    #[default]
    None,
    /// Buffered bytes (replayable).
    Bytes(Bytes),
    /// A one-shot stream. Clones share the stream: it can be taken once.
    Stream(StreamBody),
}

impl RequestBody {
    /// A stream body; `length` is the exact number of bytes it produces, if known.
    pub fn stream(stream: impl Stream<Item = Result<Bytes, String>> + 'static, length: Option<u64>) -> Self {
        RequestBody::Stream(StreamBody { slot: Rc::new(RefCell::new(Some(Box::pin(stream)))), length })
    }

    pub fn is_none(&self) -> bool {
        matches!(self, RequestBody::None)
    }

    pub fn is_stream(&self) -> bool {
        matches!(self, RequestBody::Stream(_))
    }

    /// The body for one request hop. A stream can only be taken once:
    /// `None` if it was already taken.
    pub fn outgoing(&self) -> Option<OutgoingBody> {
        Some(match self {
            RequestBody::None => OutgoingBody::empty(),
            RequestBody::Bytes(bytes) => OutgoingBody::bytes(bytes.clone()),
            RequestBody::Stream(s) => OutgoingBody::stream(s.slot.borrow_mut().take()?, s.length),
        })
    }

    /// Length announced in `Content-Length`, if the body has one.
    pub fn content_length(&self) -> Option<u64> {
        match self {
            RequestBody::None => Some(0),
            RequestBody::Bytes(bytes) => Some(bytes.len() as u64),
            RequestBody::Stream(s) => s.length,
        }
    }
}

impl From<Option<Vec<u8>>> for RequestBody {
    fn from(body: Option<Vec<u8>>) -> Self {
        body.map_or(RequestBody::None, |b| RequestBody::Bytes(Bytes::from(b)))
    }
}

impl From<Option<Bytes>> for RequestBody {
    fn from(body: Option<Bytes>) -> Self {
        body.map_or(RequestBody::None, RequestBody::Bytes)
    }
}

impl std::fmt::Debug for RequestBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestBody::None => f.write_str("None"),
            RequestBody::Bytes(b) => f.debug_tuple("Bytes").field(b).finish(),
            RequestBody::Stream(s) => f.debug_struct("Stream").field("length", &s.length).finish_non_exhaustive(),
        }
    }
}

impl PartialEq for RequestBody {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (RequestBody::None, RequestBody::None) => true,
            (RequestBody::Bytes(a), RequestBody::Bytes(b)) => a == b,
            (RequestBody::Stream(a), RequestBody::Stream(b)) => Rc::ptr_eq(&a.slot, &b.slot),
            _ => false,
        }
    }
}

impl Eq for RequestBody {}

/// A one-shot stream body, shared by the clones of a request.
#[derive(Clone)]
pub struct StreamBody {
    slot: Rc<RefCell<Option<ByteStream>>>,
    length: Option<u64>,
}

/// Errors produced while sending a request body.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BodyStreamError {
    /// The source stream failed (the message comes from the source).
    #[error("{0}")]
    Source(String),

    #[error("The request body is shorter than its Content-Length.")]
    TooShort,

    #[error("The request body is longer than its Content-Length.")]
    TooLong,
}

/// Progress of an [`OutgoingBody`], observable after hyper took ownership.
#[derive(Debug, Default)]
pub struct BodyProgress {
    complete: Cell<bool>,
    started: Cell<bool>,
}

impl BodyProgress {
    /// The whole body was handed to the connection.
    pub fn is_complete(&self) -> bool {
        self.complete.get()
    }

    /// Data was taken from a stream source (it can no longer be resent).
    pub fn is_started(&self) -> bool {
        self.started.get()
    }
}

/// The body of one request hop, as given to hyper.
pub struct OutgoingBody {
    state: State,
    progress: Rc<BodyProgress>,
}

enum State {
    Full(Option<Bytes>),
    Stream { stream: ByteStream, remaining: Option<u64> },
    Done,
}

impl OutgoingBody {
    pub fn empty() -> Self {
        Self::bytes(Bytes::new())
    }

    pub fn bytes(bytes: Bytes) -> Self {
        let body = OutgoingBody { state: State::Full(Some(bytes).filter(|b| !b.is_empty())), progress: Rc::default() };
        if matches!(body.state, State::Full(None)) {
            body.progress.complete.set(true);
        }
        body
    }

    pub fn stream(stream: ByteStream, length: Option<u64>) -> Self {
        let body = OutgoingBody { state: State::Stream { stream, remaining: length }, progress: Rc::default() };
        if length == Some(0) {
            // Nothing will be read (hyper does not poll a zero-length body).
            body.progress.complete.set(true);
        }
        body
    }

    pub fn progress(&self) -> Rc<BodyProgress> {
        self.progress.clone()
    }

    /// Whether this body came from a stream (and cannot be rebuilt).
    pub fn is_stream(&self) -> bool {
        matches!(self.state, State::Stream { .. })
    }

    fn finish(&mut self) {
        self.state = State::Done;
        self.progress.complete.set(true);
    }
}

impl Body for OutgoingBody {
    type Data = Bytes;
    type Error = BodyStreamError;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BodyStreamError>>> {
        let this = self.get_mut();
        loop {
            match &mut this.state {
                State::Done => return Poll::Ready(None),
                State::Full(bytes) => {
                    let data = bytes.take();
                    this.finish();
                    return Poll::Ready(data.map(|b| Ok(Frame::data(b))));
                }
                State::Stream { stream, remaining } => {
                    if *remaining == Some(0) {
                        this.finish();
                        return Poll::Ready(None);
                    }
                    let item = std::task::ready!(stream.as_mut().poll_next(cx));
                    match item {
                        Some(Ok(chunk)) if chunk.is_empty() => continue,
                        Some(Ok(chunk)) => {
                            this.progress.started.set(true);
                            if let Some(left) = remaining {
                                let len = chunk.len() as u64;
                                if len > *left {
                                    this.state = State::Done;
                                    return Poll::Ready(Some(Err(BodyStreamError::TooLong)));
                                }
                                *left -= len;
                                if *left == 0 {
                                    // Every announced byte is out; hyper stops here.
                                    this.progress.complete.set(true);
                                }
                            }
                            return Poll::Ready(Some(Ok(Frame::data(chunk))));
                        }
                        Some(Err(message)) => {
                            this.state = State::Done;
                            return Poll::Ready(Some(Err(BodyStreamError::Source(message))));
                        }
                        None if remaining.is_some() => {
                            this.state = State::Done;
                            return Poll::Ready(Some(Err(BodyStreamError::TooShort)));
                        }
                        None => {
                            this.finish();
                            return Poll::Ready(None);
                        }
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        match &self.state {
            State::Done | State::Full(None) => true,
            State::Stream { remaining, .. } => *remaining == Some(0),
            State::Full(Some(_)) => false,
        }
    }

    fn size_hint(&self) -> SizeHint {
        match &self.state {
            State::Done | State::Full(None) => SizeHint::with_exact(0),
            State::Full(Some(b)) => SizeHint::with_exact(b.len() as u64),
            State::Stream { remaining: Some(n), .. } => SizeHint::with_exact(*n),
            State::Stream { remaining: None, .. } => SizeHint::default(),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use futures_util::StreamExt;
    use http_body_util::BodyExt;

    /// A stream of the given chunks (errors as `Err(message)`).
    pub fn chunks(items: Vec<Result<&'static [u8], &'static str>>) -> impl Stream<Item = Result<Bytes, String>> {
        futures_util::stream::iter(
            items.into_iter().map(|i| i.map(Bytes::from_static).map_err(str::to_string)).collect::<Vec<_>>(),
        )
    }

    async fn collect(mut body: OutgoingBody) -> Result<Vec<u8>, BodyStreamError> {
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            out.extend_from_slice(&frame?.into_data().unwrap());
        }
        Ok(out)
    }

    #[tokio::test]
    async fn bytes_body_is_sent_once_and_completes() {
        let body = OutgoingBody::bytes(Bytes::from_static(b"hello"));
        let progress = body.progress();
        assert_eq!(body.size_hint().exact(), Some(5));
        assert!(!body.is_end_stream());
        assert!(!progress.is_complete());
        assert_eq!(collect(body).await.unwrap(), b"hello");
        assert!(progress.is_complete());
        assert!(!progress.is_started(), "only stream sources count as started");
    }

    #[tokio::test]
    async fn empty_body_is_complete_from_the_start() {
        let body = OutgoingBody::empty();
        assert!(body.is_end_stream());
        assert_eq!(body.size_hint().exact(), Some(0));
        assert!(body.progress().is_complete());
        assert_eq!(collect(body).await.unwrap(), b"");
    }

    #[tokio::test]
    async fn stream_body_passes_chunks_and_skips_empty_ones() {
        let body = OutgoingBody::stream(Box::pin(chunks(vec![Ok(b"ab"), Ok(b""), Ok(b"cd")])), None);
        let progress = body.progress();
        assert_eq!(body.size_hint().exact(), None, "unknown length: chunked");
        assert!(!body.is_end_stream());
        let mut body = body;
        assert_eq!(body.frame().await.unwrap().unwrap().into_data().unwrap(), "ab");
        assert!(progress.is_started());
        assert_eq!(body.frame().await.unwrap().unwrap().into_data().unwrap(), "cd");
        assert!(!progress.is_complete());
        assert!(body.frame().await.is_none());
        assert!(progress.is_complete());
        assert!(body.is_end_stream());
    }

    #[tokio::test]
    async fn stream_error_fails_the_body() {
        let body = OutgoingBody::stream(Box::pin(chunks(vec![Ok(b"ab"), Err("boom")])), None);
        let progress = body.progress();
        assert_eq!(collect(body).await, Err(BodyStreamError::Source("boom".into())));
        assert!(!progress.is_complete());
    }

    #[tokio::test]
    async fn stream_with_known_length() {
        let body = OutgoingBody::stream(Box::pin(chunks(vec![Ok(b"ab"), Ok(b"c")])), Some(3));
        let progress = body.progress();
        assert_eq!(body.size_hint().exact(), Some(3));
        assert_eq!(collect(body).await.unwrap(), b"abc");
        assert!(progress.is_complete());
    }

    #[tokio::test]
    async fn stream_with_known_length_completes_after_the_last_byte() {
        // hyper stops polling once Content-Length bytes are written, so the
        // body must count as complete without seeing the end of the source.
        let pending_tail = chunks(vec![Ok(b"abc")]).chain(futures_util::stream::pending());
        let mut body = OutgoingBody::stream(Box::pin(pending_tail), Some(3));
        let progress = body.progress();
        assert_eq!(body.frame().await.unwrap().unwrap().into_data().unwrap(), "abc");
        assert!(progress.is_complete());
        assert!(body.is_end_stream());
        assert!(body.frame().await.is_none());
    }

    #[tokio::test]
    async fn stream_shorter_than_its_length_fails() {
        let body = OutgoingBody::stream(Box::pin(chunks(vec![Ok(b"ab")])), Some(3));
        assert_eq!(collect(body).await, Err(BodyStreamError::TooShort));
    }

    #[tokio::test]
    async fn stream_longer_than_its_length_fails() {
        let body = OutgoingBody::stream(Box::pin(chunks(vec![Ok(b"ab"), Ok(b"cd")])), Some(3));
        assert_eq!(collect(body).await, Err(BodyStreamError::TooLong));
    }

    #[tokio::test]
    async fn zero_length_stream_is_complete_and_empty() {
        let body = OutgoingBody::stream(Box::pin(futures_util::stream::pending()), Some(0));
        assert!(body.is_end_stream());
        assert!(body.progress().is_complete());
        assert_eq!(collect(body).await.unwrap(), b"");
    }

    #[test]
    fn request_body_bytes_are_replayable() {
        let body = RequestBody::from(Some(b"abc".to_vec()));
        assert_eq!(body.content_length(), Some(3));
        assert!(body.outgoing().is_some());
        assert!(body.outgoing().is_some());
        assert_eq!(RequestBody::None.content_length(), Some(0));
    }

    #[test]
    fn request_body_stream_is_taken_once_across_clones() {
        let body = RequestBody::stream(chunks(vec![Ok(b"a")]), None);
        let clone = body.clone();
        assert_eq!(body, clone);
        assert!(body.is_stream());
        assert_eq!(body.content_length(), None);
        assert!(clone.outgoing().unwrap().is_stream());
        assert!(body.outgoing().is_none(), "the stream was already taken");
        assert_ne!(body, RequestBody::stream(chunks(vec![]), None));
    }
}
