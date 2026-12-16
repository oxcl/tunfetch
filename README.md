# tunfetch

⚡ Drop-in `fetch()` replacement for [Cloudflare Workers](https://workers.cloudflare.com/) with SOCKS5, HTTP and HTTPS proxy support, built with Rust and WASM 🦀

Workers' built-in `fetch()` cannot use a proxy. `tunfetch` takes the same arguments and returns a
standard `Response`; it also accepts a `proxy` option.

## 📦 Install

```sh
npm install tunfetch-wasm
```

## 🚀 Usage

```js
import { tunfetch } from "tunfetch-wasm";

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

### 🔌 Supported proxy schemes

| Scheme | Example | Notes |
| --- | --- | --- |
| `socks5` | `socks5://user:pass@host:1080` | username/password or no auth; hostnames are resolved by the proxy |
| `http` | `http://user:pass@host:8080` | `CONNECT` tunnel for `https://` targets, absolute-form requests for `http://` targets |
| `https` | `https://user:pass@host:443` | like `http`, but the connection to the proxy is TLS encrypted |

Credentials in the proxy URL must be percent-encoded. Both `http://` and `https://` targets work
with every proxy type.

### ⚙️ Options

`tunfetch(input, init)` accepts every standard `RequestInit` member, plus:

| Option | Type | Description |
| --- | --- | --- |
| `proxy` | `string` | Proxy URL (see above). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | TLS settings for `https://` targets: extra trusted CA certificates (PEM), or disable verification. Passing `tls` without `proxy` makes a direct connection through tunfetch's own TLS stack. |
| `proxyTls` | same as `tls` | TLS settings for the connection to an `https://` proxy. |

TypeScript types are included.

## 🧭 Behaviour compared to `fetch()`

`tunfetch` is tested against the native Workers `fetch()` (in workerd) for everyday use: request
inputs, header forms, body types (string, `ArrayBuffer`, typed arrays, `Blob`, `FormData`,
`URLSearchParams`, streams), redirects (`follow`/`manual`, 301/302/303/307/308 method and body
rules, `Authorization` dropped on cross-origin redirects, `response.redirected`/`response.url`),
response bodies (streaming, `HEAD`/204/304), multiple `Set-Cookie` headers, automatic `gzip`/`br`
decoding (like Workers, `deflate` is passed through), `AbortSignal` and errors (`TypeError`).

Differences when a proxy is used:

* HTTP/1.1 only, and one connection per request (no keep-alive pool across requests).
* Request bodies are buffered before sending (streams are sent with a `Content-Length` instead of
  chunked).
* `redirect: "error"` follows the Fetch spec (workerd rejects every request in this mode).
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
npm run test:integration     # end-to-end tests in workerd (needs Docker: httpbin, squid and gost containers)
```

The integration suite runs every HTTP test for each mode (direct, HTTP proxy, HTTPS proxy, SOCKS5
proxy, each with `http://` and `https://` targets) and compares behaviour with the native `fetch()`.

## 📄 License

[LGPL-3.0](./LICENSE)
