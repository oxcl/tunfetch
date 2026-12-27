# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> 本文为翻译版本，如有出入，以[英文 README](../README.md)为准。

⚡ 可直接替代 [Cloudflare Workers](https://workers.cloudflare.com/) 中 `fetch()` 的库，支持 SOCKS5、HTTP 和 HTTPS 代理，使用 Rust 和 WASM 构建 🦀

Workers 内置的 `fetch()` 无法使用代理。`tunfetch` 接受相同的参数，返回标准的 `Response`，并额外支持 `proxy` 选项，以及用于自定义 CA 的 `tls` 选项。

**[网站](https://oxcl.github.io/tunfetch/zh/)** · **[示例](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 安装

```sh
npm install tunfetch-wasm
```

## 🚀 用法

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // 能传给 fetch() 的都可以用：字符串/URL/Request、请求头、任意类型的请求体、重定向模式、AbortSignal 等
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

如果不传 `proxy`（也不传 `tls`），`tunfetch` 会直接调用原生 `fetch()`，因此可以放心地在任何地方使用。

与 `fetch()` 一样，它没有内置超时。请传入 signal，例如 `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`。

更多可直接运行的[示例](https://github.com/oxcl/tunfetch/tree/main/examples)：流式网关、代理故障切换、自定义证书颁发机构，以及使用 `HTMLRewriter` 抓取网页。

### 🔌 支持的代理协议

| 协议 | 示例 | 默认端口 | 说明 |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | 用户名/密码认证或无认证；主机名始终由代理解析（因此两种协议的行为相同） |
| `http` | `http://user:pass@host:8080` | 80 | 对 `https://` 目标使用 `CONNECT` 隧道，对 `http://` 目标使用绝对形式的请求 |
| `https` | `https://user:pass@host:443` | 443 | 与 `http` 相同，但与代理之间的连接使用 TLS 加密 |

协议名不区分大小写。用户名和密码需要进行百分号编码（例如使用 `encodeURIComponent`）。所有代理类型都支持 `http://` 和 `https://` 目标。代理凭据绝不会出现在错误信息中。

### ⚙️ 选项

`tunfetch(input, init)` 接受 `RequestInit` 的所有标准字段，此外还有：

| 选项 | 类型 | 说明 |
| --- | --- | --- |
| `proxy` | `string` | 代理 URL（见上文）。 |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | `https://` 目标的 TLS 设置：添加受信任的 CA 证书（PEM 格式，与内置的 Mozilla 根证书一起使用），或关闭证书验证。只传 `tls` 而不传 `proxy` 时，会通过 tunfetch 自带的 TLS 直接连接。Workers 的 `connect()` 无法直接访问托管在 Cloudflare 上的网站，访问这类网站请使用代理（或普通的 `fetch()`）。 |
| `proxyTls` | 与 `tls` 相同 | 与 `https://` 代理之间连接的 TLS 设置。 |

## 🧭 与 `fetch()` 的行为对比

tunfetch 的目标是与 Workers 的 `fetch()` 行为一致，两者已在 workerd 中逐项对比。

**相同之处**

* **输入：** 字符串、`URL`、`Request`，以及各种形式的请求头。
* **请求体：** 字符串、`ArrayBuffer`、类型化数组、`Blob`、`FormData`、`URLSearchParams` 和流。流会边读边上传，因此大文件上传无需全部放入内存。
* **重定向：** `follow` 和 `manual`，301/302/303/307/308 的方法与请求体规则，跨源跳转时移除 `Authorization`，以及 `response.url` 和 `response.redirected`。
* **响应：** 流式响应体、`HEAD`/204/304、多个 `Set-Cookie`、`gzip` 和 `br` 解码（`deflate` 原样返回，与 Workers 一致）。
* **错误：** 支持 `AbortSignal`，网络故障时抛出 `TypeError`。

**不同之处**

|  | tunfetch（使用 `proxy` 或 `tls` 时） |
| --- | --- |
| HTTP 版本 | 仅支持 HTTP/1.1。 |
| 连接复用 | 仅限同一个传入请求内。Workers 不允许一个请求使用另一个请求的连接。 |
| `redirect: "error"` | 按 Fetch 规范工作。Workers 自带的 `fetch()` 在此模式下会拒绝所有请求。 |
| 上传途中出错的流式请求体 | 以 `TypeError` 失败。Workers 会把已读取的部分当作完整内容发送。 |
| 重定向时的流式请求体 | 301/302/307/308 以 `TypeError` 失败（流无法发送两次），与 Workers 一致。303 会变为 `GET`。 |
| 已知长度的流（`FixedLengthStream`、`blob.stream()`） | 以分块方式发送，不带 `Content-Length`。 |
| 代理拒绝建立隧道（例如 `407`） | 以 `TypeError` 失败。通过 HTTP 代理访问 `http://` 目标时，返回代理的响应。 |
| `cf` 选项和 Cloudflare 缓存 | 对经过代理的请求不生效。 |
| 重定向的 `Location` 中含有非 ASCII 主机名 | 会被拒绝。 |

**CPU 开销。** TLS 在 WebAssembly 中运行，而不是由运行时处理，因此经过代理的请求比原生 `fetch()` 消耗更多 CPU 时间。以下数据在 Cloudflare 上使用真实代理测得：

| 经过代理的请求 | CPU 时间 |
| --- | --- |
| 原生 `fetch()`（对比） | ≈ 3 ms |
| 普通 HTTP | ≈ 25 ms |
| HTTPS | 15–100 ms（能恢复已缓存的 TLS 会话时，最低 ≈ 3 ms） |
| 通过 HTTPS 下载 5 MB | 230–340 ms |

Workers 付费套餐完全够用，但大多数 HTTPS 请求会超过免费套餐的 10 毫秒上限。

## ⚙️ 工作原理

Workers 可以打开原始 TCP 连接（`cloudflare:sockets`），但运行时自带的 TLS 无法用在代理隧道内。因此 `tunfetch` 把一套完整的客户端编译成了 WebAssembly：SOCKS5 / HTTP `CONNECT` 握手、基于 [rustls](https://github.com/rustls/rustls) 和 Mozilla 根证书（[webpki-roots](https://github.com/rustls/webpki-roots)）的 TLS，以及基于 [hyper](https://hyper.rs/) 的 HTTP/1.1。外面有一层轻量的 JavaScript 封装，通过标准的 `Request` 类统一处理参数，并构建带流式响应体的标准 `Response`。

## 📄 许可证

[MIT](../LICENSE)
