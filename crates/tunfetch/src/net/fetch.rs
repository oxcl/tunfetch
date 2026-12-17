//! The fetch core: performs a request (following redirects) over connections
//! provided by a [`Connector`], and returns a streaming response.
//!
//! wasm-independent: the binding layer supplies a socket-backed connector and
//! converts [`FetchResponse`] into a JS `Response`; unit tests use in-memory
//! connections.

use std::cell::Cell;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use futures_channel::oneshot;
use http_body::Body;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::body::{abortable, Abort, ConnectionGuard, Release, ResponseBody};
use super::connection::{Connector, Io, Target};
use super::decode::ContentDecoder;
use super::pool::{KillSwitch, Pool, PooledConn, Reuse, Scope};
use super::redirect::{next_action, RedirectAction, RedirectError};
use super::request::{build_http_request, latin1_string, FetchRequest, RequestError};
use super::request_body::{BodyProgress, BodyStreamError, OutgoingBody};
use super::rt::spawn_local;
use super::transport::TransportOptions;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("{0}")]
    Request(#[from] RequestError),

    #[error("{0}")]
    Redirect(#[from] RedirectError),

    /// Connection establishment (socket, proxy tunnel, TLS) failed.
    #[error("{0}")]
    Connect(String),

    /// The HTTP exchange failed (connection lost, malformed response, ...).
    #[error("Network connection lost: {0}")]
    Http(String),

    /// Sending the request body failed (the source stream errored, or it did
    /// not match its Content-Length).
    #[error("Failed to send the request body: {0}")]
    RequestBody(BodyStreamError),

    #[error("The operation was aborted")]
    Aborted,
}

/// Response handed back to the binding layer.
pub struct FetchResponse {
    pub status: u16,
    pub status_text: String,
    /// Header list in wire order; repeated headers (e.g. `set-cookie`) are
    /// separate entries. Names are lowercase, values latin-1 decoded.
    pub headers: Vec<(String, String)>,
    /// `None` for null-body responses (HEAD requests, 204/205/304, 1xx).
    pub body: Option<ResponseBody<Incoming>>,
    /// Final URL (after redirects), without fragment.
    pub url: String,
    pub redirected: bool,
}

/// One received response, before redirect processing.
struct Hop {
    response: http::Response<Incoming>,
    guard: ConnectionGuard,
}

/// Largest redirect body read to keep its connection for the next hop.
const MAX_DRAINED_REDIRECT_BODY: u64 = 64 * 1024;

/// Perform `req`, following redirects according to its redirect mode.
///
/// Every hop uses an idle connection from the connector's keep-alive pool
/// when one is available (see [`Connector::reuse`]), or opens a fresh one
/// (so proxy/TLS settings apply to each hop). A connection is offered back
/// for reuse only once its response body was read to the end. If `abort`
/// fires before the response head arrives the in-flight connection is
/// closed and `FetchError::Aborted` returned; if it fires later, the
/// response body fails with `BodyError::Aborted`.
pub async fn fetch<C: Connector>(
    connector: &C,
    req: FetchRequest,
    abort: Option<Abort>,
) -> Result<FetchResponse, FetchError> {
    abortable(fetch_following_redirects(connector, req, abort.clone()), abort.as_ref())
        .await
        .unwrap_or(Err(FetchError::Aborted))
}

async fn fetch_following_redirects<C: Connector>(
    connector: &C,
    mut req: FetchRequest,
    abort: Option<Abort>,
) -> Result<FetchResponse, FetchError> {
    let mut redirects = 0u32;
    loop {
        let hop = send_once(connector, &req, abort.as_ref()).await?;
        let location = hop
            .response
            .headers()
            .get(http::header::LOCATION)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());

        match next_action(&req, hop.response.status(), location.as_deref(), redirects)? {
            RedirectAction::Return => return Ok(into_fetch_response(hop, &req, redirects > 0, abort.as_ref())),
            RedirectAction::Follow(next) => {
                discard_redirect(hop).await;
                redirects += 1;
                req = next;
            }
        }
    }
}

/// Read a small redirect body so its connection can carry the next hop (or
/// a later request); anything else closes the connection.
async fn discard_redirect(hop: Hop) {
    let Hop { response, guard } = hop;
    let declared = response
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let mut body = response.into_body();
    if !body.is_end_stream() && !declared.is_some_and(|n| n <= MAX_DRAINED_REDIRECT_BODY) {
        return;
    }
    loop {
        match std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
            None => return guard.complete(),
            Some(Ok(_)) => {}
            Some(Err(_)) => return,
        }
    }
}

/// Send one request (on a reused or fresh connection) and wait for the
/// response head.
async fn send_once<C: Connector>(
    connector: &C,
    req: &FetchRequest,
    abort: Option<&Abort>,
) -> Result<Hop, FetchError> {
    let target = Target::from_url(&req.url);
    let reuse = connector.reuse(&target);
    // A stream body can be sent once; redirects that would resend it are
    // rejected before we get here.
    let one_time = || FetchError::Redirect(RedirectError::OneTimeBody);
    let mut body = Some(req.body.outgoing().ok_or_else(one_time)?);
    // A request a closed connection handed back unsent.
    let mut unsent: Option<http::Request<OutgoingBody>> = None;
    let mut use_pool = true;

    loop {
        let idle = match (&reuse, use_pool) {
            (Some(reuse), true) => reuse.pool.checkout(&reuse.key),
            _ => None,
        };
        let mut conn = match idle {
            Some(conn) => conn,
            None => open(connector, &target, reuse.as_ref()).await?,
        };
        let request = match unsent.take() {
            Some(request) => request,
            None => {
                let body = match body.take() {
                    Some(body) => body,
                    None => req.body.outgoing().ok_or_else(one_time)?,
                };
                build_http_request(req, conn.request_form, conn.proxy_authorization.as_deref(), body)
                    .map_err(|e| FetchError::Http(e.to_string()))?
            }
        };
        let request_body = request.body().progress();
        let written_before = conn.written.get();
        let watching = watch_abort(abort, &conn.kill);

        match conn.sender.try_send_request(request).await {
            Ok(response) => {
                let exchange = Exchange {
                    conn,
                    pool: reuse.as_ref().map(|r| r.pool.clone()),
                    request_body,
                    _watching: watching,
                };
                return Ok(Hop { response, guard: ConnectionGuard::new(exchange) });
            }
            Err(mut err) => {
                let returned = err.take_message();
                let error = err.into_error();
                // A reused connection may have been closed by the server
                // while idle: retry on a fresh connection when that is safe.
                if conn.reused {
                    use_pool = false;
                    if let Some(request) = returned {
                        unsent = Some(request);
                        continue;
                    }
                    let nothing_sent = conn.written.get() == written_before;
                    let replayable = !req.body.is_stream();
                    if replayable && is_stale_connection(&error) && (nothing_sent || is_idempotent(&req.method)) {
                        continue;
                    }
                }
                return Err(exchange_error(&error));
            }
        }
    }
}

