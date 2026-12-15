// Fetch-spec redirect handling through the core, checked against native fetch().
import { describe, it, expect } from "vitest";
import { HTTPBIN, both, core, rejection } from "./helpers";

const CROSS = HTTPBIN.replace("localhost", "127.0.0.1");
const to = (url: string, status = 302) =>
  `${HTTPBIN}/redirect-to?url=${encodeURIComponent(url)}&status_code=${status}`;

async function echoed(res: Response) {
  const d = await res.json();
  return { method: d.method, data: d.data, ct: d.headers["Content-Type"], auth: d.headers["Authorization"], cookie: d.headers["Cookie"], keep: d.headers["X-Keep"] };
}

describe("follow", () => {
  it("relative redirects", async () => {
    const r = await both(() => `${HTTPBIN}/relative-redirect/3`);
    expect(r.core.status).toBe(200);
    expect(r.core.url).toBe(r.native.url);
    expect(r.core.url).toBe(`${HTTPBIN}/get`);
    expect(r.core.redirected).toBe(true);
    expect(r.native.redirected).toBe(true);
  });

  it("absolute redirects", async () => {
    const r = await both(() => `${HTTPBIN}/absolute-redirect/2`);
    expect(r.core.url).toBe(r.native.url);
    expect(r.core.redirected).toBe(true);
  });

  it("20 redirects are followed", async () => {
    const r = await both(() => `${HTTPBIN}/redirect/20`);
    expect(r.core.status).toBe(200);
    expect(r.core.url).toBe(r.native.url);
  });

  it("21 redirects fail with TypeError", async () => {
    const n = await rejection(fetch(`${HTTPBIN}/redirect/21`));
    const c = await rejection(core(`${HTTPBIN}/redirect/21`));
    expect(c).toBeInstanceOf(TypeError);
    expect(n).toBeInstanceOf(TypeError);
    expect(c.message).toMatch(/^Too many redirects\./);
  });

  it("302 POST becomes GET without body", async () => {
    const init = () => ({ method: "POST", body: "hello", headers: { "X-Keep": "1" } });
    const r = await both(() => to(`${HTTPBIN}/anything`, 302), init);
    const [n, c] = await Promise.all([echoed(r.native), echoed(r.core)]);
    expect(c.method).toBe("GET");
    expect(c.method).toBe(n.method);
    expect(c.data).toBe(n.data);
    expect(c.keep).toBe("1");
  });

  it("303 PUT becomes GET", async () => {
    const r = await both(() => to(`${HTTPBIN}/anything`, 303), () => ({ method: "PUT", body: "x" }));
    const [n, c] = await Promise.all([echoed(r.native), echoed(r.core)]);
    expect(c.method).toBe("GET");
    expect(c.method).toBe(n.method);
  });

  for (const status of [307, 308]) {
    it(`${status} preserves method and body`, async () => {
      const init = () => ({ method: "POST", body: "keep-me", headers: { "Content-Type": "text/plain" } });
      const r = await both(() => to(`${HTTPBIN}/anything`, status), init);
      const [n, c] = await Promise.all([echoed(r.native), echoed(r.core)]);
      expect(c).toEqual(n);
      expect(c.method).toBe("POST");
      expect(c.data).toBe("keep-me");
    });
  }

  it("cross-origin redirect drops Authorization but keeps Cookie", async () => {
    const init = () => ({ headers: { Authorization: "secret", Cookie: "c=1" } });
    const r = await both(() => to(`${CROSS}/anything`), init);
    const [n, c] = await Promise.all([echoed(r.native), echoed(r.core)]);
    expect(c.auth).toBeUndefined();
    expect(c.auth).toBe(n.auth);
    expect(c.cookie).toBe(n.cookie);
    expect(r.core.url).toBe(`${CROSS}/anything`);
  });

  it("same-origin redirect keeps Authorization", async () => {
    const r = await both(() => to(`${HTTPBIN}/anything`), () => ({ headers: { Authorization: "secret" } }));
    const [n, c] = await Promise.all([echoed(r.native), echoed(r.core)]);
    expect(c.auth).toBe("secret");
    expect(c.auth).toBe(n.auth);
  });

  it("non-http Location rejects with TypeError", async () => {
    const n = await rejection(fetch(to("ftp://example.com/")));
    const c = await rejection(core(to("ftp://example.com/")));
    expect(c).toBeInstanceOf(TypeError);
    expect(c.message).toBe(n.message);
  });
});

describe("manual", () => {
  it("returns the redirect response", async () => {
    const r = await both(() => `${HTTPBIN}/redirect/1`, () => ({ redirect: "manual" }));
    expect(r.core.status).toBe(r.native.status);
    expect(r.core.status).toBe(302);
    expect(r.core.headers.get("location")).toBe(r.native.headers.get("location"));
    expect(r.core.url).toBe(r.native.url);
    expect(r.core.redirected).toBe(false);
  });
});

describe("error (core only; workerd's fetch() does not support it)", () => {
  it("rejects on a redirect", async () => {
    const err = await rejection(core(`${HTTPBIN}/redirect/1`, { redirect: "error" }));
    expect(err).toBeInstanceOf(TypeError);
  });

  it("succeeds without a redirect", async () => {
    const res = await core(`${HTTPBIN}/get`, { redirect: "error" });
    expect(res.status).toBe(200);
  });
});
