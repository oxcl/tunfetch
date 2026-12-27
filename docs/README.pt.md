# tunfetch

[English](https://github.com/oxcl/tunfetch/blob/main/README.md) · [Deutsch](https://github.com/oxcl/tunfetch/blob/main/docs/README.de.md) · [Español](https://github.com/oxcl/tunfetch/blob/main/docs/README.es.md) · [Português](https://github.com/oxcl/tunfetch/blob/main/docs/README.pt.md) · [Русский](https://github.com/oxcl/tunfetch/blob/main/docs/README.ru.md) · [العربية](https://github.com/oxcl/tunfetch/blob/main/docs/README.ar.md) · [فارسی](https://github.com/oxcl/tunfetch/blob/main/docs/README.fa.md) · [简体中文](https://github.com/oxcl/tunfetch/blob/main/docs/README.zh.md) · [日本語](https://github.com/oxcl/tunfetch/blob/main/docs/README.ja.md) · [한국어](https://github.com/oxcl/tunfetch/blob/main/docs/README.ko.md)

> Esta é uma tradução. Se houver diferenças, vale o [README em inglês](../README.md).

⚡ Substituto direto do `fetch()` para [Cloudflare Workers](https://workers.cloudflare.com/) com suporte a proxies SOCKS5, HTTP e HTTPS, feito com Rust e WASM 🦀

O `fetch()` embutido do Workers não consegue usar um proxy. O `tunfetch` recebe os mesmos argumentos e retorna uma `Response` padrão. Ele também aceita a opção `proxy` e opções `tls` para CAs próprias.

**[Site](https://oxcl.github.io/tunfetch/pt/)** · **[Exemplos](https://github.com/oxcl/tunfetch/tree/main/examples)**

## 📦 Instalação

```sh
npm install tunfetch-wasm
```

## 🚀 Uso

```js
import { tunfetch } from "tunfetch-wasm"; // or: import tunfetch from "tunfetch-wasm";

export default {
  async fetch(request, env) {
    // Tudo o que você passaria ao fetch() funciona: string/URL/Request, cabeçalhos, qualquer tipo de corpo, modos de redirecionamento, AbortSignal, ...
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

Sem `proxy` (e sem `tls`), o `tunfetch` simplesmente chama o `fetch()` nativo, então você pode usá-lo em qualquer lugar, sem condições.

Assim como no `fetch()`, não há tempo limite embutido. Passe um sinal, por exemplo `tunfetch(url, { proxy, signal: AbortSignal.timeout(10_000) })`.

Mais [exemplos](https://github.com/oxcl/tunfetch/tree/main/examples) prontos para rodar: um gateway em streaming, proxies de reserva, autoridades certificadoras próprias e scraping com `HTMLRewriter`.

### 🔌 Esquemas de proxy suportados

| Esquema | Exemplo | Porta padrão | Observações |
| --- | --- | --- | --- |
| `socks5` / `socks5h` | `socks5://user:pass@host:1080` | 1080 | usuário/senha ou sem autenticação; os nomes de host são sempre resolvidos pelo proxy (por isso os dois esquemas se comportam da mesma forma) |
| `http` | `http://user:pass@host:8080` | 80 | túnel `CONNECT` para destinos `https://`, requisições em forma absoluta para destinos `http://` |
| `https` | `https://user:pass@host:443` | 443 | como `http`, mas a conexão com o proxy é criptografada com TLS |

Os esquemas não diferenciam maiúsculas de minúsculas. Use codificação percentual no usuário e na senha (por exemplo, com `encodeURIComponent`). Destinos `http://` e `https://` funcionam com todos os tipos de proxy. As credenciais do proxy nunca aparecem em mensagens de erro.

### ⚙️ Opções

`tunfetch(input, init)` aceita todos os campos padrão de `RequestInit`, além de:

| Opção | Tipo | Descrição |
| --- | --- | --- |
| `proxy` | `string` | URL do proxy (veja acima). |
| `tls` | `{ ca?: string \| string[], rejectUnauthorized?: boolean }` | Configurações de TLS para destinos `https://`: certificados de CA confiáveis adicionais (PEM, somados às raízes da Mozilla já incluídas) ou desativação da verificação. Usar `tls` sem `proxy` abre uma conexão direta pelo TLS do próprio tunfetch. O `connect()` do Workers não alcança diretamente sites hospedados na Cloudflare; para esses, use um proxy (ou o `fetch()` comum). |
| `proxyTls` | igual a `tls` | Configurações de TLS para a conexão com um proxy `https://`. |

## 🧭 Comportamento em comparação com o `fetch()`

O tunfetch foi feito para agir como o `fetch()` do Workers, e os dois foram comparados lado a lado no workerd.

**Funciona igual**

* **Entradas:** strings, `URL`, `Request` e todas as formas de cabeçalhos.
* **Corpos:** strings, `ArrayBuffer`, typed arrays, `Blob`, `FormData`, `URLSearchParams` e streams. Os streams são enviados à medida que são lidos, então uploads grandes nunca precisam caber na memória.
* **Redirecionamentos:** `follow` e `manual`, as regras de método e corpo de 301/302/303/307/308, remoção de `Authorization` ao mudar de origem, `response.url` e `response.redirected`.
* **Respostas:** corpos em streaming, `HEAD`/204/304, `Set-Cookie` repetido, decodificação de `gzip` e `br` (`deflate` é repassado como veio, como no Workers).
* **Erros:** suporte a `AbortSignal` e um `TypeError` para falhas de rede.

**Diferenças**

|  | tunfetch (com `proxy` ou `tls`) |
| --- | --- |
| Versão do HTTP | Somente HTTP/1.1. |
| Reutilização de conexões | Somente dentro de uma requisição recebida. O Workers não deixa uma requisição usar as conexões de outra. |
| `redirect: "error"` | Funciona como diz a especificação do Fetch. O `fetch()` do Workers rejeita todas as requisições nesse modo. |
| Corpo em stream que falha no meio do upload | Falha com um `TypeError`. O Workers envia o que tinha como se estivesse completo. |
| Corpo em stream em um redirecionamento | 301/302/307/308 falham com um `TypeError` (o stream não pode ser enviado duas vezes), como no Workers. 303 vira um `GET`. |
| Streams de tamanho conhecido (`FixedLengthStream`, `blob.stream()`) | São enviados em partes (chunked), não com `Content-Length`. |
| O proxy recusa o túnel (ex.: `407`) | Falha com um `TypeError`. Para destinos `http://` por um proxy HTTP, a resposta do proxy é retornada. |
| Opções `cf` e o cache da Cloudflare | Não se aplicam a requisições feitas por um proxy. |
| Nome de host não ASCII no `Location` de um redirecionamento | É rejeitado. |

**Custo de CPU.** O TLS roda em WebAssembly, e não no ambiente de execução, então requisições por proxy usam mais tempo de CPU do que o `fetch()` nativo. Medido na Cloudflare com um proxy real:

| Requisição por um proxy | Tempo de CPU |
| --- | --- |
| `fetch()` nativo, para comparação | ≈ 3 ms |
| HTTP simples | ≈ 25 ms |
| HTTPS | 15–100 ms (apenas ≈ 3 ms quando uma sessão TLS em cache pode ser retomada) |
| Download HTTPS de 5 MB | 230–340 ms |

Isso cabe com folga no plano pago do Workers, mas passa do limite de 10 ms do plano gratuito na maioria das requisições HTTPS.

## ⚙️ Como funciona

Os Workers podem abrir conexões TCP (`cloudflare:sockets`), mas o TLS do ambiente de execução não pode ser usado dentro do túnel de um proxy. Por isso o `tunfetch` compila um cliente completo para WebAssembly: a negociação SOCKS5 / HTTP `CONNECT`, TLS com [rustls](https://github.com/rustls/rustls) e as raízes da Mozilla ([webpki-roots](https://github.com/rustls/webpki-roots)), e HTTP/1.1 com [hyper](https://hyper.rs/). Uma camada fina de JavaScript normaliza os argumentos pela classe padrão `Request` e monta uma `Response` padrão com o corpo em streaming.

## 📄 Licença

[MIT](../LICENSE)
