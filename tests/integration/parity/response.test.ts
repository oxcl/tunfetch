import { expect } from "vitest";
import { parityCase, runParity, responseProps, pickHeaders, sha256, drain } from "../support/parity";

// Response object properties and body consumption.
runParity([
  parityCase(
    "200 response properties",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/get`);
      await res.arrayBuffer();
      return responseProps(res);
    },
    { native: (o) => expect(o.value).toMatchObject({ status: 200, ok: true, url: "<base>/get", redirected: false }) },
  ),

  parityCase("status codes and statusText", async ({ fetch, base }) => {
    const out: unknown[] = [];
    for (const code of [201, 202, 400, 401, 403, 404, 418, 429, 500, 502, 503]) {
      const res = await fetch(`${base}/status/${code}`);
      out.push({ status: res.status, statusText: res.statusText, ok: res.ok, body: await res.text() });
    }
    return out;
  }),

  parityCase(
    "204 No Content has a null body",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/status/204`);
      return { status: res.status, bodyIsNull: res.body === null, text: await res.text() };
    },
  ),

  parityCase("304 Not Modified has no body", async ({ fetch, base }) => {
    const res = await fetch(`${base}/cache`, { headers: { "If-Modified-Since": "Thu, 01 Jan 2000 00:00:00 GMT" } });
    return { status: res.status, ok: res.ok, bodyIsNull: res.body === null, text: await res.text() };
  }),

  parityCase(
    "HEAD has no body but keeps headers",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/json`, { method: "HEAD" });
      return {
        status: res.status,
        bodyIsNull: res.body === null,
        text: await res.text(),
        ...pickHeaders(res, ["Content-Type", "Content-Length"]),
      };
    },
  ),

  parityCase("text(), json(), arrayBuffer(), blob(), bytes()", async ({ fetch, base }) => {
    const text = await (await fetch(`${base}/json`)).text();
    const json = await (await fetch(`${base}/json`)).json();
    const ab = await (await fetch(`${base}/json`)).arrayBuffer();
    const blob = await (await fetch(`${base}/json`)).blob();
    const res = await fetch(`${base}/json`);
    const bytes = typeof (res as any).bytes === "function" ? await (res as any).bytes() : null;
    if (!bytes) await res.body?.cancel();
    return {
      textLength: text.length,
      json,
      abIsArrayBuffer: ab instanceof ArrayBuffer,
      abLength: ab.byteLength,
      blobType: blob.type,
      blobSize: blob.size,
      bytesLength: bytes ? bytes.byteLength : null,
    };
  }),

  parityCase("json() on a non-JSON body rejects with SyntaxError", async ({ fetch, base }) => {
    const res = await fetch(`${base}/html`);
    try {
      await res.json();
      return "parsed";
    } catch (e) {
      return { name: (e as Error).name, isSyntaxError: e instanceof SyntaxError };
    }
  }),

  parityCase("bodyUsed and reading twice", async ({ fetch, base }) => {
    const res = await fetch(`${base}/get`);
    const before = res.bodyUsed;
    await res.text();
    const after = res.bodyUsed;
    let second: unknown;
    try {
      await res.text();
      second = "read again";
    } catch (e) {
      second = { name: (e as Error).name, isTypeError: e instanceof TypeError };
    }
    return { before, after, second };
  }),

  parityCase("clone() lets the body be read twice", async ({ fetch, base }) => {
    const res = await fetch(`${base}/json`);
    const copy = res.clone();
    const [a, b] = await Promise.all([res.text(), copy.text()]);
    return { same: a === b, length: a.length, cloneProps: responseProps(copy) };
  }),

  parityCase("binary body (seeded random bytes) is intact", async ({ fetch, base }) => {
    const res = await fetch(`${base}/bytes/4096?seed=1234`);
    const buf = await res.arrayBuffer();
    return { ...pickHeaders(res, ["Content-Type", "Content-Length"]), size: buf.byteLength, sha256: await sha256(buf) };
  }),

  parityCase("100 KB binary body (httpbin's max) is intact", async ({ fetch, base }) => {
    const res = await fetch(`${base}/bytes/102400?seed=99`);
    const buf = await res.arrayBuffer();
    return { size: buf.byteLength, sha256: await sha256(buf) };
  }),

  parityCase("chunked streamed body read with getReader()", async ({ fetch, base }) => {
    const res = await fetch(`${base}/stream-bytes/102400?seed=5&chunk_size=1000`);
    return { ...pickHeaders(res, ["Content-Type", "Transfer-Encoding", "Content-Length"]), ...(await drain(res)) };
  }),

  parityCase("newline-delimited JSON stream", async ({ fetch, base }) => {
    const res = await fetch(`${base}/stream/5`);
    const lines = (await res.text()).trim().split("\n").map((l) => JSON.parse(l).id);
    return lines;
  }),

  parityCase("slow (drip) body arrives complete", async ({ fetch, base }) => {
    const res = await fetch(`${base}/drip?numbytes=20&duration=1&delay=0&code=200`);
    return { status: res.status, text: await res.text() };
  }),

  parityCase("UTF-8 response decoded by text()", async ({ fetch, base }) => {
    const res = await fetch(`${base}/encoding/utf8`);
    const text = await res.text();
    return {
      contentType: res.headers.get("content-type"),
      length: text.length,
      sha256: await sha256(new TextEncoder().encode(text)),
      hasNonAscii: /[^\x00-\x7f]/.test(text),
    };
  }),

  parityCase("cancelling the body stream early", async ({ fetch, base }) => {
    const res = await fetch(`${base}/stream-bytes/102400?chunk_size=1024`);
    const reader = res.body!.getReader();
    const first = await reader.read();
    await reader.cancel();
    // a following request on the same route must still work
    const next = await fetch(`${base}/get`);
    await next.arrayBuffer();
    return { gotChunk: !first.done, nextStatus: next.status };
  }),

  parityCase("Response.redirected/url for a non-redirected request with query", async ({ fetch, base }) => {
    const res = await fetch(`${base}/get?a=1&b=%20`);
    await res.arrayBuffer();
    return { url: res.url, redirected: res.redirected };
  }),
]);
