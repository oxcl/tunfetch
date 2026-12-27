# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> これは翻訳版です。内容に違いがある場合は、[英語版 README](../README.md)が優先されます。

⚡ [Cloudflare Workers](https://workers.cloudflare.com/) の `fetch()` をそのまま置き換えられるライブラリ。SOCKS5、HTTP、HTTPS プロキシに対応し、Rust と WASM で作られています 🦀

Workers に組み込みの `fetch()` ではプロキシを使えません。`tunfetch` は同じ引数を受け取り、標準の `Response` を返します。さらに、`proxy` オプションと、独自の CA を使うための `tls` オプションを指定できます。

**[ウェブサイト](https://oxcl.github.io/tunfetch/ja/)** · **[サンプル](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 インストール

```sh
npm install tunfetch-wasm
```

## 🚀 使い方

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // fetch() に渡せるものはすべて使えます: 文字列/URL/Request、ヘッダー、あらゆるボディ、リダイレクトモード、AbortSignal など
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

`proxy` も `tls` も指定しない場合、`tunfetch` はネイティブの `fetch()` を呼び出すだけです。そのため、どこでも条件分岐なしで使えます。

`fetch()` と同じく、組み込みのタイムアウトはありません。`tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })` のようにシグナルを渡してください。

そのまま動かせる[サンプル](https://github.com/oxcl/tunfetch/tree/main/examples)もあります。ストリーミングゲートウェイ、プロキシのフォールバック、独自の認証局、`HTMLRewriter` を使ったスクレイピングです。

### 🔌 対応するプロキシのスキーム

| スキーム | 例 | 既定のポート | 備考 |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | ユーザー名とパスワード、または認証なし。ホスト名は常にプロキシ側で解決されます（そのため両スキームの動作は同じです） |
| `http` | `http://user:pass@host:8080` | 80 | `https://` の宛先には `CONNECT` トンネル、`http://` の宛先には絶対形式のリクエストを使います |
| `https` | `https://user:pass@host:443` | 443 | `http` と同じですが、プロキシとの接続が TLS で暗号化されます |

スキームの大文字と小文字は区別されません。ユーザー名とパスワードはパーセントエンコードしてください（例: `encodeURIComponent`）。どの種類のプロキシでも、`http://` と `https://` の両方の宛先を使えます。プロキシの認証情報がエラーメッセージに出ることはありません。

### ⚙️ オプション

`tunfetch(input, init)` は `RequestInit` の標準フィールドをすべて受け取り、さらに次を指定できます。

| オプション | 型 | 説明 |
| --- | --- | --- |
| `proxy` | `string` | プロキシの URL（上記を参照）。 |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | `https://` の宛先に対する TLS 設定。信頼する CA 証明書の追加（PEM 形式。組み込みの Mozilla ルート証明書に加わります）、または検証の無効化ができます。`proxy` なしで `tls` を渡すと、tunfetch 自身の TLS で直接接続します。Workers の `connect()` は Cloudflare でホストされているサイトに直接接続できないため、その場合はプロキシ（または通常の `fetch()`）を使ってください。 |
| `proxyTls` | `tls` と同じ | `https://` プロキシとの接続に対する TLS 設定。 |

## 🧭 `fetch()` との動作の比較

tunfetch は Workers の `fetch()` と同じように動くことを目指しており、workerd 上で両者の動作を直接比較しています。

**同じように動くもの**

* **入力:** 文字列、`URL`、`Request`、あらゆる形式のヘッダー。
* **ボディ:** 文字列、`ArrayBuffer`、型付き配列、`Blob`、`FormData`、`URLSearchParams`、ストリーム。ストリームは読み込みながら送信するため、大きなアップロードでもメモリに収める必要はありません。
* **リダイレクト:** `follow` と `manual`、301/302/303/307/308 のメソッドとボディの規則、別オリジンへ移る際の `Authorization` の削除、`response.url` と `response.redirected`。
* **レスポンス:** ボディのストリーミング、`HEAD`/204/304、複数の `Set-Cookie`、`gzip` と `br` のデコード（`deflate` は Workers と同じくそのまま渡されます）。
* **エラー:** `AbortSignal` に対応し、ネットワーク障害では `TypeError` になります。

**違うところ**

|  | tunfetch（`proxy` または `tls` を指定した場合） |
| --- | --- |
| HTTP のバージョン | HTTP/1.1 のみ。 |
| 接続の再利用 | 1 つの受信リクエストの中だけ。Workers では、あるリクエストが別のリクエストの接続を使うことはできません。 |
| `redirect: "error"` | Fetch の仕様どおりに動きます。Workers の `fetch()` は、このモードではすべてのリクエストを拒否します。 |
| アップロードの途中で失敗したストリームのボディ | `TypeError` で失敗します。Workers は、それまでに読んだ分を完全なものとして送信します。 |
| リダイレクト時のストリームのボディ | 301/302/307/308 は Workers と同じく `TypeError` で失敗します（ストリームは 2 回送れないため）。303 は `GET` になります。 |
| 長さがわかっているストリーム（`FixedLengthStream`、`blob.stream()`） | `Content-Length` ではなく、チャンク形式で送信されます。 |
| プロキシがトンネルを拒否した場合（例: `407`） | `TypeError` で失敗します。HTTP プロキシ経由の `http://` の宛先では、プロキシのレスポンスが返されます。 |
| `cf` オプションと Cloudflare のキャッシュ | プロキシ経由のリクエストには適用されません。 |
| リダイレクトの `Location` に含まれる非 ASCII のホスト名 | 拒否されます。 |

**CPU コスト。** TLS はランタイムではなく WebAssembly で動くため、プロキシ経由のリクエストはネイティブの `fetch()` より多くの CPU 時間を使います。Cloudflare 上で本物のプロキシを使って測定した値です。

| プロキシ経由のリクエスト | CPU 時間 |
| --- | --- |
| ネイティブの `fetch()`（比較用） | ≈ 3 ms |
| 通常の HTTP | ≈ 25 ms |
| HTTPS | 15–100 ms（キャッシュした TLS セッションを再開できる場合は最短で ≈ 3 ms） |
| HTTPS での 5 MB のダウンロード | 230–340 ms |

Workers の有料プランには十分収まりますが、ほとんどの HTTPS リクエストは無料プランの上限である 10 ミリ秒を超えます。

## ⚙️ 仕組み

Workers は生の TCP 接続（`cloudflare:sockets`）を開けますが、ランタイムの TLS をプロキシのトンネルの中で使うことはできません。そこで `tunfetch` は、クライアント一式を WebAssembly にコンパイルしています。SOCKS5 / HTTP `CONNECT` のハンドシェイク、[rustls](https://github.com/rustls/rustls) と Mozilla のルート証明書（[webpki-roots](https://github.com/rustls/webpki-roots)）による TLS、[hyper](https://hyper.rs/) による HTTP/1.1 です。薄い JavaScript のラッパーが標準の `Request` クラスで引数を整え、ボディをストリーミングする標準の `Response` を組み立てます。

## 📄 ライセンス

[MIT](../LICENSE)
