import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";
import { CREDENTIALS, withCredentials } from "../config";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");
const PROXY_URL = inject("httpProxyBasicAuth"); // http://localhost:3129
const { user, pass } = CREDENTIALS.squid;
const AUTHED_PROXY = withCredentials(PROXY_URL, user, pass);
const WRONG_PROXY = withCredentials(PROXY_URL, "wrong", "creds");

describe("HTTP proxy - basic auth", () => {
  it("succeeds with valid preemptive credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
    });
    expect(res.status).toBe(200);
  });

  it("does not leak Proxy-Authorization to the target", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/headers`, {
      proxy: AUTHED_PROXY,
    });
    const data = await res.json();
    expect(data.headers["Proxy-Authorization"]).toBeUndefined();
  });

  // http target: the proxy's 407 is the response (absolute-form request)
  it("returns 407 with no credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL,
    });
    expect(res.status).toBe(407);
  });

  it("returns 407 with invalid credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: WRONG_PROXY,
    });
    expect(res.status).toBe(407);
  });

  it("succeeds after retry with correct credentials", async () => {
    // First request without auth → 407
    const first = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL,
    });
    expect(first.status).toBe(407);

    // Second request with auth → 200
    const second = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
    });
    expect(second.status).toBe(200);
  });

  it("percent-encoded credentials are decoded", async () => {
    // "testuser" with an encoded 't' must authenticate the same
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL.replace("http://", `http://%74estuser:${pass}@`),
    });
    expect(res.status).toBe(200);
  });

  it("https target through CONNECT with credentials", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
      tls: { ca: CA },
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPSBIN_URL}/get`);
  });

  // https target: a refused CONNECT is not a response from the target, so it
  // is a network error (like undici's ProxyAgent / curl's CONNECT failure).
  it("https target rejects with TypeError when CONNECT gets 407 (no credentials)", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: PROXY_URL, tls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });

  it("https target rejects with TypeError when CONNECT gets 407 (wrong credentials)", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: WRONG_PROXY, tls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });
});