/// Open a fresh connection and start driving it in the background.
async fn open<C: Connector>(connector: &C, target: &Target, reuse: Option<&Reuse>) -> Result<PooledConn, FetchError> {
    let connection = connector.connect(target).await.map_err(FetchError::Connect)?;
    let written = Rc::new(Cell::new(0));
    let io = CountingIo { inner: connection.io, written: written.clone() };

    let (sender, conn) = hyper::client::conn::http1::Builder::new()
        .title_case_headers(true)
        .handshake::<_, OutgoingBody>(TokioIo::new(io))
        .await
        .map_err(|e| FetchError::Http(e.to_string()))?;

    // Drive the connection until it ends or is killed (the connection was
    // dropped: body discarded, aborted, evicted from the pool). Ending the
    // task drops the io, which closes the socket. The kill switch is polled
    // first so nothing more is read or written once it fires.
    let (kill, killed) = KillSwitch::new();
    spawn_local(async move {
        let _ = futures_util::future::select(killed, conn).await;
    });

    let (key, scope) = match reuse {
        Some(reuse) => (reuse.key.clone(), reuse.scope.clone()),
        None => (TransportOptions::default().connection_key(target), Rc::new(NoScope) as Rc<dyn Scope>),
    };
    Ok(PooledConn {
        sender,
        key,
        scope,
        request_form: connection.request_form,
        proxy_authorization: connection.proxy_authorization,
        written,
        kill,
        reused: false,
    })
}

/// Scope of connections that are never pooled.
struct NoScope;

impl Scope for NoScope {
    fn is_current(&self) -> bool {
        false
    }
}

/// Close the connection if `abort` fires during this exchange (even while
/// nobody reads the response body, e.g. while an upload is still running).
/// The watch ends when the returned sender is dropped.
fn watch_abort(abort: Option<&Abort>, kill: &KillSwitch) -> Option<oneshot::Sender<()>> {
    let fired = abort?.fired();
    let (done, ended) = oneshot::channel::<()>();
    let kill = kill.clone();
    spawn_local(async move {
        let fired = std::pin::pin!(fired);
        if let futures_util::future::Either::Left(_) = futures_util::future::select(fired, ended).await {
            kill.kill();
        }
    });
    Some(done)
}

/// One request/response on a connection. Dropped: the connection closes.
/// Completed (response body read to the end): offered back to the pool.
struct Exchange {
    conn: PooledConn,
    pool: Option<Rc<Pool>>,
    request_body: Rc<BodyProgress>,
    _watching: Option<oneshot::Sender<()>>,
}

impl Release for Exchange {
    fn reuse(self: Box<Self>) {
        let Exchange { conn, pool, request_body, _watching } = *self;
        drop(_watching);
        // An upload the server answered early would have to be finished
        // before the connection can carry another request.
        if let (Some(pool), true) = (pool, request_body.is_complete()) {
            pool.put(conn);
        }
    }
}

fn is_idempotent(method: &http::Method) -> bool {
    use http::Method;
    [Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE, Method::PUT, Method::DELETE].contains(method)
}

/// Whether `e` looks like a keep-alive connection the server had closed.
fn is_stale_connection(e: &hyper::Error) -> bool {
    use std::error::Error;
    if e.is_incomplete_message() || e.is_closed() || e.is_canceled() {
        return true;
    }
    let mut source = e.source();
    while let Some(err) = source {
        if err.downcast_ref::<BodyStreamError>().is_some() {
            return false;
        }
        if err.downcast_ref::<std::io::Error>().is_some() {
            return true;
        }
        source = err.source();
    }
    false
}

/// Counts the bytes the HTTP layer writes (to tell whether a failed request
/// may already have reached the server).
struct CountingIo {
    inner: Box<dyn Io>,
    written: Rc<Cell<u64>>,
}

impl CountingIo {
    fn count(&self, n: usize) {
        self.written.set(self.written.get() + n as u64);
    }
}

