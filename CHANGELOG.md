# Changelog

All notable changes to `tunfetch-wasm` are documented here. The project follows
[Semantic Versioning](https://semver.org/).

## 0.4.2 - 2026-12-27

Documentation only. The README links to translations in nine languages.

## 0.4.1 - 2026-12-25

### Changed

- Documentation only: shorter README (behaviour differences as lists and tables, no requirements
  or development sections) and links to the new examples. No code changes.

## 0.4.0 - 2026-12-17

### Added

- Streaming uploads: `ReadableStream` request bodies are sent as they are read, with
  `Transfer-Encoding: chunked` and backpressure, instead of being read into memory first.
  Forwarded requests with a known length keep their `Content-Length`.
- Keep-alive: `tunfetch()` calls made while handling the same incoming request, and redirect hops
  to the same origin, reuse idle HTTP/1.1 connections to the same origin through the same proxy
  (at most 6 idle per origin, 30 s idle timeout). Connections are never shared between incoming
  requests. A request that fails because the server closed an idle connection is retried on a new
  one when that is safe.

### Changed

- Licensed under MIT (previously LGPL-3.0).
- Redirects with a `ReadableStream` body follow workerd: 301/302/307/308 reject with a `TypeError`
  (the body cannot be resent), 303 continues as a `GET` without body.
- Aborting during an upload cancels the body stream with the abort reason; a body stream that
  errors makes the request reject with a `TypeError`.

### Fixed

- Large uploads through an `https://` proxy to an `https://` target no longer stall (writes to the
  socket are now buffered, so TLS inside TLS doesn't degrade into tiny records).

## 0.3.0 - 2026-12-17

### Added

- `socks5h://` proxy URLs are accepted as an alias for `socks5://` (tunfetch always lets the
  SOCKS5 proxy resolve hostnames).
- Proxy URL schemes are case-insensitive (`SOCKS5://`, `HTTP://`, ...).

## 0.2.0 - 2026-12-16

### Added

- TLS for `https://` targets through every proxy type, using rustls compiled to WebAssembly with
  the Mozilla root store (webpki-roots).
- `https://` proxies (TLS to the proxy, including TLS inside TLS for `https://` targets).
- HTTP proxies: `CONNECT` tunnels for `https://` targets, absolute-form requests for `http://`
  targets, `Proxy-Authorization` from the proxy URL's credentials.
- `tls` option (`ca`, `rejectUnauthorized`) for targets and `proxyTls` for the proxy connection;
  `tls` without `proxy` makes a direct connection through tunfetch's TLS stack.
- Fetch semantics aligned with the Workers `fetch()`: request inputs and body types, redirect modes
  and the 301/302/303/307/308 method and body rules, `Authorization` and `Proxy-Authorization`
  stripped on cross-origin redirects, `response.url` / `response.redirected` (kept on `clone()`),
  automatic `gzip` / `br` decoding, `AbortSignal`, `TypeError` for network errors.
- Without `proxy` and `tls`, `tunfetch` delegates to the native `fetch()`.
- TypeScript types and a default export.

### Changed

- Lower CPU cost for TLS: cached client configs, TLS session resumption, X25519 and
  ChaCha20-Poly1305 preferred.

### Security

- Decompression is bounded (64 KiB chunks), so a compressed response cannot exhaust the isolate's
  memory.
- A user-set `Proxy-Authorization` header is never sent to the origin through a tunnel.
- Proxy credentials never appear in error messages or debug output; passwords containing `/`, `?`
  or `#` are parsed correctly.
- Stricter SOCKS5 and HTTP `CONNECT` response parsing (length limits, version and method checks).

## 0.1.0 - 2026-07-05

- Initial preview release.

