//! Fetch-spec redirect handling ("HTTP-redirect fetch"), checked against the
//! behaviour of Workers `fetch()` in workerd.

use http::StatusCode;

use super::http_url::UrlError;
use super::request::{FetchRequest, RedirectMode};
use super::request_body::RequestBody;

/// Maximum number of redirects that are followed; the next one is an error.
pub const MAX_REDIRECTS: u32 = 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RedirectError {
    #[error("Too many redirects.")]
    TooManyRedirects,

    #[error("Invalid Location header; unable to follow redirect.")]
    InvalidLocation,

    #[error("Fetch API cannot load: {0}")]
    UnsupportedScheme(String),

    #[error("Unexpected redirect (redirect mode is \"error\").")]
    RedirectNotAllowed,

    /// A stream body cannot be sent again (same message as workerd).
    #[error("A request with a one-time-use body (it was initialized from a stream, not a buffer) encountered a redirect requiring the body to be retransmitted. To avoid this error in the future, construct this request from a buffer-like body initializer.")]
    OneTimeBody,
}

/// What to do with a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectAction {
    /// Hand this response to the caller.
    Return,
    /// Discard this response and perform the given request.
    Follow(FetchRequest),
}

pub fn is_redirect_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Decide how to proceed after receiving `status` (with `location`, the raw
/// Location header if any) for `req`. `redirects_followed` counts redirects
/// already followed for this fetch.
pub fn next_action(
    req: &FetchRequest,
    status: StatusCode,
    location: Option<&str>,
    redirects_followed: u32,
) -> Result<RedirectAction, RedirectError> {
    if !is_redirect_status(status) {
        return Ok(RedirectAction::Return);
    }
    match req.redirect {
        RedirectMode::Manual => return Ok(RedirectAction::Return),
        RedirectMode::Error => return Err(RedirectError::RedirectNotAllowed),
        RedirectMode::Follow => {}
    }

    // Like workerd: a redirect without (or with an empty) Location is
    // returned to the caller as-is.
    let location = match location.map(str::trim) {
        Some(loc) if !loc.is_empty() => loc,
        _ => return Ok(RedirectAction::Return),
    };

    let next_url = req.url.resolve(location).map_err(|e| match e {
        UrlError::Invalid(_) => RedirectError::InvalidLocation,
        UrlError::UnsupportedScheme(url) => RedirectError::UnsupportedScheme(url),
    })?;

    if redirects_followed >= MAX_REDIRECTS {
        return Err(RedirectError::TooManyRedirects);
    }

    let code = status.as_u16();
    // Fetch spec (HTTP-redirect fetch): a stream body cannot be replayed, so
    // any redirect but 303 is a network error. workerd applies this to
    // 301/302 too, even when they would turn a POST into a GET.
    if code != 303 && req.body.is_stream() {
        return Err(RedirectError::OneTimeBody);
    }

    let mut next = req.clone();

    let to_get = ((code == 301 || code == 302) && req.method == http::Method::POST)
        || (code == 303 && req.method != http::Method::GET && req.method != http::Method::HEAD);
    if to_get {
        // Like workerd: drop the body, keep the request headers (the spec
        // would also remove Content-Type & co.; Workers fetch() does not).
        next.method = http::Method::GET;
        next.body = RequestBody::None;
    }

    if !req.url.same_origin(&next_url) {
        // The spec (and workerd) strip only Authorization; Proxy-Authorization
        // is stripped too so credentials never follow a cross-origin hop.
        next.remove_header("authorization");
        next.remove_header("proxy-authorization");
    }

    next.url = next_url;
    Ok(RedirectAction::Follow(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, url: &str, body: Option<&[u8]>, redirect: &str) -> FetchRequest {
        FetchRequest::from_parts(
            url,
            method,
            vec![
                ("authorization".into(), "secret".into()),
                ("cookie".into(), "c=1".into()),
                ("content-type".into(), "text/plain".into()),
                ("content-language".into(), "en".into()),
                ("x-keep".into(), "1".into()),
            ],
            body.map(|b| b.to_vec()),
            redirect,
        )
        .unwrap()
    }

    fn follow(r: &FetchRequest, code: u16, loc: &str) -> FetchRequest {
        match next_action(r, StatusCode::from_u16(code).unwrap(), Some(loc), 0).unwrap() {
            RedirectAction::Follow(next) => next,
            other => panic!("expected follow, got {other:?}"),
        }
    }

    fn names(r: &FetchRequest) -> Vec<&str> {
        r.headers.iter().map(|(n, _)| n.as_str()).collect()
    }

    #[test]
    fn redirect_statuses() {
        for code in [301, 302, 303, 307, 308] {
            assert!(is_redirect_status(StatusCode::from_u16(code).unwrap()));
        }
        for code in [200, 300, 304, 305, 306, 404] {
            assert!(!is_redirect_status(StatusCode::from_u16(code).unwrap()));
        }
    }

    #[test]
    fn non_redirect_is_returned() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert_eq!(next_action(&r, StatusCode::OK, None, 0).unwrap(), RedirectAction::Return);
        assert_eq!(
            next_action(&r, StatusCode::MULTIPLE_CHOICES, Some("/x"), 0).unwrap(),
            RedirectAction::Return
        );
    }

    #[test]
    fn manual_returns_redirect_response() {
        let r = req("GET", "http://a.com/", None, "manual");
        assert_eq!(next_action(&r, StatusCode::FOUND, Some("/x"), 0).unwrap(), RedirectAction::Return);
    }

    #[test]
    fn error_mode_rejects_any_redirect() {
        let r = req("GET", "http://a.com/", None, "error");
        assert_eq!(
            next_action(&r, StatusCode::FOUND, Some("/x"), 0).unwrap_err(),
            RedirectError::RedirectNotAllowed
        );
        assert_eq!(
            next_action(&r, StatusCode::FOUND, None, 0).unwrap_err(),
            RedirectError::RedirectNotAllowed
        );
        assert_eq!(next_action(&r, StatusCode::OK, None, 0).unwrap(), RedirectAction::Return);
    }

    #[test]
    fn missing_or_empty_location_returns_response() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert_eq!(next_action(&r, StatusCode::FOUND, None, 0).unwrap(), RedirectAction::Return);
        assert_eq!(next_action(&r, StatusCode::FOUND, Some(""), 0).unwrap(), RedirectAction::Return);
        assert_eq!(next_action(&r, StatusCode::FOUND, Some("  "), 0).unwrap(), RedirectAction::Return);
    }

    #[test]
    fn relative_location_resolved_against_current_url() {
        let r = req("GET", "http://a.com/a/b?q", None, "follow");
        assert_eq!(follow(&r, 302, "c").url.as_str(), "http://a.com/a/c");
        assert_eq!(follow(&r, 302, "/x?y=1").url.as_str(), "http://a.com/x?y=1");
    }

    #[test]
    fn scheme_switch_allowed() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert_eq!(follow(&r, 301, "https://a.com/s").url.as_str(), "https://a.com/s");
        let r = req("GET", "https://a.com/", None, "follow");
        assert_eq!(follow(&r, 301, "http://a.com/s").url.as_str(), "http://a.com/s");
    }

    #[test]
    fn non_http_location_is_error() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert_eq!(
            next_action(&r, StatusCode::FOUND, Some("ftp://x/"), 0).unwrap_err(),
            RedirectError::UnsupportedScheme("ftp://x/".into())
        );
        assert_eq!(
            RedirectError::UnsupportedScheme("ftp://x/".into()).to_string(),
            "Fetch API cannot load: ftp://x/"
        );
    }

    #[test]
    fn invalid_location_is_error() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert_eq!(
            next_action(&r, StatusCode::FOUND, Some("http://[bad/"), 0).unwrap_err(),
            RedirectError::InvalidLocation
        );
    }

    #[test]
    fn twenty_redirects_allowed_twenty_first_is_error() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert!(matches!(
            next_action(&r, StatusCode::FOUND, Some("/x"), MAX_REDIRECTS - 1).unwrap(),
            RedirectAction::Follow(_)
        ));
        assert_eq!(
            next_action(&r, StatusCode::FOUND, Some("/x"), MAX_REDIRECTS).unwrap_err(),
            RedirectError::TooManyRedirects
        );
        assert_eq!(RedirectError::TooManyRedirects.to_string(), "Too many redirects.");
    }

    #[test]
    fn same_url_redirect_is_not_a_loop_error_until_limit() {
        let r = req("GET", "http://a.com/same", None, "follow");
        assert_eq!(follow(&r, 302, "/same").url, r.url);
    }

    #[test]
    fn post_301_302_becomes_get_without_body_but_keeps_headers() {
        // workerd drops the body but keeps request headers such as
        // Content-Type (the spec's header removal step is not applied).
        for code in [301, 302] {
            let r = req("POST", "http://a.com/", Some(b"hello"), "follow");
            let next = follow(&r, code, "/ok");
            assert_eq!(next.method, http::Method::GET);
            assert!(next.body.is_none());
            assert_eq!(next.headers, r.headers);
        }
    }

    #[test]
    fn non_post_301_302_keeps_method_and_body() {
        for method in ["PUT", "DELETE", "PATCH"] {
            let r = req(method, "http://a.com/", Some(b"x"), "follow");
            let next = follow(&r, 301, "/ok");
            assert_eq!(next.method.as_str(), method);
            assert_eq!(next.body, RequestBody::from(Some(b"x".to_vec())));
            assert!(next.header("content-type").is_some());
        }
    }

    #[test]
    fn see_other_becomes_get_except_for_get_and_head() {
        let next = follow(&req("PUT", "http://a.com/", Some(b"x"), "follow"), 303, "/ok");
        assert_eq!(next.method, http::Method::GET);
        assert!(next.body.is_none());
        assert!(next.header("content-type").is_some());

        let next = follow(&req("HEAD", "http://a.com/", None, "follow"), 303, "/ok");
        assert_eq!(next.method, http::Method::HEAD);
        let next = follow(&req("GET", "http://a.com/", None, "follow"), 303, "/ok");
        assert_eq!(next.method, http::Method::GET);
        assert!(next.header("content-type").is_some());
    }

    #[test]
    fn temporary_and_permanent_redirect_preserve_method_and_body() {
        for code in [307, 308] {
            let r = req("POST", "http://a.com/", Some(b"hello"), "follow");
            let next = follow(&r, code, "/ok");
            assert_eq!(next.method, http::Method::POST);
            assert_eq!(next.body, RequestBody::from(Some(b"hello".to_vec())));
            assert_eq!(next.headers, r.headers);
        }
    }

    #[test]
    fn cross_origin_strips_authorization_only() {
        let r = req("POST", "http://localhost:1/", Some(b"x"), "follow");
        let next = follow(&r, 307, "http://127.0.0.1:1/ok");
        assert_eq!(names(&next), ["cookie", "content-type", "content-language", "x-keep"]);
        // scheme change is cross-origin too
        let next = follow(&r, 307, "https://localhost:1/ok");
        assert!(next.header("authorization").is_none());
    }

    #[test]
    fn cross_origin_strips_proxy_authorization_too() {
        let mut r = req("GET", "http://a.com/", None, "follow");
        r.headers.push(("proxy-authorization".parse().unwrap(), "Basic c2VjcmV0".parse().unwrap()));
        let next = follow(&r, 302, "http://b.com/");
        assert!(next.header("proxy-authorization").is_none());
        assert!(next.header("authorization").is_none());
        assert!(next.header("cookie").is_some());
        // same origin keeps it
        assert!(follow(&r, 302, "/x").header("proxy-authorization").is_some());
    }

    #[test]
    fn same_origin_keeps_authorization() {
        let r = req("GET", "http://a.com/", None, "follow");
        assert!(follow(&r, 302, "http://a.com:80/x").header("authorization").is_some());
    }

    fn stream_req(method: &str, redirect: &str) -> FetchRequest {
        let body = RequestBody::stream(futures_util::stream::empty(), None);
        FetchRequest::from_parts("http://a.com/", method, vec![], body, redirect).unwrap()
    }

    #[test]
    fn stream_body_cannot_follow_redirects_other_than_303() {
        // Matches workerd, which rejects 301/302 (even POST -> GET) as well.
        for (method, code) in [("POST", 301), ("POST", 302), ("POST", 307), ("PUT", 308), ("PUT", 302)] {
            let r = stream_req(method, "follow");
            assert_eq!(
                next_action(&r, StatusCode::from_u16(code).unwrap(), Some("/x"), 0).unwrap_err(),
                RedirectError::OneTimeBody,
                "{method} {code}"
            );
        }
    }

    #[test]
    fn stream_body_follows_303_as_get_without_body() {
        let next = follow(&stream_req("PUT", "follow"), 303, "/x");
        assert_eq!(next.method, http::Method::GET);
        assert!(next.body.is_none());
    }

    #[test]
    fn stream_body_with_manual_redirect_returns_the_response() {
        let r = stream_req("POST", "manual");
        assert_eq!(next_action(&r, StatusCode::TEMPORARY_REDIRECT, Some("/x"), 0).unwrap(), RedirectAction::Return);
        // without a Location nothing is followed either
        let r = stream_req("POST", "follow");
        assert_eq!(next_action(&r, StatusCode::TEMPORARY_REDIRECT, None, 0).unwrap(), RedirectAction::Return);
    }
}
