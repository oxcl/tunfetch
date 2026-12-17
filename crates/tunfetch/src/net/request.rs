//! The request as seen by the fetch core, and its HTTP/1.1 serialisation.

use http::header::{HeaderName, HeaderValue};

use super::connection::RequestForm;
use super::http_url::{HttpUrl, UrlError};
use super::request_body::{OutgoingBody, RequestBody};

/// `redirect` mode of a fetch request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectMode {
    Follow,
    Manual,
    Error,
}

impl RedirectMode {
    pub fn parse(value: &str) -> Result<Self, RequestError> {
        match value {
            "follow" => Ok(RedirectMode::Follow),
            "manual" => Ok(RedirectMode::Manual),
            "error" => Ok(RedirectMode::Error),
            other => Err(RequestError::InvalidRedirect(other.to_string())),
        }
    }
}

/// Errors produced while validating a request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("{0}")]
    Url(#[from] UrlError),

    #[error("Invalid HTTP method: {0}")]
    InvalidMethod(String),

    #[error("Invalid header name: {0}")]
    InvalidHeaderName(String),

    #[error("Invalid header value for {0}")]
    InvalidHeaderValue(String),

    #[error("Invalid redirect value: {0}")]
    InvalidRedirect(String),
}

/// Headers the core always computes itself; user supplied values are ignored
/// (Workers `fetch()` ignores them too).
const CONTROLLED_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
];

/// A validated fetch request (one hop; redirects derive new ones).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchRequest {
    pub method: http::Method,
    pub url: HttpUrl,
    /// Header list in order. Names are lowercase.
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: RequestBody,
    pub redirect: RedirectMode,
}

impl FetchRequest {
    /// Validate the raw parts coming from the JS layer.
    ///
    /// Header values are JS ByteStrings: every char is in 0..=255 and maps to
    /// one byte (latin-1).
    pub fn from_parts(
        url: &str,
        method: &str,
        headers: Vec<(String, String)>,
        body: impl Into<RequestBody>,
        redirect: &str,
    ) -> Result<Self, RequestError> {
        let url = HttpUrl::parse(url)?;
        let method = http::Method::from_bytes(method.as_bytes())
            .map_err(|_| RequestError::InvalidMethod(method.to_string()))?;
        let headers = headers
            .into_iter()
            .map(|(name, value)| parse_header(&name, &value))
            .collect::<Result<Vec<_>, _>>()?;
        let redirect = RedirectMode::parse(redirect)?;
        Ok(FetchRequest { method, url, headers, body: body.into(), redirect })
    }

    /// Simple GET request (mainly for tests).
    pub fn get(url: &str) -> Result<Self, RequestError> {
        Self::from_parts(url, "GET", Vec::new(), RequestBody::None, "follow")
    }

    pub fn header(&self, name: &str) -> Option<&HeaderValue> {
        self.headers.iter().find(|(n, _)| n.as_str() == name).map(|(_, v)| v)
    }

    pub fn remove_header(&mut self, name: &str) {
        self.headers.retain(|(n, _)| n.as_str() != name);
    }
}

fn parse_header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue), RequestError> {
    let header_name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| RequestError::InvalidHeaderName(name.to_string()))?;
    let bytes = latin1_bytes(value).ok_or_else(|| RequestError::InvalidHeaderValue(name.to_string()))?;
    let header_value = HeaderValue::from_bytes(&bytes)
        .map_err(|_| RequestError::InvalidHeaderValue(name.to_string()))?;
    Ok((header_name, header_value))
}

fn latin1_bytes(s: &str) -> Option<Vec<u8>> {
    s.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
}

