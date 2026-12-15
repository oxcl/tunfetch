//! Helpers for handling hosts that may be IPv6 literals.
//!
//! URLs carry IPv6 literals in brackets (`[::1]`). Sockets, TLS server names and
//! SOCKS5 address encoding need the bare address (`::1`), while authorities
//! (`Host` header, CONNECT request line) need the bracketed form again.

use std::net::IpAddr;

/// Remove surrounding brackets from an IPv6 literal (`[::1]` -> `::1`).
/// Any other host is returned unchanged.
pub fn strip_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// Parse the host as an IP literal (bracketed or bare IPv6, or IPv4).
pub fn parse_ip(host: &str) -> Option<IpAddr> {
    strip_brackets(host).parse().ok()
}

/// Format `host:port`, bracketing IPv6 literals (`[::1]:443`).
pub fn authority(host: &str, port: u16) -> String {
    let bare = strip_brackets(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_brackets_from_ipv6() {
        assert_eq!(strip_brackets("[::1]"), "::1");
        assert_eq!(strip_brackets("[2001:db8::1]"), "2001:db8::1");
    }

    #[test]
    fn strip_brackets_leaves_other_hosts() {
        assert_eq!(strip_brackets("example.com"), "example.com");
        assert_eq!(strip_brackets("127.0.0.1"), "127.0.0.1");
        assert_eq!(strip_brackets("::1"), "::1");
        assert_eq!(strip_brackets("[unterminated"), "[unterminated");
    }

    #[test]
    fn parse_ip_literals() {
        assert_eq!(parse_ip("127.0.0.1"), Some("127.0.0.1".parse().unwrap()));
        assert_eq!(parse_ip("[::1]"), Some("::1".parse().unwrap()));
        assert_eq!(parse_ip("::1"), Some("::1".parse().unwrap()));
        assert_eq!(parse_ip("example.com"), None);
        assert_eq!(parse_ip("localhost"), None);
    }

    #[test]
    fn authority_brackets_ipv6() {
        assert_eq!(authority("::1", 443), "[::1]:443");
        assert_eq!(authority("[::1]", 443), "[::1]:443");
        assert_eq!(authority("example.com", 80), "example.com:80");
        assert_eq!(authority("10.0.0.1", 8080), "10.0.0.1:8080");
    }
}
