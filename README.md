# tunfetch

⚡ Drop-in `fetch()` replacement for [Cloudflare Workers](https://workers.cloudflare.com/) with SOCKS5, HTTP and HTTPS proxy support, built with Rust and WASM 🦀

Workers' built-in `fetch()` cannot use a proxy. `tunfetch` takes the same arguments and returns a
standard `Response`; it also accepts a `proxy` option, and `tls` options for custom CAs.

## 📦 Install

```sh
npm install tunfetch-wasm
```

## 🚀 Usage

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // Anything you'd pass to fetch() works: string/URL/Request, headers, any body type,
    // redirect modes, AbortSignal, ...
    const res = await tunfetch("https://api.example.com/items", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ hello: "world" }),
      proxy: env.PROXY_URL, // e.g. "socks5://user:pass@proxy.example.com:1080"
    });

    return res;
  },
};
```

Without a `proxy` (and without `tls`), `tunfetch` simply calls the native `fetch()`, so it can be
used everywhere unconditionally.

Like `fetch()`, there is no built-in timeout; pass a signal, e.g.
`tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`.

### 🔌 Supported proxy schemes

| Scheme | Example | Default port | Notes |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | username/password or no auth; hostnames are always resolved by the proxy (so both schemes behave the same) |
| `http` | `http://user:pass@host:8080` | 80 | `CONNECT` tunnel for `https://` targets, absolute-form requests for `http://` targets |
| `https` | `https://user:pass@host:443` | 443 | like `http`, but the connection to the proxy is TLS encrypted |

Schemes are case-insensitive. Percent-encode the username and password (e.g. with
`encodeURIComponent`). Both `http://` and `https://` targets work with every proxy type. Proxy
credentials never appear in error messages.

### ⚙️ Options

`tunfetch(input, init)` accepts every standard `RequestInit` member, plus:

| Option | Type | Description |
| --- | --- | --- |
| `proxy` | `string` | Proxy URL (see above). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | TLS settings for `https://` targets: extra trusted CA certificates (PEM, added to the built-in Mozilla roots), or disable verification. Passing `tls` without `proxy` makes a direct connection through tunfetch's own TLS stack; Workers' `connect()` cannot reach Cloudflare-hosted sites directly, so use a proxy (or plain `fetch()`) for those. |
| `proxyTls` | same as `tls` | TLS settings for the connection to an `https://` proxy. |

TypeScript types are included.

## 🧭 Behaviour compared to `fetch()`

`tunfetch` is tested against the native Workers `fetch()` (in workerd) for everyday use: request
inputs, header forms, body types (string, `ArrayBuffer`, typed arrays, `Blob`, `FormData`,
`URLSearchParams`, streams), redirects (`follow`/`manual`, 301/302/303/307/308 method and body
rules, `Authorization` dropped on cross-origin redirects, `response.redirected`/`response.url`),
response bodies (streaming, `HEAD`/204/304), multiple `Set-Cookie` headers, automatic `gzip`/`br`
decoding (like Workers, `deflate` is passed through), `AbortSignal` and errors (`TypeError`).

Request bodies are streamed like native `fetch()` does: a `ReadableStream` body is sent with
`Transfer-Encoding: chunked` as it is read, only as fast as the connection accepts it, so large
uploads don't have to fit in memory; buffered bodies (strings, `ArrayBuffer`, `Blob`, `FormData`,
...) and forwarded requests with a `Content-Length` keep it. A stream can only be sent once, so a
redirect that would resend it (301, 302, 307, 308) rejects with a `TypeError`, while a 303 turns
into a `GET` without body; buffered bodies are resent on 307/308. Aborting during an upload cancels
the body stream with the abort reason.

Differences when a proxy (or `tls`) is used:

* HTTP/1.1 only.
* Connections are kept alive and reused, but only within one incoming request: `tunfetch()` calls
  made while handling the same request (one after another or at the same time), and redirect hops
  to the same origin, share idle connections to the same origin through the same proxy. Workers do
  not allow a connection to be used on behalf of another request, so each incoming request opens
  its own. A connection is reused once its response body has been read to the end; at most 6 idle
  connections per origin are kept, for up to 30 seconds.
* A request body that errors while being sent makes the request reject with a `TypeError`
  (workerd's `fetch()` sends what it got as if it were the whole body). Streams the runtime knows
  the length of (`FixedLengthStream`, `blob.stream()`) are sent chunked rather than with a
  `Content-Length`, and a `Request` input whose body is such a stream, without a `Content-Length`
  header, is read into memory before sending.
* `redirect: "error"` follows the Fetch spec (workerd's own `fetch()` rejects every request in
  this mode, and so does `tunfetch` without `proxy`/`tls`, since it delegates).
* Workers-specific `cf` options and the Cloudflare cache don't apply to proxied requests.
* A proxy that refuses a `CONNECT` tunnel (e.g. `407`) makes the request reject with a `TypeError`;
  for plain `http://` targets through an HTTP proxy, the proxy's response (e.g. `407`) is returned.
* Non-ASCII hostnames in a redirect `Location` are rejected.
* CPU cost: TLS runs inside WebAssembly instead of in the runtime, so requests through a proxy use
  more CPU time than native `fetch()`. Measured on Cloudflare (`wrangler tail` CPU time, real proxy):
  plain HTTP through a proxy ≈ 25 ms; an HTTPS request through a proxy ≈ 15–100 ms, depending on
  whether the isolate is warm and can resume a cached TLS session (as low as ~3 ms when it can);
  a 5 MB HTTPS download ≈ 230–340 ms. TLS client configs and sessions are cached per isolate, and
  X25519 / ChaCha20-Poly1305 are preferred because they are the fastest choices without hardware
  crypto. This fits easily in the Workers Paid plan limits but exceeds the Free plan's 10 ms CPU
  budget for most HTTPS requests.

## 📋 Requirements

* Cloudflare Workers (or `wrangler dev` / workerd locally). No compatibility flags are needed.
* The package adds about 600 KB (gzip) to your Worker, which fits the Free plan's size limit, but
  see the CPU note above: the Workers Paid plan is recommended for HTTPS through a proxy.

## ⚙️ How it works

Workers can open raw TCP connections (`cloudflare:sockets`), but the runtime's TLS cannot be layered
inside a proxy tunnel. `tunfetch` therefore compiles a complete client stack to WebAssembly: the
SOCKS5 / HTTP `CONNECT` handshake, TLS via [rustls](https://github.com/rustls/rustls) with the
Mozilla root store ([webpki-roots](https://github.com/rustls/webpki-roots)), and HTTP/1.1 via
[hyper](https://hyper.rs/). A thin JavaScript wrapper normalises the arguments through the
standard `Request` class and builds a standard `Response` with a streaming body.

## 🛠️ Development

The core logic lives in `crates/tunfetch` and is wasm independent and unit tested natively; a thin
binding layer exposes it to JavaScript.

```sh
./crates/tunfetch/build.sh   # build the npm package into crates/tunfetch/pkg (don't use wasm-pack directly)
npm run test:unit            # cargo test
npm run test:integration     # end-to-end tests in workerd (needs a running Docker daemon)
```

The integration suite starts its own containers (httpbin, squid and gost), runs every HTTP test
for each mode (direct, HTTP proxy, HTTPS proxy, SOCKS5 proxy, each with `http://` and `https://`
targets) and compares behaviour with the native `fetch()`. `TUNFETCH_BENCH=1` runs only
the TLS cost benchmarks in `tests/integration/bench` instead.

## 📄 License

[MIT](./LICENSE)