/// Decode header bytes as latin-1 (how fetch exposes non-ASCII header bytes).
pub fn latin1_string(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Serialise a request hop for hyper, with `body` (taken from `req.body`).
///
/// `form` selects origin-form vs absolute-form request target;
/// `proxy_authorization` adds a `Proxy-Authorization` header (absolute-form
/// requests through an authenticating HTTP proxy).
///
/// A user supplied `Proxy-Authorization` header is only forwarded on
/// absolute-form requests (i.e. to a plain HTTP proxy) and only when the proxy
/// URL carries no credentials of its own. Origin-form requests reach the
/// origin server itself (directly or through a tunnel), so proxy credentials
/// are never sent there.
///
/// Framing follows workerd: buffered bodies get a `Content-Length` (also `0`
/// for body-less requests, except GET/HEAD); streams get one only when their
/// length is known, otherwise hyper sends them with `Transfer-Encoding: chunked`.
pub fn build_http_request(
    req: &FetchRequest,
    form: RequestForm,
    proxy_authorization: Option<&str>,
    body: OutgoingBody,
) -> Result<http::Request<OutgoingBody>, http::Error> {
    let target = match form {
        RequestForm::Origin => req.url.origin_form(),
        RequestForm::Absolute => req.url.absolute_form(),
    };

    // Proxy credentials only ever go to an HTTP proxy (absolute-form).
    let proxy_authorization = proxy_authorization.filter(|_| form == RequestForm::Absolute);

    let mut builder = http::Request::builder()
        .method(req.method.clone())
        .uri(target)
        .header(http::header::HOST, req.url.host_header());

    for (name, value) in &req.headers {
        if CONTROLLED_HEADERS.contains(&name.as_str()) {
            continue;
        }
        if name == http::header::PROXY_AUTHORIZATION && (proxy_authorization.is_some() || form == RequestForm::Origin) {
            continue;
        }
        builder = builder.header(name, value);
    }

    if let Some(credentials) = proxy_authorization {
        builder = builder.header(http::header::PROXY_AUTHORIZATION, credentials);
    }

    // hyper alone would omit `Content-Length: 0`.
    let bodiless_get = req.body.is_none() && (req.method == http::Method::GET || req.method == http::Method::HEAD);
    if let Some(length) = req.body.content_length().filter(|_| !bodiless_get) {
        builder = builder.header(http::header::CONTENT_LENGTH, length);
    }

    builder.body(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    use bytes::Bytes;
    use crate::net::request_body::tests::chunks;

    fn req(url: &str, method: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> FetchRequest {
        FetchRequest::from_parts(
            url,
            method,
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body.map(|b| b.to_vec()),
            "follow",
        )
        .unwrap()
    }

    fn header<'a>(r: &'a http::Request<OutgoingBody>, name: &str) -> Vec<&'a str> {
        r.headers().get_all(name).iter().map(|v| v.to_str().unwrap()).collect()
    }

    fn body_of(r: http::Request<OutgoingBody>) -> Bytes {
        futures::executor::block_on(r.into_body().collect()).unwrap().to_bytes()
    }

    /// `build_http_request` with the request's own body.
    fn build_http(req: &FetchRequest, form: RequestForm, auth: Option<&str>) -> Result<http::Request<OutgoingBody>, http::Error> {
        build_http_request(req, form, auth, req.body.outgoing().unwrap())
    }

    fn stream_req(method: &str, headers: &[(&str, &str)], length: Option<u64>) -> FetchRequest {
        FetchRequest::from_parts(
            "http://a.com/up",
            method,
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            RequestBody::stream(chunks(vec![Ok(b"ab"), Ok(b"c")]), length),
            "follow",
        )
        .unwrap()
    }

    // --- from_parts validation -------------------------------------------

    #[test]
    fn from_parts_accepts_valid_request() {
        let r = req("http://a.com/x", "DELETE", &[("authorization", "Basic abc")], None);
        assert_eq!(r.method, http::Method::DELETE);
        assert_eq!(r.header("authorization").unwrap(), "Basic abc");
        assert!(r.body.is_none());
        assert_eq!(r.redirect, RedirectMode::Follow);
    }

    #[test]
    fn from_parts_without_body_and_with_headers_is_fine() {
        // Regression: a request with headers but no body used to make the
        // binding read `.length` of `undefined` and hang forever.
        let r = req("http://a.com/", "GET", &[("x-a", "1"), ("cookie", "c=1")], None);
        assert_eq!(r.headers.len(), 2);
        assert!(r.body.is_none());
    }

    #[test]
    fn from_parts_rejects_invalid_method() {
        let err = FetchRequest::from_parts("http://a.com/", "GE T", vec![], RequestBody::None, "follow").unwrap_err();
        assert!(matches!(err, RequestError::InvalidMethod(_)));
    }

    #[test]
    fn from_parts_rejects_non_http_url() {
        let err = FetchRequest::from_parts("ftp://a.com/", "GET", vec![], RequestBody::None, "follow").unwrap_err();
        assert_eq!(err.to_string(), "Fetch API cannot load: ftp://a.com/");
    }

    #[test]
    fn from_parts_rejects_invalid_header_name() {
        let err = FetchRequest::from_parts("http://a.com/", "GET", vec![("bad name".into(), "v".into())], RequestBody::None, "follow")
            .unwrap_err();
        assert!(matches!(err, RequestError::InvalidHeaderName(_)));
    }

    #[test]
    fn from_parts_rejects_header_value_with_newline() {
        let err = FetchRequest::from_parts("http://a.com/", "GET", vec![("x".into(), "a\r\nb".into())], RequestBody::None, "follow")
            .unwrap_err();
        assert!(matches!(err, RequestError::InvalidHeaderValue(_)));
    }

    #[test]
    fn from_parts_maps_latin1_header_values_to_bytes() {
        let r = req("http://a.com/", "GET", &[("x", "caf\u{e9}")], None);
        assert_eq!(r.header("x").unwrap().as_bytes(), b"caf\xe9");
    }

    #[test]
    fn redirect_modes() {
        assert_eq!(RedirectMode::parse("follow").unwrap(), RedirectMode::Follow);
        assert_eq!(RedirectMode::parse("manual").unwrap(), RedirectMode::Manual);
        assert_eq!(RedirectMode::parse("error").unwrap(), RedirectMode::Error);
        assert!(RedirectMode::parse("bogus").is_err());
    }

    #[test]
    fn latin1_round_trip() {
        assert_eq!(latin1_string(b"caf\xe9"), "caf\u{e9}");
    }

    // --- build_http_request ----------------------------------------------

    #[test]
    fn origin_form_target_and_host() {
        let r = build_http(&req("http://a.com:8080/p?q=1#f", "GET", &[], None), RequestForm::Origin, None).unwrap();
        assert_eq!(r.uri().to_string(), "/p?q=1");
        assert_eq!(header(&r, "host"), ["a.com:8080"]);
        assert!(body_of(r).is_empty());
    }

    #[test]
    fn absolute_form_target() {
        let r = build_http(&req("http://a.com/p?q=1", "GET", &[], None), RequestForm::Absolute, None).unwrap();
        assert_eq!(r.uri().to_string(), "http://a.com/p?q=1");
        assert_eq!(header(&r, "host"), ["a.com"]);
    }

    #[test]
    fn ipv6_host_header() {
        let r = build_http(&req("http://[::1]:9/", "GET", &[], None), RequestForm::Origin, None).unwrap();
        assert_eq!(header(&r, "host"), ["[::1]:9"]);
    }

    #[test]
    fn proxy_authorization_added_and_overrides_user_value() {
        let r = build_http(
            &req("http://a.com/", "GET", &[("proxy-authorization", "user")], None),
            RequestForm::Absolute,
            Some("Basic dXNlcjpwYXNz"),
        )
        .unwrap();
        assert_eq!(header(&r, "proxy-authorization"), ["Basic dXNlcjpwYXNz"]);
    }

    #[test]
    fn user_proxy_authorization_is_never_sent_in_origin_form() {
        // Origin-form requests go to the origin (direct, or through a CONNECT /
        // SOCKS tunnel): proxy credentials must never leak there.
        for creds in [None, Some("Basic dXNlcjpwYXNz")] {
            let r = build_http(
                &req("http://a.com/", "GET", &[("Proxy-Authorization", "Basic c2VjcmV0"), ("x-a", "1")], None),
                RequestForm::Origin,
                creds,
            )
            .unwrap();
            assert!(header(&r, "proxy-authorization").is_empty(), "{creds:?}");
            assert_eq!(header(&r, "x-a"), ["1"]);
        }
    }

    #[test]
    fn user_proxy_authorization_kept_in_absolute_form_without_proxy_credentials() {
        let r = build_http(
            &req("http://a.com/", "GET", &[("proxy-authorization", "Bearer mine")], None),
            RequestForm::Absolute,
            None,
        )
        .unwrap();
        assert_eq!(header(&r, "proxy-authorization"), ["Bearer mine"]);
    }

    #[test]
    fn user_headers_preserved_including_repeats() {
        let r = build_http(
            &req("http://a.com/", "GET", &[("authorization", "Bearer t"), ("x-a", "1"), ("x-a", "2")], None),
            RequestForm::Origin,
            None,
        )
        .unwrap();
        assert_eq!(header(&r, "authorization"), ["Bearer t"]);
        assert_eq!(header(&r, "x-a"), ["1", "2"]);
    }

    #[test]
    fn controlled_headers_are_ignored() {
        let r = build_http(
            &req(
                "http://a.com/",
                "PUT",
                &[("host", "evil.com"), ("content-length", "99"), ("connection", "keep-alive"), ("transfer-encoding", "chunked")],
                Some(b"abc"),
            ),
            RequestForm::Origin,
            None,
        )
        .unwrap();
        assert_eq!(header(&r, "host"), ["a.com"]);
        assert_eq!(header(&r, "content-length"), ["3"]);
        assert!(header(&r, "connection").is_empty());
        assert!(header(&r, "transfer-encoding").is_empty());
        assert_eq!(&body_of(r)[..], b"abc");
    }

    #[test]
    fn content_length_rules() {
        let cl = |method: &str, body: Option<&[u8]>| {
            let r = build_http(&req("http://a.com/", method, &[], body), RequestForm::Origin, None).unwrap();
            header(&r, "content-length").into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert!(cl("GET", None).is_empty());
        assert!(cl("HEAD", None).is_empty());
        assert_eq!(cl("DELETE", None), ["0"]);
        assert_eq!(cl("POST", None), ["0"]);
        assert_eq!(cl("OPTIONS", None), ["0"]);
        assert_eq!(cl("PATCH", Some(b"")), ["0"]);
        assert_eq!(cl("PUT", Some(b"abc")), ["3"]);
    }

    #[test]
    fn body_and_method_carried() {
        let r = build_http(
            &req("http://a.com/api", "POST", &[("content-type", "application/json")], Some(b"{\"k\":1}")),
            RequestForm::Origin,
            None,
        )
        .unwrap();
        assert_eq!(r.method(), http::Method::POST);
        assert_eq!(header(&r, "content-type"), ["application/json"]);
        assert_eq!(&body_of(r)[..], b"{\"k\":1}");
    }

    #[test]
    fn stream_body_without_length_has_no_content_length() {
        // hyper then frames it with Transfer-Encoding: chunked (like workerd),
        // and a user supplied Content-Length is ignored (like workerd).
        let r = build_http(&stream_req("POST", &[("content-length", "3")], None), RequestForm::Origin, None).unwrap();
        assert!(header(&r, "content-length").is_empty());
        assert!(header(&r, "transfer-encoding").is_empty());
        assert_eq!(http_body::Body::size_hint(r.body()).exact(), None);
        assert_eq!(&body_of(r)[..], b"abc");
    }

    #[test]
    fn stream_body_with_known_length_has_content_length() {
        let r = build_http(&stream_req("PUT", &[], Some(3)), RequestForm::Origin, None).unwrap();
        assert_eq!(header(&r, "content-length"), ["3"]);
        assert_eq!(&body_of(r)[..], b"abc");
    }

    #[test]
    fn stream_body_can_only_be_taken_once() {
        let r = stream_req("POST", &[], None);
        assert!(r.body.outgoing().is_some());
        assert!(r.clone().body.outgoing().is_none());
    }
}
