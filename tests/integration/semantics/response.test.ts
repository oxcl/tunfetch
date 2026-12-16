// Response semantics, each expectation checked against native fetch().
import { describe, it, expect } from "vitest";
import { HTTPBIN, both, core } from "./helpers";
import { tunfetch } from "../../../crates/tunfetch/pkg/tunfetch";

describe("response head", () => {
  it("status and statusText from the reason phrase", async () => {
    // Direct through the Rust core (`tls: {}` forces the core path without a
    // proxy): a forwarding HTTP proxy such as squid rewrites the reason phrase
    // (e.g. "CREATED" -> "Created"), so it can't be compared to native here.
    for (const code of [200, 201, 404, 418, 500, 503]) {
      const url = `${HTTPBIN}/status/${code}`;
      const [c, n] = await Promise.all([tunfetch(url, { tls: {} } as any), fetch(url)]);
      expect(c.status).toBe(code);
      expect(c.statusText).toBe(n.statusText);
      expect(c.ok).toBe(n.ok);
      await Promise.all([c.arrayBuffer(), n.arrayBuffer()]);
    }
  });

  it("multiple Set-Cookie headers survive", async () => {
    const r = await both(() => `${HTTPBIN}/response-headers?Set-Cookie=a%3D1&Set-Cookie=b%3D2`);
    expect(r.core.headers.getSetCookie()).toEqual(["a=1", "b=2"]);
    expect(r.core.headers.getSetCookie()).toEqual(r.native.headers.getSetCookie());
  });

  it("repeated non-cookie headers are combined like fetch()", async () => {
    const r = await both(() => `${HTTPBIN}/response-headers?X-Multi=x&X-Multi=y`);
    expect(r.core.headers.get("x-multi")).toBe(r.native.headers.get("x-multi"));
    expect(r.core.headers.get("x-multi")).toBe("x, y");
  });

  it("url and redirected for a plain response", async () => {
    const r = await both(() => `${HTTPBIN}/get?a=1#frag`);
    expect(r.core.url).toBe(r.native.url);
    expect(r.core.url).toBe(`${HTTPBIN}/get?a=1`);
    expect(r.core.redirected).toBe(false);
  });

  it("is a real Response", async () => {
    const res = await core(`${HTTPBIN}/json`);
    expect(res).toBeInstanceOf(Response);
    expect(res.headers.get("content-type")).toBe("application/json");
    expect((await res.clone().json()).slideshow).toBeDefined();
  });
});

describe("null bodies", () => {
  it("204", async () => {
    const r = await both(() => `${HTTPBIN}/status/204`);
    expect(r.core.status).toBe(204);
    expect(r.core.body).toBeNull();
    expect(r.native.body).toBeNull();
  });

  it("304", async () => {
    const r = await both(() => `${HTTPBIN}/etag/abc`, () => ({ headers: { "If-None-Match": '"abc"' } }));
    expect(r.native.status).toBe(304);
    expect(r.core.status).toBe(304);
    expect(r.core.body).toBeNull();
  });

  it("HEAD", async () => {
    const res = await core(`${HTTPBIN}/bytes/100`, { method: "HEAD" });
    expect(res.status).toBe(200);
    expect(res.body).toBeNull();
  });
});

describe("automatic decompression (mirrors workerd)", () => {
  it("gzip is decoded, content-encoding kept", async () => {
    const r = await both(() => `${HTTPBIN}/gzip`);
    expect(r.core.headers.get("content-encoding")).toBe(r.native.headers.get("content-encoding"));
    expect(r.core.headers.get("content-encoding")).toBe("gzip");
    const [n, c] = await Promise.all([r.native.json(), r.core.json()]);
    expect(c.gzipped).toBe(true);
    expect(c.gzipped).toBe(n.gzipped);
  });

  it("brotli is decoded", async () => {
    const r = await both(() => `${HTTPBIN}/brotli`);
    const [n, c] = await Promise.all([r.native.json(), r.core.json()]);
    expect(c.brotli).toBe(true);
    expect(c.brotli).toBe(n.brotli);
  });

  it("deflate is passed through undecoded", async () => {
    const r = await both(() => `${HTTPBIN}/deflate`);
    expect(r.core.headers.get("content-encoding")).toBe("deflate");
    const inflate = (res: Response) =>
      new Response(res.body!.pipeThrough(new DecompressionStream("deflate"))).json();
    const [n, c] = await Promise.all([inflate(r.native), inflate(r.core)]);
    expect(n.deflated).toBe(true);
    expect(c.deflated).toBe(true);
  });

  it("no Accept-Encoding is added", async () => {
    const r = await both(() => `${HTTPBIN}/headers`);
    const [n, c] = await Promise.all([r.native.json(), r.core.json()]);
    expect(c.headers["Accept-Encoding"]).toBe(n.headers["Accept-Encoding"]);
  });
});

describe("streaming", () => {
  it("delivers chunks before the response completes", async () => {
    const res = await core(`${HTTPBIN}/drip?numbytes=4&duration=2&delay=0`);
    const reader = res.body!.getReader();
    const start = Date.now();
    const first = await reader.read();
    expect(first.done).toBe(false);
    expect(Date.now() - start).toBeLessThan(1500);
    let total = first.value!.length;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.length;
    }
    expect(total).toBe(4);
  });

  it("large body arrives intact", async () => {
    // httpbin caps /bytes at 100 KiB
    const r = await both(() => `${HTTPBIN}/bytes/102400?seed=7`);
    const [n, c] = await Promise.all([r.native.arrayBuffer(), r.core.arrayBuffer()]);
    expect(c.byteLength).toBe(102400);
    expect(new Uint8Array(c)).toEqual(new Uint8Array(n));
  });

  it("cancelling the body stream works and later requests still succeed", async () => {
    const res = await core(`${HTTPBIN}/drip?numbytes=10&duration=3&delay=0`);
    const reader = res.body!.getReader();
    await reader.read();
    await reader.cancel();
    const next = await core(`${HTTPBIN}/get`);
    expect(next.status).toBe(200);
  });
});

describe("errors", () => {
  it("unreachable proxy rejects with TypeError", async () => {
    let err: unknown;
    try {
      await core(`${HTTPBIN}/get`, { proxy: "http://127.0.0.1:1" });
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(TypeError);
  });

  it("non-http scheme rejects with fetch()'s TypeError message", async () => {
    let n: any, c: any;
    try { await fetch("ftp://example.com/"); } catch (e) { n = e; }
    try { await core("ftp://example.com/"); } catch (e) { c = e; }
    expect(c).toBeInstanceOf(TypeError);
    expect(c.message).toBe(n.message);
  });
});
