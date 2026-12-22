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

tunfetch is built to act like the Workers `fetch()`, and its behaviour was compared side by side
with it in workerd.

**Works the same**

* **Inputs:** strings, `URL`, `Request`, every header form.
* **Bodies:** strings, `ArrayBuffer`, typed arrays, `Blob`, `FormData`, `URLSearchParams`, streams.
  Streams are uploaded as they are read, so big uploads never have to fit in memory.
* **Redirects:** `follow` and `manual`, the 301/302/303/307/308 method and body rules,
  `Authorization` dropped on cross-origin hops, `response.url` and `response.redirected`.
* **Responses:** streamed bodies, `HEAD`/204/304, repeated `Set-Cookie`, `gzip` and `br` decoded
  (`deflate` is passed through, like Workers).
* **Errors:** `AbortSignal` support, and a `TypeError` for network failures.

**Differences**

| | tunfetch (with `proxy` or `tls`) |
| --- | --- |
| HTTP version | HTTP/1.1 only. |
| Connection reuse | Within one incoming request only. Workers don't let one request use another's connections. |
| `redirect: "error"` | Works as the Fetch spec says. Workers' own `fetch()` rejects every request in this mode. |
| Stream body that fails mid-upload | Rejects with a `TypeError`. Workers sends what it had as if it were complete. |
| Stream body on a redirect | 301/302/307/308 reject with a `TypeError` (the stream can't be sent twice), like Workers. 303 becomes a `GET`. |
| Streams of known length (`FixedLengthStream`, `blob.stream()`) | Sent chunked, not with `Content-Length`. |
| Proxy refuses the tunnel (e.g. `407`) | Rejects with a `TypeError`. For `http://` targets through an HTTP proxy, the proxy's response is returned. |
| `cf` options and the Cloudflare cache | Don't apply to proxied requests. |
| Non-ASCII hostname in a redirect `Location` | Rejected. |

**CPU cost.** TLS runs in WebAssembly instead of in the runtime, so proxied requests use more CPU
time than native `fetch()`. Measured on Cloudflare with a real proxy:

| Request through a proxy | CPU time |
| --- | --- |
| Native `fetch()`, for comparison | ≈ 3 ms |
| Plain HTTP | ≈ 25 ms |
| HTTPS | 15–100 ms (as low as ≈ 3 ms when a cached TLS session can be resumed) |
| 5 MB HTTPS download | 230–340 ms |

That fits comfortably in the Workers Paid plan, but it is more than the Free plan's 10 ms limit for
most HTTPS requests.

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
