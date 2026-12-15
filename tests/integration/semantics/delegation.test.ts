import { describe, it, expect } from "vitest";
import { HTTPBIN, rejection, tunfetch } from "./helpers";

describe("native fetch delegation (no proxy, no tls)", () => {
  it("uses native fetch: redirect 'error' is rejected exactly like fetch()", async () => {
    const n = await rejection(fetch(`${HTTPBIN}/get`, { redirect: "error" } as any));
    const t = await rejection(tunfetch(`${HTTPBIN}/get`, { redirect: "error" } as any));
    expect(t.constructor).toBe(n.constructor);
    expect(t.message).toBe(n.message);
  });

  it("works without init, with empty proxy, and strips proxyTls", async () => {
    for (const init of [undefined, { proxy: "" }, { proxy: undefined }, { proxyTls: { rejectUnauthorized: false } }]) {
      const res = await tunfetch(`${HTTPBIN}/get?x=1`, init as any);
      expect(res.status).toBe(200);
      expect((await res.json()).args).toEqual({ x: "1" });
    }
  });

  it("passes init through", async () => {
    const res = await tunfetch(`${HTTPBIN}/post`, { method: "POST", body: "hi", headers: { "X-A": "1" } });
    const data = await res.json();
    expect(data.data).toBe("hi");
    expect(data.headers["X-A"]).toBe("1");
  });

  it("rejects a non-string proxy with TypeError", async () => {
    const err = await rejection(tunfetch(`${HTTPBIN}/get`, { proxy: 42 } as any));
    expect(err).toBeInstanceOf(TypeError);
  });
});
