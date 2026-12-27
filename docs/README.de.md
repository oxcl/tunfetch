# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> Dies ist eine Übersetzung. Bei Abweichungen gilt die [englische README](../README.md).

⚡ Direkter Ersatz für `fetch()` in [Cloudflare Workers](https://workers.cloudflare.com/) mit Unterstützung für SOCKS5-, HTTP- und HTTPS-Proxys, gebaut mit Rust und WASM 🦀

Das eingebaute `fetch()` von Workers kann keinen Proxy verwenden. `tunfetch` nimmt dieselben Argumente entgegen und gibt eine normale `Response` zurück. Zusätzlich akzeptiert es die Option `proxy` sowie `tls`-Optionen für eigene CAs.

**[Website](https://oxcl.github.io/tunfetch/de/)** · **[Beispiele](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 Installation

```sh
npm install tunfetch-wasm
```

## 🚀 Verwendung

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // Alles, was fetch() akzeptiert, funktioniert: String/URL/Request, Header, jeder Body-Typ, Redirect-Modi, AbortSignal, ...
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

Ohne `proxy` (und ohne `tls`) ruft `tunfetch` einfach das native `fetch()` auf. Du kannst es also überall bedenkenlos einsetzen.

Wie bei `fetch()` gibt es kein eingebautes Timeout. Übergib ein Signal, z. B. `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`.

Weitere lauffähige [Beispiele](https://github.com/oxcl/tunfetch/tree/main/examples): ein streamendes Gateway, Ausweichen auf andere Proxys, eigene Zertifizierungsstellen und Scraping mit `HTMLRewriter`.

### 🔌 Unterstützte Proxy-Schemata

| Schema | Beispiel | Standardport | Hinweise |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | Benutzername/Passwort oder keine Authentifizierung; Hostnamen löst immer der Proxy auf (beide Schemata verhalten sich also gleich) |
| `http` | `http://user:pass@host:8080` | 80 | `CONNECT`-Tunnel für `https://`-Ziele, Anfragen in Absolute-Form für `http://`-Ziele |
| `https` | `https://user:pass@host:443` | 443 | wie `http`, aber die Verbindung zum Proxy ist mit TLS verschlüsselt |

Bei Schemata spielt Groß- und Kleinschreibung keine Rolle. Benutzername und Passwort müssen prozentkodiert werden (z. B. mit `encodeURIComponent`). Ziele mit `http://` und `https://` funktionieren mit jedem Proxy-Typ. Proxy-Zugangsdaten erscheinen nie in Fehlermeldungen.

### ⚙️ Optionen

`tunfetch(input, init)` akzeptiert alle Standardfelder von `RequestInit` und zusätzlich:

| Option | Typ | Beschreibung |
| --- | --- | --- |
| `proxy` | `string` | Proxy-URL (siehe oben). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | TLS-Einstellungen für `https://`-Ziele: zusätzliche vertrauenswürdige CA-Zertifikate (PEM, ergänzend zu den eingebauten Mozilla-Stammzertifikaten) oder Abschalten der Prüfung. `tls` ohne `proxy` baut eine direkte Verbindung über den TLS-Stack von tunfetch auf. Das `connect()` von Workers kann bei Cloudflare gehostete Websites nicht direkt erreichen; verwende dafür einen Proxy (oder einfach `fetch()`). |
| `proxyTls` | wie `tls` | TLS-Einstellungen für die Verbindung zu einem `https://`-Proxy. |

## 🧭 Verhalten im Vergleich zu `fetch()`

tunfetch soll sich wie das `fetch()` von Workers verhalten. Beide wurden in workerd direkt miteinander verglichen.

**Funktioniert gleich**

* **Eingaben:** Strings, `URL`, `Request`, alle Header-Formen.
* **Bodys:** Strings, `ArrayBuffer`, Typed Arrays, `Blob`, `FormData`, `URLSearchParams`, Streams. Streams werden beim Lesen hochgeladen, große Uploads müssen also nie in den Speicher passen.
* **Weiterleitungen:** `follow` und `manual`, die Methoden- und Body-Regeln für 301/302/303/307/308, Entfernen von `Authorization` beim Wechsel des Origins, `response.url` und `response.redirected`.
* **Antworten:** gestreamte Bodys, `HEAD`/204/304, mehrfaches `Set-Cookie`, Dekodierung von `gzip` und `br` (`deflate` wird wie bei Workers durchgereicht).
* **Fehler:** Unterstützung für `AbortSignal` und ein `TypeError` bei Netzwerkfehlern.

**Unterschiede**

|  | tunfetch (mit `proxy` oder `tls`) |
| --- | --- |
| HTTP-Version | Nur HTTP/1.1. |
| Wiederverwendung von Verbindungen | Nur innerhalb einer eingehenden Anfrage. Workers lassen nicht zu, dass eine Anfrage die Verbindungen einer anderen nutzt. |
| `redirect: "error"` | Funktioniert gemäß Fetch-Spezifikation. Das `fetch()` von Workers lehnt in diesem Modus jede Anfrage ab. |
| Stream-Body, der während des Uploads fehlschlägt | Schlägt mit einem `TypeError` fehl. Workers senden das bereits Gelesene, als wäre es vollständig. |
| Stream-Body bei einer Weiterleitung | 301/302/307/308 schlagen wie bei Workers mit einem `TypeError` fehl (der Stream kann nicht zweimal gesendet werden). 303 wird zu einem `GET`. |
| Streams mit bekannter Länge (`FixedLengthStream`, `blob.stream()`) | Werden in Chunks gesendet, nicht mit `Content-Length`. |
| Proxy lehnt den Tunnel ab (z. B. `407`) | Schlägt mit einem `TypeError` fehl. Bei `http://`-Zielen über einen HTTP-Proxy wird die Antwort des Proxys zurückgegeben. |
| `cf`-Optionen und der Cloudflare-Cache | Gelten nicht für Anfragen über einen Proxy. |
| Hostname mit Nicht-ASCII-Zeichen in der `Location` einer Weiterleitung | Wird abgelehnt. |

**CPU-Kosten.** TLS läuft in WebAssembly statt in der Laufzeitumgebung. Anfragen über einen Proxy brauchen deshalb mehr CPU-Zeit als das native `fetch()`. Gemessen auf Cloudflare mit einem echten Proxy:

| Anfrage über einen Proxy | CPU-Zeit |
| --- | --- |
| Natives `fetch()`, zum Vergleich | ≈ 3 ms |
| Einfaches HTTP | ≈ 25 ms |
| HTTPS | 15–100 ms (nur ≈ 3 ms, wenn eine zwischengespeicherte TLS-Sitzung fortgesetzt werden kann) |
| HTTPS-Download von 5 MB | 230–340 ms |

Das passt problemlos in den kostenpflichtigen Workers-Tarif, liegt aber bei den meisten HTTPS-Anfragen über dem 10-ms-Limit des kostenlosen Tarifs.

## ⚙️ So funktioniert es

Workers können einfache TCP-Verbindungen öffnen (`cloudflare:sockets`), aber das TLS der Laufzeitumgebung lässt sich nicht in einen Proxy-Tunnel legen. `tunfetch` kompiliert deshalb einen vollständigen Client-Stack zu WebAssembly: den SOCKS5- bzw. HTTP-`CONNECT`-Handshake, TLS mit [rustls](https://github.com/rustls/rustls) und den Stammzertifikaten von Mozilla ([webpki-roots](https://github.com/rustls/webpki-roots)) sowie HTTP/1.1 mit [hyper](https://hyper.rs/). Ein dünner JavaScript-Wrapper normalisiert die Argumente über die Standardklasse `Request` und erzeugt eine normale `Response` mit gestreamtem Body.

## 📄 Lizenz

[MIT](../LICENSE)
