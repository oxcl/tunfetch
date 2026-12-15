# Proxy probe findings (2026-12-15)

Worker: `tunfetch-proxy-probe` (src/index.js), deployed to workers.dev and run against one
residential proxy endpoint that speaks HTTP CONNECT and SOCKS5 on the same port.
"Egress" is the IP reported by an IP-echo service; the proxy's egress IP is the proxy's IP.

## 1. Native `fetch()` — no proxy support

| Probe | Result |
| --- | --- |
| `fetch(url, { proxy })` | Option silently ignored; egress is a Cloudflare IP |
| `fetch(proxy, { method: "CONNECT" })` | `TypeError: Invalid HTTP method string: CONNECT` |
| `fetch("http://<proxy-ip>:<port>/")` | `403 error code: 1003` (direct IP access refused) |

There is no way to make `fetch()` use a proxy.

## 2. `cloudflare:sockets` `connect()` — works for the tunnel, not for TLS inside it

| Probe | Result |
| --- | --- |
| HTTP proxy, absolute-form `GET http://…` | ✅ egress = proxy IP |
| HTTP CONNECT tunnel → plain HTTP | ✅ egress = proxy IP |
| SOCKS5 (user/pass) tunnel → plain HTTP | ✅ egress = proxy IP |
| CONNECT/SOCKS5 tunnel → `startTls({ expectedServerHostname })` → HTTPS | ❌ clean EOF, 0 bytes, no error |
| same, without `expectedServerHostname` | ❌ same |
| tunnel to port 80 → `startTls()` (diagnostic) | ❌ clean EOF: the ClientHello never goes through the tunnel |
| control: `startTls()` / `secureTransport: "on"` straight to the target (no proxy) | ✅ works |
| TLS *to* the proxy (`secureTransport: "on"`, i.e. `https://` proxy) | ❌ this endpoint is plaintext-only; untested against a real TLS proxy |

The runtime's TLS (`secureTransport`/`startTls`) can only wrap a connection that has carried no
proxy traffic yet. Once a tunnel has been negotiated in plaintext, `startTls()` silently produces a
dead socket. **HTTPS through a proxy needs a userland TLS implementation.**

Side note: `connect()` refuses Cloudflare-hosted IPs (e.g. api.ipify.org: "proxy request failed,
cannot connect to the specified address"). Through the proxy they are reachable.

## 3. Node compat (`node:net`, `node:tls`) and npm libraries

| Probe | Result |
| --- | --- |
| `node:net` + manual CONNECT + `tls.connect({ socket, servername })` | ❌ `authorized: true` but 0 bytes; same `startTls` limitation underneath |
| `socks` (SocksClient) + `node:tls` | ❌ SOCKS part works; TLS part 0 bytes (same reason) |
| `https-proxy-agent` + `node:https` | ❌ `node:https` in Workers doesn't support custom agents |
| `undici` `ProxyAgent` | not tried: depends on Node internals that Workers doesn't have |
| `subtls` 0.5 (pure-JS TLS 1.3, P-256/AES-128 only, "not for production") over tunnel | ❌ `Illegal TLS record type 0x3` |
| **`@reclaimprotocol/tls` 0.2 (TLS 1.2/1.3 on WebCrypto) over HTTP CONNECT** | ✅ HTTPS, egress = proxy IP, handshake ≈100–140 ms |
| **`@reclaimprotocol/tls` 0.2 over SOCKS5** | ✅ HTTPS, egress = proxy IP, handshake ≈110–150 ms |

Working stack in JS: `connect()` → CONNECT/SOCKS5 handshake by hand → `@reclaimprotocol/tls`
→ HTTP/1.1 by hand. It also reaches Cloudflare-hosted targets.
Cost: about 1.5 MB uncompressed bundle (470 KB gzip, mostly the Mozilla root store and
`@peculiar/x509`). Before relying on it, check CPU time per handshake on the Free plan's 10 ms CPU
limit. Certificate verification uses Mozilla roots plus AIA fetching.

## 4. What tunfetch (Rust/WASM) still needs

Already in the crate: hyper HTTP/1 client over `worker::Socket`, HTTP proxy for plain-HTTP targets.

* **SOCKS5 handshake**: small (≈100 lines + tests). Done in JS in this probe.
* **TLS inside the tunnel**: the hard part. Use `rustls` (`futures-rustls`/`tokio-rustls` over
  the existing `TokioIo` stream) with `webpki-roots`. Points to check on `wasm32-unknown-unknown`:
  the crypto provider (`ring` needs clang with a wasm target; `rustls-rustcrypto` is pure Rust),
  a clock for certificate validity (`UnixTime` from `Date.now()` via js-sys), randomness
  (`getrandom` with the `js`/`wasm_js` backend), and the size/CPU cost of crypto in WASM rather
  than native WebCrypto.
* **`https://` proxies** (TLS to the proxy): outer TLS can be native (`secureTransport: "on"`);
  inner TLS goes through the userland stack. Needs an HTTPS proxy endpoint to verify.
