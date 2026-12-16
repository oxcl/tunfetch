//! The fetch core: performs a request (following redirects) over connections
//! provided by a [`Connector`], and returns a streaming response.
//!
//! wasm-independent: the binding layer supplies a socket-backed connector and
//! converts [`FetchResponse`] into a JS `Response`; unit tests use in-memory
//! connections.

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;

use super::body::{abortable, connection_guard, Abort, ResponseBody};
use super::connection::{Connector, Target};
use super::decode::ContentDecoder;
use super::redirect::{next_action, RedirectAction, RedirectError};
use super::request::{build_http_request, latin1_string, FetchRequest, RequestError};
use super::rt::spawn_local;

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
    guard: super::body::ConnectionGuard,
}

/// Perform `req`, following redirects according to its redirect mode.
///
/// Every hop gets a fresh connection from `connector` (so proxy/TLS settings
/// apply to each hop). If `abort` fires before the response head arrives the
/// in-flight connection is dropped and `FetchError::Aborted` returned; if it
/// fires later, the response body fails with `BodyError::Aborted`.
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
                drop(hop); // discard the redirect body and close its connection
                redirects += 1;
                req = next;
            }
        }
    }
}

/// Open a connection, send one request and wait for the response head.
async fn send_once<C: Connector>(
    connector: &C,
    req: &FetchRequest,
    abort: Option<&Abort>,
) -> Result<Hop, FetchError> {
    let target = Target::from_url(&req.url);
    let connection = connector.connect(&target).await.map_err(FetchError::Connect)?;

    let http_request = build_http_request(req, connection.request_form, connection.proxy_authorization.as_deref())
        .map_err(|e| FetchError::Http(e.to_string()))?;

    let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
        .title_case_headers(true)
        .handshake::<_, Full<Bytes>>(TokioIo::new(connection.io))
        .await
        .map_err(|e| FetchError::Http(e.to_string()))?;

    // Drive the connection in the background until it finishes, the guard is
    // dropped (response/body discarded) or the request is aborted. Dropping
    // `conn` drops the io, which closes the socket.
    let (guard, guard_dropped) = connection_guard();
    let aborted = abort.map(|a| a.fired());
    spawn_local(async move {
        let conn = std::pin::pin!(conn);
        let stop = std::pin::pin!(async move {
            match aborted {
                Some(aborted) => {
                    futures_util::future::select(std::pin::pin!(guard_dropped), std::pin::pin!(aborted)).await;
                }
                None => guard_dropped.await,
            }
        });
        let _ = futures_util::future::select(conn, stop).await;
    });

    let response = sender
        .send_request(http_request)
        .await
        .map_err(|e| FetchError::Http(describe_hyper_error(&e)))?;

    Ok(Hop { response, guard })
}

fn describe_hyper_error(e: &hyper::Error) -> String {
    use std::error::Error;
    match e.source() {
        Some(source) => format!("{e}: {source}"),
        None => e.to_string(),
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
        None // dropping body + guard closes the connection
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
}
