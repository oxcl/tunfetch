# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> Это перевод. При расхождениях верной считается [английская версия README](../README.md).

⚡ Прямая замена `fetch()` для [Cloudflare Workers](https://workers.cloudflare.com/) с поддержкой прокси SOCKS5, HTTP и HTTPS, на Rust и WASM 🦀

Встроенный `fetch()` в Workers не умеет работать через прокси. `tunfetch` принимает те же аргументы и возвращает стандартный `Response`. Дополнительно он принимает параметр `proxy` и параметры `tls` для собственных центров сертификации.

**[Сайт](https://oxcl.github.io/tunfetch/ru/)** · **[Примеры](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 Установка

```sh
npm install tunfetch-wasm
```

## 🚀 Использование

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // Подходит всё, что принимает fetch(): строка/URL/Request, заголовки, любой тип тела, режимы перенаправления, AbortSignal, ...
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

Без `proxy` (и без `tls`) `tunfetch` просто вызывает встроенный `fetch()`, поэтому его можно использовать везде без дополнительных проверок.

Как и у `fetch()`, встроенного тайм-аута нет. Передайте сигнал, например `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`.

Другие готовые к запуску [примеры](https://github.com/oxcl/tunfetch/tree/main/examples): потоковый шлюз, переключение на запасной прокси, собственные центры сертификации и скрейпинг с `HTMLRewriter`.

### 🔌 Поддерживаемые схемы прокси

| Схема | Пример | Порт по умолчанию | Примечания |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | имя пользователя и пароль или без аутентификации; имена хостов всегда разрешает прокси (поэтому обе схемы работают одинаково) |
| `http` | `http://user:pass@host:8080` | 80 | туннель `CONNECT` для адресов `https://`, запросы в абсолютной форме для адресов `http://` |
| `https` | `https://user:pass@host:443` | 443 | как `http`, но соединение с прокси зашифровано с помощью TLS |

Регистр букв в схеме не важен. Имя пользователя и пароль нужно кодировать процентами (например, через `encodeURIComponent`). Адреса `http://` и `https://` работают с любым типом прокси. Учётные данные прокси никогда не попадают в сообщения об ошибках.

### ⚙️ Параметры

`tunfetch(input, init)` принимает все стандартные поля `RequestInit`, а также:

| Параметр | Тип | Описание |
| --- | --- | --- |
| `proxy` | `string` | URL прокси (см. выше). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | Настройки TLS для адресов `https://`: дополнительные доверенные сертификаты CA (PEM, в дополнение к встроенным корневым сертификатам Mozilla) или отключение проверки. Если передать `tls` без `proxy`, откроется прямое соединение через собственный TLS-стек tunfetch. Функция `connect()` в Workers не может напрямую обратиться к сайтам, размещённым на Cloudflare; для них используйте прокси (или обычный `fetch()`). |
| `proxyTls` | как у `tls` | Настройки TLS для соединения с прокси `https://`. |

## 🧭 Поведение по сравнению с `fetch()`

tunfetch создан так, чтобы вести себя как `fetch()` в Workers. Их поведение напрямую сравнивалось в workerd.

**Работает так же**

* **Входные данные:** строки, `URL`, `Request`, все формы заголовков.
* **Тела:** строки, `ArrayBuffer`, типизированные массивы, `Blob`, `FormData`, `URLSearchParams`, потоки. Потоки отправляются по мере чтения, поэтому большие данные не обязаны помещаться в память.
* **Перенаправления:** `follow` и `manual`, правила для метода и тела при 301/302/303/307/308, удаление `Authorization` при переходе на другой origin, `response.url` и `response.redirected`.
* **Ответы:** потоковые тела, `HEAD`/204/304, повторяющиеся `Set-Cookie`, декодирование `gzip` и `br` (`deflate` передаётся как есть, как и в Workers).
* **Ошибки:** поддержка `AbortSignal` и `TypeError` при сетевых сбоях.

**Различия**

|  | tunfetch (с `proxy` или `tls`) |
| --- | --- |
| Версия HTTP | Только HTTP/1.1. |
| Переиспользование соединений | Только в пределах одного входящего запроса. Workers не позволяют одному запросу использовать соединения другого. |
| `redirect: "error"` | Работает по спецификации Fetch. Встроенный `fetch()` в Workers отклоняет в этом режиме любой запрос. |
| Потоковое тело, которое прервалось при отправке | Завершается с `TypeError`. Workers отправляют то, что успели прочитать, как полное тело. |
| Потоковое тело при перенаправлении | 301/302/307/308 завершаются с `TypeError`, как и в Workers (поток нельзя отправить дважды). 303 превращается в `GET`. |
| Потоки известной длины (`FixedLengthStream`, `blob.stream()`) | Отправляются частями (chunked), а не с `Content-Length`. |
| Прокси отказывает в туннеле (например, `407`) | Завершается с `TypeError`. Для адресов `http://` через HTTP-прокси возвращается ответ самого прокси. |
| Параметры `cf` и кеш Cloudflare | Не действуют для запросов через прокси. |
| Имя хоста не в ASCII в `Location` при перенаправлении | Отклоняется. |

**Расход CPU.** TLS выполняется в WebAssembly, а не в среде выполнения, поэтому запросы через прокси тратят больше времени CPU, чем встроенный `fetch()`. Измерено в Cloudflare с настоящим прокси:

| Запрос через прокси | Время CPU |
| --- | --- |
| Встроенный `fetch()`, для сравнения | ≈ 3 ms |
| Обычный HTTP | ≈ 25 ms |
| HTTPS | 15–100 мс (всего ≈ 3 мс, если удаётся возобновить сохранённую TLS-сессию) |
| Загрузка 5 МБ по HTTPS | 230–340 ms |

Это спокойно укладывается в платный тариф Workers, но для большинства HTTPS-запросов превышает предел бесплатного тарифа в 10 мс.

## ⚙️ Как это работает

Workers могут открывать обычные TCP-соединения (`cloudflare:sockets`), но TLS среды выполнения нельзя использовать внутри туннеля прокси. Поэтому `tunfetch` компилирует в WebAssembly полноценный клиент: рукопожатие SOCKS5 / HTTP `CONNECT`, TLS на [rustls](https://github.com/rustls/rustls) с корневыми сертификатами Mozilla ([webpki-roots](https://github.com/rustls/webpki-roots)) и HTTP/1.1 на [hyper](https://hyper.rs/). Тонкая обёртка на JavaScript приводит аргументы к единому виду через стандартный класс `Request` и создаёт стандартный `Response` с потоковым телом.

## 📄 Лицензия

[MIT](../LICENSE)
