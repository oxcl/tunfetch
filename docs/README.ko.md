# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> 이 문서는 번역본입니다. 내용이 다를 경우 [영어 README](../README.md)가 우선합니다.

⚡ [Cloudflare Workers](https://workers.cloudflare.com/)의 `fetch()`를 그대로 대체하는 라이브러리. SOCKS5, HTTP, HTTPS 프록시를 지원하며 Rust와 WASM으로 만들었습니다 🦀

Workers에 내장된 `fetch()`는 프록시를 사용할 수 없습니다. `tunfetch`는 같은 인수를 받아 표준 `Response`를 반환합니다. 여기에 `proxy` 옵션과 사용자 지정 CA를 위한 `tls` 옵션도 받습니다.

**[웹사이트](https://oxcl.github.io/tunfetch/ko/)** · **[예제](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 설치

```sh
npm install tunfetch-wasm
```

## 🚀 사용법

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // fetch()에 넘길 수 있는 것은 모두 됩니다: 문자열/URL/Request, 헤더, 모든 본문 타입, 리다이렉트 모드, AbortSignal 등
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

`proxy`와 `tls`가 모두 없으면 `tunfetch`는 네이티브 `fetch()`를 그대로 호출합니다. 따라서 조건 없이 어디서나 사용할 수 있습니다.

`fetch()`와 마찬가지로 내장된 타임아웃은 없습니다. `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`처럼 시그널을 넘기세요.

바로 실행해 볼 수 있는 다른 [예제](https://github.com/oxcl/tunfetch/tree/main/examples): 스트리밍 게이트웨이, 프록시 대체(fallback), 사용자 지정 인증 기관, `HTMLRewriter`를 이용한 스크래핑.

### 🔌 지원하는 프록시 스킴

| 스킴 | 예시 | 기본 포트 | 비고 |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | 사용자 이름/비밀번호 또는 인증 없음. 호스트 이름은 항상 프록시가 해석합니다(따라서 두 스킴의 동작은 같습니다) |
| `http` | `http://user:pass@host:8080` | 80 | `https://` 대상에는 `CONNECT` 터널, `http://` 대상에는 절대 형식 요청을 사용합니다 |
| `https` | `https://user:pass@host:443` | 443 | `http`와 같지만 프록시와의 연결이 TLS로 암호화됩니다 |

스킴은 대소문자를 구분하지 않습니다. 사용자 이름과 비밀번호는 퍼센트 인코딩하세요(예: `encodeURIComponent`). 모든 프록시 유형에서 `http://`와 `https://` 대상을 모두 사용할 수 있습니다. 프록시 자격 증명은 오류 메시지에 절대 나타나지 않습니다.

### ⚙️ 옵션

`tunfetch(input, init)`는 `RequestInit`의 모든 표준 필드와 함께 다음을 받습니다.

| 옵션 | 타입 | 설명 |
| --- | --- | --- |
| `proxy` | `string` | 프록시 URL(위 참조). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | `https://` 대상의 TLS 설정. 신뢰할 CA 인증서를 추가하거나(PEM 형식, 내장된 Mozilla 루트 인증서에 더해짐) 검증을 끌 수 있습니다. `proxy` 없이 `tls`만 넘기면 tunfetch 자체 TLS로 직접 연결합니다. Workers의 `connect()`는 Cloudflare에서 호스팅되는 사이트에 직접 연결할 수 없으므로, 그런 사이트에는 프록시(또는 일반 `fetch()`)를 사용하세요. |
| `proxyTls` | `tls`와 동일 | `https://` 프록시와의 연결에 대한 TLS 설정. |

## 🧭 `fetch()`와의 동작 비교

tunfetch는 Workers의 `fetch()`처럼 동작하도록 만들어졌으며, workerd에서 둘의 동작을 나란히 비교했습니다.

**똑같이 작동하는 것**

* **입력:** 문자열, `URL`, `Request`, 모든 형태의 헤더.
* **본문:** 문자열, `ArrayBuffer`, 타입 배열, `Blob`, `FormData`, `URLSearchParams`, 스트림. 스트림은 읽는 대로 업로드하므로 큰 업로드도 메모리에 모두 담을 필요가 없습니다.
* **리다이렉트:** `follow`와 `manual`, 301/302/303/307/308의 메서드 및 본문 규칙, 다른 출처로 이동할 때 `Authorization` 제거, `response.url`과 `response.redirected`.
* **응답:** 스트리밍 본문, `HEAD`/204/304, 여러 개의 `Set-Cookie`, `gzip`과 `br` 디코딩(`deflate`는 Workers처럼 그대로 전달).
* **오류:** `AbortSignal` 지원, 네트워크 실패 시 `TypeError`.

**다른 점**

|  | tunfetch(`proxy` 또는 `tls` 사용 시) |
| --- | --- |
| HTTP 버전 | HTTP/1.1만 지원. |
| 연결 재사용 | 하나의 수신 요청 안에서만 가능합니다. Workers는 한 요청이 다른 요청의 연결을 사용하는 것을 허용하지 않습니다. |
| `redirect: "error"` | Fetch 명세대로 작동합니다. Workers의 `fetch()`는 이 모드에서 모든 요청을 거부합니다. |
| 업로드 도중 실패한 스트림 본문 | `TypeError`로 실패합니다. Workers는 그때까지 읽은 내용을 완전한 것처럼 보냅니다. |
| 리다이렉트 시의 스트림 본문 | 301/302/307/308은 Workers와 같이 `TypeError`로 실패합니다(스트림은 두 번 보낼 수 없음). 303은 `GET`이 됩니다. |
| 길이를 아는 스트림(`FixedLengthStream`, `blob.stream()`) | `Content-Length` 없이 청크 방식으로 전송됩니다. |
| 프록시가 터널을 거부함(예: `407`) | `TypeError`로 실패합니다. HTTP 프록시를 통한 `http://` 대상의 경우 프록시의 응답을 반환합니다. |
| `cf` 옵션과 Cloudflare 캐시 | 프록시를 거치는 요청에는 적용되지 않습니다. |
| 리다이렉트 `Location`의 비 ASCII 호스트 이름 | 거부됩니다. |

**CPU 비용.** TLS가 런타임이 아닌 WebAssembly에서 실행되므로, 프록시를 거치는 요청은 네이티브 `fetch()`보다 CPU 시간을 더 씁니다. Cloudflare에서 실제 프록시로 측정한 값입니다.

| 프록시를 거치는 요청 | CPU 시간 |
| --- | --- |
| 네이티브 `fetch()`(비교용) | ≈ 3 ms |
| 일반 HTTP | ≈ 25 ms |
| HTTPS | 15–100 ms(캐시된 TLS 세션을 재개할 수 있으면 최소 ≈ 3 ms) |
| HTTPS로 5 MB 다운로드 | 230–340 ms |

Workers 유료 요금제에는 충분히 들어맞지만, 대부분의 HTTPS 요청은 무료 요금제의 10밀리초 한도를 넘습니다.

## ⚙️ 작동 방식

Workers는 TCP 연결(`cloudflare:sockets`)을 직접 열 수 있지만, 런타임의 TLS는 프록시 터널 안에서 사용할 수 없습니다. 그래서 `tunfetch`는 클라이언트 전체를 WebAssembly로 컴파일합니다. SOCKS5 / HTTP `CONNECT` 핸드셰이크, [rustls](https://github.com/rustls/rustls)와 Mozilla 루트 인증서([webpki-roots](https://github.com/rustls/webpki-roots))를 이용한 TLS, [hyper](https://hyper.rs/)를 이용한 HTTP/1.1이 들어 있습니다. 얇은 JavaScript 래퍼가 표준 `Request` 클래스로 인수를 정리하고, 본문을 스트리밍하는 표준 `Response`를 만듭니다.

## 📄 라이선스

[MIT](../LICENSE)