impl AsyncRead for CountingIo {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for CountingIo {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.count(n);
        }
        result
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = result {
            self.count(n);
        }
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Map a failed exchange to a `FetchError`: request body failures keep their
/// cause, anything else is a lost connection.
fn exchange_error(e: &hyper::Error) -> FetchError {
    use std::error::Error;
    let mut source = e.source();
    while let Some(err) = source {
        if let Some(body_error) = err.downcast_ref::<BodyStreamError>() {
            return FetchError::RequestBody(body_error.clone());
        }
        source = err.source();
    }
    match e.source() {
        Some(source) => FetchError::Http(format!("{e}: {source}")),
        None => FetchError::Http(e.to_string()),
    }
}

/// Statuses whose responses never have a body (fetch "null body status").
fn is_null_body_status(status: u16) -> bool {
    matches!(status, 101 | 103 | 204 | 205 | 304) || (100..200).contains(&status)
}

fn into_fetch_response(hop: Hop, req: &FetchRequest, redirected: bool, abort: Option<&Abort>) -> FetchResponse {
    let Hop { response, guard } = hop;
    let status = response.status();

    let status_text = match response.extensions().get::<hyper::ext::ReasonPhrase>() {
        Some(reason) => latin1_string(reason.as_bytes()),
        None => status.canonical_reason().unwrap_or("").to_string(),
    };

    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.as_str().to_string(), latin1_string(value.as_bytes())))
        .collect();

    let null_body = req.method == http::Method::HEAD || is_null_body_status(status.as_u16());
    let body = if null_body {
        // Nothing to read: the connection is done with this exchange.
        if response.body().is_end_stream() {
            guard.complete();
        }
        None
    } else {
        let decoder = ContentDecoder::for_headers(response.headers());
        Some(ResponseBody::new(response.into_body(), decoder, Some(guard), abort))
    };

    FetchResponse {
        status: status.as_u16(),
        status_text,
        headers,
        body,
        url: req.url.to_string(),
        redirected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::body::BodyError;
    use crate::net::connection::{RequestForm, Scheme};
    use crate::net::decode::tests::{deflate, gzip, BROTLI_JSON, BROTLI_JSON_PLAIN};
    use crate::net::test_utils::{reply, reply_with_body, MockConnector, MockReply};
    use futures_util::StreamExt;

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    fn run<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, redirect: &str) -> FetchRequest {
        FetchRequest::from_parts(
            url,
            method,
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body.map(|b| b.to_vec()),
            redirect,
        )
        .unwrap()
    }

    async fn text(res: FetchResponse) -> Result<String, BodyError> {
        let mut body = res.body.expect("response has a body");
        let mut out = Vec::new();
        while let Some(chunk) = body.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(String::from_utf8(out).unwrap())
    }

    fn header<'a>(res: &'a FetchResponse, name: &str) -> Vec<&'a str> {
        res.headers.iter().filter(|(n, _)| n == name).map(|(_, v)| v.as_str()).collect()
    }

    // --- request serialisation -------------------------------------------

    #[test]
    fn get_request_on_the_wire() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let req = request("GET", "http://example.com:8080/p?q=1#frag", &[("authorization", "Basic abc"), ("x-custom", "v")], None, "follow");
            let res = fetch(&c, req, None).await.unwrap();
            assert_eq!(text(res).await.unwrap(), "ok");

            let reqs = c.requests();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].request_line(), "GET /p?q=1 HTTP/1.1");
            assert_eq!(reqs[0].target, Target { scheme: Scheme::Http, host: "example.com".into(), port: 8080 });
            // Title-case names like Workers fetch(); Host first; no body headers for GET.
            assert_eq!(reqs[0].header_lines(), ["Host: example.com:8080", "Authorization: Basic abc", "X-Custom: v"]);
        });
    }

    #[test]
    fn delete_without_body_sends_zero_content_length() {
        // Regression for the "DELETE hangs" bug, and parity with workerd which
        // sends `Content-Length: 0` for body-less non-GET/HEAD requests.
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let res = fetch(&c, request("DELETE", "http://a.com/delete", &[], None, "follow"), None).await.unwrap();
            assert_eq!(res.status, 200);
            let reqs = c.requests();
            assert_eq!(reqs[0].request_line(), "DELETE /delete HTTP/1.1");
            assert_eq!(reqs[0].header("content-length"), ["0"]);
        });
    }

    #[test]
    fn post_body_is_sent_with_content_length() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let req = request("POST", "http://a.com/post", &[("content-type", "application/json")], Some(b"{\"k\":1}"), "follow");
            fetch(&c, req, None).await.unwrap();
            let r = &c.requests()[0];
            assert_eq!(r.header("content-length"), ["7"]);
            assert_eq!(r.header("content-type"), ["application/json"]);
            assert_eq!(r.body, b"{\"k\":1}");
        });
    }

    #[test]
    fn absolute_form_and_proxy_authorization_from_connector() {
        run(async {
            let mut c = MockConnector::new(|_| reply(OK));
            c.form = RequestForm::Absolute;
            c.proxy_authorization = Some("Basic dTpw".into());
            fetch(&c, FetchRequest::get("http://a.com/x?y").unwrap(), None).await.unwrap();
            let r = &c.requests()[0];
            assert_eq!(r.request_line(), "GET http://a.com/x?y HTTP/1.1");
            assert_eq!(r.header("proxy-authorization"), ["Basic dTpw"]);
        });
    }

    // --- response head ---------------------------------------------------

    #[test]
    fn status_text_comes_from_reason_phrase() {
        run(async {
            for (raw, expected) in [
                ("HTTP/1.1 200 Fine Thanks\r\nContent-Length: 0\r\n\r\n", "Fine Thanks"),
                ("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", "OK"),
                ("HTTP/1.1 200 \r\nContent-Length: 0\r\n\r\n", ""),
                ("HTTP/1.1 418 I'm a teapot\r\nContent-Length: 0\r\n\r\n", "I'm a teapot"),
            ] {
                let c = MockConnector::new(move |_| reply(raw));
                let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
                assert_eq!(res.status_text, expected);
            }
        });
    }

    #[test]
    fn repeated_headers_stay_separate() {
        run(async {
            let c = MockConnector::new(|_| {
                reply("HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nX-Multi: x\r\nX-Multi: y\r\nContent-Length: 0\r\n\r\n")
            });
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert_eq!(header(&res, "set-cookie"), ["a=1", "b=2"]);
            assert_eq!(header(&res, "x-multi"), ["x", "y"]);
        });
    }

    #[test]
    fn non_ascii_header_bytes_are_latin1_decoded() {
        run(async {
            let c = MockConnector::new(|_| {
                MockReply::Bytes(b"HTTP/1.1 200 OK\r\nX-Name: caf\xe9\r\nContent-Length: 0\r\n\r\n".to_vec())
            });
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert_eq!(header(&res, "x-name"), ["caf\u{e9}"]);
        });
    }

    #[test]
    fn null_body_responses() {
        run(async {
            let c = MockConnector::new(|r| {
                if r.request_line().starts_with("HEAD") {
                    reply("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n")
                } else if r.request_line().contains("/204") {
                    reply("HTTP/1.1 204 No Content\r\n\r\n")
                } else {
                    reply("HTTP/1.1 304 Not Modified\r\nContent-Length: 10\r\n\r\n")
                }
            });
            let head = fetch(&c, request("HEAD", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert!(head.body.is_none());
            assert_eq!(header(&head, "content-length"), ["10"]);
            let no_content = fetch(&c, FetchRequest::get("http://a.com/204").unwrap(), None).await.unwrap();
            assert!(no_content.body.is_none());
            let not_modified = fetch(&c, FetchRequest::get("http://a.com/304").unwrap(), None).await.unwrap();
            assert!(not_modified.body.is_none());
            c.wait_closed(3).await;
        });
    }

    #[test]
    fn plain_response_url_and_not_redirected() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let res = fetch(&c, FetchRequest::get("http://a.com/x#f").unwrap(), None).await.unwrap();
            assert_eq!(res.url, "http://a.com/x");
            assert!(!res.redirected);
        });
    }

    // --- redirects -------------------------------------------------------

    fn redirect_server(code: u16, location: &'static str) -> MockConnector {
        MockConnector::new(move |r| {
            if r.request_line().contains("/start") {
                reply_with_body(&format!("HTTP/1.1 {code} Moved\r\nLocation: {location}\r\nContent-Length: 4\r\n\r\n"), b"redi")
            } else {
                reply(OK)
            }
        })
    }

    #[test]
    fn follows_redirect_on_a_new_connection() {
        run(async {
            let c = redirect_server(302, "/final?x=1");
            let res = fetch(&c, FetchRequest::get("http://a.com/start").unwrap(), None).await.unwrap();
            assert_eq!(res.status, 200);
            assert_eq!(res.url, "http://a.com/final?x=1");
            assert!(res.redirected);
            assert_eq!(text(res).await.unwrap(), "ok");
            let reqs = c.requests();
            assert_eq!(reqs[1].request_line(), "GET /final?x=1 HTTP/1.1");
            assert_eq!(c.state.borrow().connects.len(), 2);
            c.wait_closed(2).await;
        });
    }

    #[test]
    fn redirect_to_other_host_and_scheme_uses_new_target() {
        run(async {
            let c = redirect_server(301, "https://other.com:8443/final");
            let res = fetch(&c, FetchRequest::get("http://a.com/start").unwrap(), None).await.unwrap();
            assert_eq!(res.url, "https://other.com:8443/final");
            let connects = c.state.borrow().connects.clone();
            assert_eq!(connects[1], Target { scheme: Scheme::Https, host: "other.com".into(), port: 8443 });
            assert_eq!(c.requests()[1].header("host"), ["other.com:8443"]);
        });
    }

    #[test]
    fn post_302_becomes_get_and_drops_body() {
        run(async {
            let c = redirect_server(302, "/final");
            let req = request("POST", "http://a.com/start", &[("content-type", "text/plain"), ("x-keep", "1")], Some(b"hello"), "follow");
            fetch(&c, req, None).await.unwrap();
            let r = &c.requests()[1];
            assert_eq!(r.request_line(), "GET /final HTTP/1.1");
            assert!(r.body.is_empty());
            assert!(r.header("content-length").is_empty());
            // workerd keeps Content-Type on the rewritten GET.
            assert_eq!(r.header("content-type"), ["text/plain"]);
            assert_eq!(r.header("x-keep"), ["1"]);
        });
    }

    #[test]
    fn redirect_307_resends_body() {
        run(async {
            let c = redirect_server(307, "/final");
            let req = request("POST", "http://a.com/start", &[], Some(b"hello"), "follow");
            fetch(&c, req, None).await.unwrap();
            let r = &c.requests()[1];
            assert_eq!(r.request_line(), "POST /final HTTP/1.1");
            assert_eq!(r.body, b"hello");
        });
    }

    #[test]
    fn cross_origin_redirect_strips_authorization() {
        run(async {
            let c = redirect_server(302, "http://b.com/final");
            let req = request("GET", "http://a.com/start", &[("authorization", "secret"), ("cookie", "c=1")], None, "follow");
            fetch(&c, req, None).await.unwrap();
            let r = &c.requests()[1];
            assert!(r.header("authorization").is_empty());
            assert_eq!(r.header("cookie"), ["c=1"]);
        });
    }

    #[test]
    fn manual_redirect_returns_redirect_response() {
        run(async {
            let c = redirect_server(302, "/final");
            let res = fetch(&c, request("GET", "http://a.com/start", &[], None, "manual"), None).await.unwrap();
            assert_eq!(res.status, 302);
            assert_eq!(header(&res, "location"), ["/final"]);
            assert_eq!(res.url, "http://a.com/start");
            assert!(!res.redirected);
            assert_eq!(text(res).await.unwrap(), "redi");
            assert_eq!(c.requests().len(), 1);
        });
    }

    #[test]
    fn error_redirect_mode_fails() {
        run(async {
            let c = redirect_server(302, "/final");
            let err = fetch(&c, request("GET", "http://a.com/start", &[], None, "error"), None).await.err().unwrap();
            assert_eq!(err, FetchError::Redirect(RedirectError::RedirectNotAllowed));
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn too_many_redirects() {
        run(async {
            let c = MockConnector::new(|_| reply("HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\n\r\n"));
            let err = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.err().unwrap();
            assert_eq!(err, FetchError::Redirect(RedirectError::TooManyRedirects));
            assert_eq!(c.requests().len(), 21);
            c.wait_closed(21).await;
        });
    }

    #[test]
    fn redirect_without_location_is_returned() {
        run(async {
            let c = MockConnector::new(|_| reply("HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n"));
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert_eq!(res.status, 302);
            assert!(!res.redirected);
        });
    }

    // --- decoding --------------------------------------------------------

    fn encoded_server(encoding: &'static str, body: Vec<u8>) -> MockConnector {
        MockConnector::new(move |_| {
            reply_with_body(
                &format!("HTTP/1.1 200 OK\r\nContent-Encoding: {encoding}\r\nContent-Length: {}\r\n\r\n", body.len()),
                &body,
            )
        })
    }

    #[test]
    fn gzip_body_is_decoded_headers_kept() {
        run(async {
            let compressed = gzip(b"{\"gzipped\":true}");
            let len = compressed.len().to_string();
            let c = encoded_server("gzip", compressed);
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert_eq!(header(&res, "content-encoding"), ["gzip"]);
            assert_eq!(header(&res, "content-length"), [len.as_str()]);
            assert_eq!(text(res).await.unwrap(), "{\"gzipped\":true}");
            // like workerd, no Accept-Encoding is added
            assert!(c.requests()[0].header("accept-encoding").is_empty());
        });
    }

    #[test]
    fn brotli_body_is_decoded() {
        run(async {
            let c = encoded_server("br", BROTLI_JSON.to_vec());
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert_eq!(text(res).await.unwrap().as_bytes(), BROTLI_JSON_PLAIN);
        });
    }

    #[test]
    fn deflate_body_is_passed_through() {
        run(async {
            let compressed = deflate(b"raw");
            let c = encoded_server("deflate", compressed.clone());
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            let mut body = res.body.unwrap();
            let mut out = Vec::new();
            while let Some(chunk) = body.next().await {
                out.extend_from_slice(&chunk.unwrap());
            }
            assert_eq!(out, compressed);
        });
    }

    // --- streaming & connection lifetime ---------------------------------

    #[test]
    fn body_streams_before_response_completes() {
        run(async {
            let (tx, rx) = futures_channel::oneshot::channel();
            let rx = std::cell::RefCell::new(Some(rx));
            let c = MockConnector::new(move |_| {
                MockReply::Delayed(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n".to_vec(),
                    rx.borrow_mut().take().unwrap(),
                )
            });
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            let mut body = res.body.unwrap();
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"first");
            tx.send(b"6\r\nsecond\r\n0\r\n\r\n".to_vec()).unwrap();
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"second");
            assert!(body.next().await.is_none());
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn dropping_body_mid_stream_closes_connection() {
        run(async {
            let (_tx, rx) = futures_channel::oneshot::channel::<Vec<u8>>();
            let rx = std::cell::RefCell::new(Some(rx));
            let c = MockConnector::new(move |_| {
                MockReply::Delayed(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n".to_vec(),
                    rx.borrow_mut().take().unwrap(),
                )
            });
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            let mut body = res.body.unwrap();
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"first");
            assert_eq!(c.closed(), 0);
            drop(body);
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn dropping_unread_response_closes_connection() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            drop(res);
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn abort_while_waiting_for_response_closes_connection() {
        run(async {
            let c = MockConnector::new(|_| MockReply::Silent);
            let (trigger, abort) = Abort::new();
            let (result, ()) = tokio::join!(fetch(&c, FetchRequest::get("http://a.com/").unwrap(), Some(abort)), async {
                while c.requests().is_empty() {
                    tokio::task::yield_now().await;
                }
                trigger.fire();
            });
            assert_eq!(result.err().unwrap(), FetchError::Aborted);
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn pre_aborted_fetch_does_not_connect() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let (trigger, abort) = Abort::new();
            trigger.fire();
            let err = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), Some(abort)).await.err().unwrap();
            assert_eq!(err, FetchError::Aborted);
            assert!(c.state.borrow().connects.is_empty());
        });
    }

    #[test]
    fn abort_during_body_errors_stream_and_closes_connection() {
        run(async {
            let (_tx, rx) = futures_channel::oneshot::channel::<Vec<u8>>();
            let rx = std::cell::RefCell::new(Some(rx));
            let c = MockConnector::new(move |_| {
                MockReply::Delayed(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n".to_vec(),
                    rx.borrow_mut().take().unwrap(),
                )
            });
            let (trigger, abort) = Abort::new();
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), Some(abort)).await.unwrap();
            let mut body = res.body.unwrap();
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"first");
            trigger.fire();
            // The connection is torn down even without further reads...
            c.wait_closed(1).await;
            // ...and the stream reports the abort.
            assert_eq!(body.next().await, Some(Err(BodyError::Aborted)));
        });
    }

    // --- errors ----------------------------------------------------------

    #[test]
    fn connect_error_is_reported() {
        run(async {
            let mut c = MockConnector::new(|_| reply(OK));
            c.fail_with = Some("proxy refused".into());
            let err = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.err().unwrap();
            assert_eq!(err, FetchError::Connect("proxy refused".into()));
            assert_eq!(err.to_string(), "proxy refused");
        });
    }

    #[test]
    fn connection_closed_before_response_is_http_error() {
        run(async {
            let c = MockConnector::new(|_| MockReply::Bytes(Vec::new()));
            let err = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.err().unwrap();
            assert!(matches!(err, FetchError::Http(_)), "{err:?}");
        });
    }

    #[test]
    fn truncated_body_is_a_stream_error() {
        run(async {
            let c = MockConnector::new(|_| reply("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort"));
            let res = fetch(&c, FetchRequest::get("http://a.com/").unwrap(), None).await.unwrap();
            assert!(matches!(text(res).await, Err(BodyError::Transport(_))));
        });
    }

    // --- streamed request bodies ----------------------------------------

    use crate::net::request_body::tests::chunks;
    use crate::net::request_body::{BodyStreamError, RequestBody};
    use std::cell::Cell;
    use std::rc::Rc;

    fn stream_request(method: &str, url: &str, body: RequestBody) -> FetchRequest {
        FetchRequest::from_parts(url, method, vec![], body, "follow").unwrap()
    }

    /// Endless 1 KiB chunks, counting how many were pulled.
    fn endless_source(pulls: Rc<Cell<usize>>) -> impl futures_util::Stream<Item = Result<bytes::Bytes, String>> {
        futures_util::stream::repeat_with(move || {
            pulls.set(pulls.get() + 1);
            Ok(bytes::Bytes::from(vec![b'x'; 1024]))
        })
    }

    /// Sets the flag when dropped (to observe that a source was released).
    struct DropFlag(Rc<Cell<bool>>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[test]
    fn stream_body_is_sent_chunked() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let body = RequestBody::stream(chunks(vec![Ok(b"stream-"), Ok(b""), Ok(b"body")]), None);
            let res = fetch(&c, stream_request("POST", "http://a.com/up", body), None).await.unwrap();
            assert_eq!(text(res).await.unwrap(), "ok");
            let r = &c.requests()[0];
            assert!(r.is_chunked(), "{}", r.head);
            assert!(r.header("content-length").is_empty());
            assert_eq!(r.header_lines().last().unwrap(), &"Transfer-Encoding: chunked");
            assert_eq!(r.body, b"stream-body");
        });
    }

    #[test]
    fn empty_stream_body_is_sent_chunked() {
        // like workerd: an empty ReadableStream is still a chunked body
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let body = RequestBody::stream(chunks(vec![]), None);
            fetch(&c, stream_request("PUT", "http://a.com/up", body), None).await.unwrap();
            let r = &c.requests()[0];
            assert!(r.is_chunked());
            assert!(r.body.is_empty());
        });
    }

    #[test]
    fn stream_body_with_known_length_uses_content_length() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let body = RequestBody::stream(chunks(vec![Ok(b"abc"), Ok(b"de")]), Some(5));
            fetch(&c, stream_request("POST", "http://a.com/up", body), None).await.unwrap();
            let r = &c.requests()[0];
            assert!(!r.is_chunked());
            assert_eq!(r.header("content-length"), ["5"]);
            assert_eq!(r.body, b"abcde");
        });
    }

    #[test]
    fn large_stream_body_arrives_intact() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let pulls = Rc::new(Cell::new(0));
            let source = endless_source(pulls.clone()).take(2048); // 2 MiB
            fetch(&c, stream_request("POST", "http://a.com/up", RequestBody::stream(source, None)), None).await.unwrap();
            assert_eq!(c.requests()[0].body.len(), 2048 * 1024);
            assert_eq!(pulls.get(), 2048);
        });
    }

    #[test]
    fn stream_body_is_pulled_only_as_fast_as_the_connection_accepts() {
        run(async {
            let mut c = MockConnector::new(|_| MockReply::Stall);
            c.read_bodies = false; // the server never reads the body
            let pulls = Rc::new(Cell::new(0));
            let body = RequestBody::stream(endless_source(pulls.clone()), None);
            let request = stream_request("POST", "http://a.com/up", body);
            let fetching = fetch(&c, request, None);
            let res = tokio::time::timeout(std::time::Duration::from_millis(200), fetching).await;
            assert!(res.is_err(), "no response while the upload is stuck");
            let pulled = pulls.get();
            // 64 KiB transport buffer + hyper's bounded write queue; without
            // backpressure the endless source would be pulled forever.
            assert!(pulled > 0 && pulled < 200, "pulled {pulled} chunks");
        });
    }

    #[test]
    fn failing_source_rejects_and_closes_connection() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let body = RequestBody::stream(chunks(vec![Ok(b"first"), Err("boom")]), None);
            let err = fetch(&c, stream_request("POST", "http://a.com/up", body), None).await.err().unwrap();
            assert_eq!(err, FetchError::RequestBody(BodyStreamError::Source("boom".into())));
            assert_eq!(err.to_string(), "Failed to send the request body: boom");
            c.wait_closed(1).await;
            assert!(c.requests().is_empty(), "the server never saw a complete request");
        });
    }

    #[test]
    fn stream_shorter_than_content_length_rejects() {
        run(async {
            let c = MockConnector::new(|_| reply(OK));
            let body = RequestBody::stream(chunks(vec![Ok(b"abc")]), Some(10));
            let err = fetch(&c, stream_request("POST", "http://a.com/up", body), None).await.err().unwrap();
            assert_eq!(err, FetchError::RequestBody(BodyStreamError::TooShort));
            c.wait_closed(1).await;
        });
    }

    #[test]
    fn abort_during_upload_releases_source_and_closes_connection() {
        run(async {
            let mut c = MockConnector::new(|_| MockReply::Silent);
            c.read_bodies = false;
            let released = Rc::new(Cell::new(false));
            let flag = DropFlag(released.clone());
            let source = chunks(vec![Ok(b"first")]).chain(futures_util::stream::pending()).map(move |c| {
                let _keep = &flag;
                c
            });
            let (trigger, abort) = Abort::new();
            let request = stream_request("POST", "http://a.com/up", RequestBody::stream(source, None));
            let (result, ()) = tokio::join!(fetch(&c, request, Some(abort)), async {
                c.wait_requests(1).await;
                trigger.fire();
            });
            assert_eq!(result.err().unwrap(), FetchError::Aborted);
            c.wait_closed(1).await;
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
            assert!(released.get(), "the source stream was released");
        });
    }

    #[test]
    fn redirect_307_with_stream_body_rejects() {
        run(async {
            for code in [301, 302, 307, 308] {
                let c = redirect_server(code, "/final");
                let body = RequestBody::stream(chunks(vec![Ok(b"payload")]), None);
                let err = fetch(&c, stream_request("POST", "http://a.com/start", body), None).await.err().unwrap();
                assert_eq!(err, FetchError::Redirect(RedirectError::OneTimeBody), "{code}");
                assert_eq!(c.requests().len(), 1);
                assert_eq!(c.requests()[0].body, b"payload");
            }
        });
    }

    #[test]
    fn redirect_303_with_stream_body_follows_as_get() {
        run(async {
            let c = redirect_server(303, "/final");
            let body = RequestBody::stream(chunks(vec![Ok(b"payload")]), None);
            let res = fetch(&c, stream_request("PUT", "http://a.com/start", body), None).await.unwrap();
            assert_eq!(res.status, 200);
            let r = &c.requests()[1];
            assert_eq!(r.request_line(), "GET /final HTTP/1.1");
            assert!(r.body.is_empty());
            assert!(!r.is_chunked());
        });
    }

    #[test]
    fn manual_redirect_with_stream_body_returns_the_redirect() {
        run(async {
            let c = redirect_server(307, "/final");
            let body = RequestBody::stream(chunks(vec![Ok(b"payload")]), None);
            let mut req = stream_request("POST", "http://a.com/start", body);
            req.redirect = crate::net::request::RedirectMode::Manual;
            let res = fetch(&c, req, None).await.unwrap();
            assert_eq!(res.status, 307);
        });
    }

    // --- keep-alive (connection reuse) -----------------------------------

    use crate::net::test_utils::keep_alive;
    use std::cell::RefCell;

    const KA_OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    async fn get_text(c: &MockConnector, url: &str) -> String {
        let res = fetch(c, request("GET", url, &[], None, "follow"), None).await.unwrap();
        text(res).await.unwrap()
    }

    /// Let connection tasks run (return connections to the pool etc.).
    async fn settle() {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    }

    fn conns(c: &MockConnector) -> Vec<usize> {
        c.requests().iter().map(|r| r.conn).collect()
    }

    #[test]
    fn sequential_requests_reuse_the_connection() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            for _ in 0..3 {
                assert_eq!(get_text(&c, "http://a.com/x").await, "ok");
                settle().await;
            }
            assert_eq!(c.connects(), 1);
            assert_eq!(conns(&c), [0, 0, 0]);
        });
    }

    #[test]
    fn without_a_pool_every_request_gets_a_connection() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK));
            for _ in 0..2 {
                get_text(&c, "http://a.com/x").await;
                settle().await;
            }
            assert_eq!(c.connects(), 2);
            c.wait_closed(2).await;
        });
    }

    #[test]
    fn chunked_and_compressed_bodies_release_the_connection_when_read() {
        run(async {
            let gz = gzip(b"compressed");
            let c = MockConnector::new(move |r| {
                if r.request_line().contains("/gzip") {
                    let mut raw = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", gz.len()).into_bytes();
                    raw.extend_from_slice(&gz);
                    MockReply::KeepAlive(raw)
                } else {
                    keep_alive("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n")
                }
            })
            .with_pool();
            assert_eq!(get_text(&c, "http://a.com/chunked").await, "ok");
            settle().await;
            assert_eq!(get_text(&c, "http://a.com/gzip").await, "compressed");
            settle().await;
            assert_eq!(get_text(&c, "http://a.com/chunked").await, "ok");
            assert_eq!(c.connects(), 1);
        });
    }

    #[test]
    fn null_body_responses_release_the_connection() {
        run(async {
            let c = MockConnector::new(|r| {
                if r.request_line().starts_with("HEAD") {
                    keep_alive("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n")
                } else {
                    keep_alive("HTTP/1.1 204 No Content\r\n\r\n")
                }
            })
            .with_pool();
            let res = fetch(&c, request("HEAD", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert!(res.body.is_none());
            drop(res);
            settle().await;
            let res = fetch(&c, request("DELETE", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert_eq!(res.status, 204);
            drop(res);
            settle().await;
            fetch(&c, request("HEAD", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert_eq!(c.connects(), 1);
        });
    }

    #[test]
    fn concurrent_requests_use_separate_connections() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            let a = fetch(&c, request("GET", "http://a.com/1", &[], None, "follow"), None).await.unwrap();
            let b = fetch(&c, request("GET", "http://a.com/2", &[], None, "follow"), None).await.unwrap();
            assert_eq!(c.connects(), 2);
            // interleaved reads
            assert_eq!(text(b).await.unwrap(), "ok");
            assert_eq!(text(a).await.unwrap(), "ok");
            settle().await;
            get_text(&c, "http://a.com/3").await;
            settle().await;
            get_text(&c, "http://a.com/4").await;
            assert_eq!(c.connects(), 2, "both connections were reusable");
        });
    }

    #[test]
    fn partially_read_body_closes_the_connection() {
        run(async {
            let c = MockConnector::new(|_| {
                MockReply::KeepAlive(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n".to_vec())
            })
            .with_pool();
            let res = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            let mut body = res.body.unwrap();
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"one");
            drop(body); // cancelled mid-body
            c.wait_closed(1).await;
            let _ = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert_eq!(c.connects(), 2);
        });
    }

    #[test]
    fn unread_body_closes_the_connection() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            let res = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            drop(res);
            c.wait_closed(1).await;
            get_text(&c, "http://a.com/").await;
            assert_eq!(c.connects(), 2);
        });
    }

    #[test]
    fn aborted_response_closes_the_connection() {
        run(async {
            let c = MockConnector::new(|_| {
                MockReply::KeepAlive(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n".to_vec())
            })
            .with_pool();
            let (trigger, abort) = Abort::new();
            let res = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), Some(abort)).await.unwrap();
            trigger.fire();
            assert_eq!(text(res).await.unwrap_err(), BodyError::Aborted);
            c.wait_closed(1).await;
            let _ = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert_eq!(c.connects(), 2);
        });
    }

    #[test]
    fn connection_close_response_is_not_reused() {
        run(async {
            let c = MockConnector::new(|_| keep_alive("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok")).with_pool();
            get_text(&c, "http://a.com/").await;
            c.wait_closed(1).await;
            get_text(&c, "http://a.com/").await;
            assert_eq!(c.connects(), 2);
        });
    }

    #[test]
    fn http_1_0_response_is_not_reused() {
        run(async {
            let c = MockConnector::new(|_| keep_alive("HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok")).with_pool();
            get_text(&c, "http://a.com/").await;
            c.wait_closed(1).await;
            get_text(&c, "http://a.com/").await;
            assert_eq!(c.connects(), 2);
        });
    }

    #[test]
    fn failed_body_closes_the_connection() {
        run(async {
            // gzip header promises data that never decodes
            let c = MockConnector::new(|_| {
                keep_alive("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 5\r\n\r\nnotgz")
            })
            .with_pool();
            let res = fetch(&c, request("GET", "http://a.com/", &[], None, "follow"), None).await.unwrap();
            assert!(text(res).await.is_err());
            c.wait_closed(1).await;
            assert_eq!(c.connects(), 1);
        });
    }

    #[test]
    fn redirect_to_the_same_origin_reuses_the_connection() {
        run(async {
            let c = MockConnector::new(|r| {
                if r.request_line().contains("/start") {
                    keep_alive("HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 5\r\n\r\nmoved")
                } else {
                    keep_alive(KA_OK)
                }
            })
            .with_pool();
            assert_eq!(get_text(&c, "http://a.com/start").await, "ok");
            assert_eq!(conns(&c), [0, 0]);
        });
    }

    #[test]
    fn redirect_to_another_origin_uses_its_own_connection() {
        run(async {
            let c = MockConnector::new(|r| {
                if r.request_line().contains("/start") {
                    keep_alive("HTTP/1.1 302 Found\r\nLocation: http://b.com/final\r\nContent-Length: 0\r\n\r\n")
                } else {
                    keep_alive(KA_OK)
                }
            })
            .with_pool();
            assert_eq!(get_text(&c, "http://a.com/start").await, "ok");
            settle().await;
            assert_eq!(get_text(&c, "http://a.com/start").await, "ok");
            assert_eq!(c.connects(), 2, "one connection per origin, both reused");
            assert_eq!(conns(&c), [0, 1, 0, 1]);
        });
    }

    #[test]
    fn origins_do_not_share_connections() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            get_text(&c, "http://a.com/").await;
            settle().await;
            get_text(&c, "http://b.com/").await;
            settle().await;
            get_text(&c, "https://a.com:80/").await;
            assert_eq!(c.connects(), 3);
        });
    }

    #[test]
    fn connections_of_another_request_context_are_not_used() {
        run(async {
            let c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            get_text(&c, "http://a.com/").await;
            settle().await;
            let other = c.in_new_scope();
            get_text(&other, "http://a.com/").await;
            assert_eq!(c.connects(), 2);
        });
    }

    /// The server closes each connection after its first response, without
    /// saying so (the race a keep-alive client has to handle).
    fn closes_after_first_response() -> MockConnector {
        let seen = Rc::new(RefCell::new(std::collections::HashSet::new()));
        MockConnector::new(move |r| {
            if seen.borrow_mut().insert(r.conn) {
                keep_alive(KA_OK)
            } else {
                MockReply::Close
            }
        })
        .with_pool()
    }

    #[test]
    fn idempotent_request_is_retried_when_a_reused_connection_was_closed() {
        run(async {
            let c = closes_after_first_response();
            get_text(&c, "http://a.com/").await;
            settle().await;
            for method in ["GET", "PUT", "DELETE"] {
                let res = fetch(&c, request(method, "http://a.com/", &[], Some(b"x"), "follow"), None).await;
                assert_eq!(res.unwrap().status, 200, "{method}");
                settle().await;
            }
            assert_eq!(c.connects(), 4);
        });
    }

    #[test]
    fn post_is_not_retried_after_it_was_written() {
        run(async {
            let c = closes_after_first_response();
            get_text(&c, "http://a.com/").await;
            settle().await;
            let res = fetch(&c, request("POST", "http://a.com/", &[], Some(b"x"), "follow"), None).await;
            assert!(matches!(res, Err(FetchError::Http(_))), "{:?}", res.err());
            assert_eq!(c.connects(), 1);
        });
    }

    #[test]
    fn stream_body_is_not_retried_after_it_was_written() {
        run(async {
            let c = closes_after_first_response();
            get_text(&c, "http://a.com/").await;
            settle().await;
            let body = RequestBody::stream(chunks(vec![Ok(b"payload")]), None);
            let res = fetch(&c, stream_request("PUT", "http://a.com/", body), None).await;
            assert!(res.is_err());
            assert_eq!(c.connects(), 1);
        });
    }

    #[test]
    fn closed_idle_connection_is_skipped_without_sending() {
        run(async {
            // The server closes idle connections right after responding.
            let c = MockConnector::new(|_| reply(KA_OK)).with_pool();
            get_text(&c, "http://a.com/").await;
            c.wait_closed(1).await;
            settle().await;
            let body = RequestBody::stream(chunks(vec![Ok(b"payload")]), None);
            let res = fetch(&c, stream_request("POST", "http://a.com/", body), None).await.unwrap();
            assert_eq!(res.status, 200);
            assert_eq!(c.connects(), 2);
            assert_eq!(c.requests()[1].body, b"payload");
        });
    }

    #[test]
    fn upload_that_got_an_early_response_is_not_reused() {
        run(async {
            // The server answers before reading the (never ending) body.
            let mut c = MockConnector::new(|_| keep_alive(KA_OK)).with_pool();
            c.read_bodies = false;
            let source = chunks(vec![Ok(b"first")]).chain(futures_util::stream::pending());
            let res = fetch(&c, stream_request("POST", "http://a.com/up", RequestBody::stream(source, None)), None)
                .await
                .unwrap();
            assert_eq!(text(res).await.unwrap(), "ok");
            c.wait_closed(1).await;
        });
    }
}
