# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> Esto es una traducción. Si hay diferencias, vale el [README en inglés](../README.md).

⚡ Sustituto directo de `fetch()` para [Cloudflare Workers](https://workers.cloudflare.com/) compatible con proxies SOCKS5, HTTP y HTTPS, hecho con Rust y WASM 🦀

El `fetch()` integrado de Workers no puede usar un proxy. `tunfetch` recibe los mismos argumentos y devuelve una `Response` estándar. Además, acepta la opción `proxy` y opciones `tls` para CA propias.

**[Sitio web](https://oxcl.github.io/tunfetch/es/)** · **[Ejemplos](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 Instalación

```sh
npm install tunfetch-wasm
```

## 🚀 Uso

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // Funciona todo lo que le pasarías a fetch(): string/URL/Request, cabeceras, cualquier tipo de cuerpo, modos de redirección, AbortSignal, ...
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

Sin `proxy` (y sin `tls`), `tunfetch` simplemente llama al `fetch()` nativo, así que puedes usarlo en todas partes sin condiciones.

Igual que `fetch()`, no tiene un tiempo límite integrado. Pasa una señal, por ejemplo `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`.

Más [ejemplos](https://github.com/oxcl/tunfetch/tree/main/examples) listos para ejecutar: una pasarela en streaming, proxies de respaldo, autoridades de certificación propias y scraping con `HTMLRewriter`.

### 🔌 Esquemas de proxy admitidos

| Esquema | Ejemplo | Puerto por defecto | Notas |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | usuario/contraseña o sin autenticación; los nombres de host siempre los resuelve el proxy (por eso ambos esquemas se comportan igual) |
| `http` | `http://user:pass@host:8080` | 80 | túnel `CONNECT` para destinos `https://`, peticiones en forma absoluta para destinos `http://` |
| `https` | `https://user:pass@host:443` | 443 | como `http`, pero la conexión con el proxy va cifrada con TLS |

Los esquemas no distinguen mayúsculas de minúsculas. Codifica con porcentajes el usuario y la contraseña (por ejemplo, con `encodeURIComponent`). Los destinos `http://` y `https://` funcionan con todos los tipos de proxy. Las credenciales del proxy nunca aparecen en los mensajes de error.

### ⚙️ Opciones

`tunfetch(input, init)` acepta todos los campos estándar de `RequestInit`, además de:

| Opción | Tipo | Descripción |
| --- | --- | --- |
| `proxy` | `string` | URL del proxy (ver arriba). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | Ajustes TLS para destinos `https://`: certificados de CA de confianza adicionales (PEM, sumados a las raíces de Mozilla incluidas) o desactivar la verificación. Usar `tls` sin `proxy` abre una conexión directa con el TLS propio de tunfetch. El `connect()` de Workers no puede llegar directamente a sitios alojados en Cloudflare; para esos, usa un proxy (o `fetch()` normal). |
| `proxyTls` | igual que `tls` | Ajustes TLS para la conexión con un proxy `https://`. |

## 🧭 Comportamiento comparado con `fetch()`

tunfetch está hecho para actuar como el `fetch()` de Workers, y ambos se compararon lado a lado en workerd.

**Funciona igual**

* **Entradas:** cadenas, `URL`, `Request` y todas las formas de cabeceras.
* **Cuerpos:** cadenas, `ArrayBuffer`, typed arrays, `Blob`, `FormData`, `URLSearchParams` y streams. Los streams se suben a medida que se leen, así que las subidas grandes nunca tienen que caber en memoria.
* **Redirecciones:** `follow` y `manual`, las reglas de método y cuerpo de 301/302/303/307/308, eliminación de `Authorization` al cambiar de origen, `response.url` y `response.redirected`.
* **Respuestas:** cuerpos en streaming, `HEAD`/204/304, `Set-Cookie` repetido, decodificación de `gzip` y `br` (`deflate` se entrega tal cual, como en Workers).
* **Errores:** compatibilidad con `AbortSignal` y un `TypeError` para los fallos de red.

**Diferencias**

|  | tunfetch (con `proxy` o `tls`) |
| --- | --- |
| Versión de HTTP | Solo HTTP/1.1. |
| Reutilización de conexiones | Solo dentro de una petición entrante. Workers no permite que una petición use las conexiones de otra. |
| `redirect: "error"` | Funciona como dice la especificación de Fetch. El `fetch()` de Workers rechaza todas las peticiones en este modo. |
| Cuerpo en stream que falla a mitad de la subida | Falla con un `TypeError`. Workers envía lo que tenía como si estuviera completo. |
| Cuerpo en stream en una redirección | 301/302/307/308 fallan con un `TypeError` (el stream no se puede enviar dos veces), como en Workers. 303 pasa a ser un `GET`. |
| Streams de longitud conocida (`FixedLengthStream`, `blob.stream()`) | Se envían por fragmentos, no con `Content-Length`. |
| El proxy rechaza el túnel (p. ej. `407`) | Falla con un `TypeError`. Para destinos `http://` a través de un proxy HTTP, se devuelve la respuesta del proxy. |
| Opciones `cf` y la caché de Cloudflare | No se aplican a las peticiones que pasan por un proxy. |
| Nombre de host no ASCII en el `Location` de una redirección | Se rechaza. |

**Coste de CPU.** TLS se ejecuta en WebAssembly y no en el entorno de ejecución, así que las peticiones por proxy usan más tiempo de CPU que el `fetch()` nativo. Medido en Cloudflare con un proxy real:

| Petición a través de un proxy | Tiempo de CPU |
| --- | --- |
| `fetch()` nativo, como comparación | ≈ 3 ms |
| HTTP simple | ≈ 25 ms |
| HTTPS | 15–100 ms (apenas ≈ 3 ms cuando se puede reanudar una sesión TLS en caché) |
| Descarga HTTPS de 5 MB | 230–340 ms |

Cabe sin problemas en el plan de pago de Workers, pero en la mayoría de las peticiones HTTPS supera el límite de 10 ms del plan gratuito.

## ⚙️ Cómo funciona

Los Workers pueden abrir conexiones TCP (`cloudflare:sockets`), pero el TLS del entorno de ejecución no se puede usar dentro del túnel de un proxy. Por eso `tunfetch` compila a WebAssembly un cliente completo: la negociación SOCKS5 / HTTP `CONNECT`, TLS con [rustls](https://github.com/rustls/rustls) y las raíces de Mozilla ([webpki-roots](https://github.com/rustls/webpki-roots)), y HTTP/1.1 con [hyper](https://hyper.rs/). Una capa fina de JavaScript normaliza los argumentos con la clase estándar `Request` y construye una `Response` estándar con el cuerpo en streaming.

## 📄 Licencia

[MIT](../LICENSE)
