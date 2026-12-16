import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";
import { CREDENTIALS, withCredentials } from "../config";

// gost speaking HTTP proxy over TLS; its certificate is signed by the test CA.
const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");
const PROXY_URL = inject("httpsProxyAuth"); // https://localhost:3131
const { user, pass } = CREDENTIALS.httpsProxy;
const AUTHED_PROXY = withCredentials(PROXY_URL, user, pass);

describe("HTTPS proxy - basic auth", () => {
  it("http target (absolute-form over TLS) with valid credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
      proxyTls: { ca: CA },
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPBIN_URL}/get`);
  });

  it("https target (TLS inside TLS) with valid credentials", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
      proxyTls: { ca: CA },
      tls: { ca: CA },
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPSBIN_URL}/get`);
  });

  it("POST body survives TLS-in-TLS", async () => {
    const body = "x".repeat(100_000);
    const res = await tunfetch(`${HTTPSBIN_URL}/post`, {
      method: "POST",
      body,
      proxy: AUTHED_PROXY,
      proxyTls: { ca: CA },
      tls: { ca: CA },
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.data).toBe(body);
  });

  it("http target: 407 response without credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL,
      proxyTls: { ca: CA },
    });
    expect(res.status).toBe(407);
    await res.body?.cancel();
  });

  it("http target: 407 response with wrong credentials", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: withCredentials(PROXY_URL, user, "wrong"),
      proxyTls: { ca: CA },
    });
    expect(res.status).toBe(407);
    await res.body?.cancel();
  });

  it("https target: rejects with TypeError when CONNECT gets 407", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, {
        proxy: withCredentials(PROXY_URL, user, "wrong"),
        proxyTls: { ca: CA },
        tls: { ca: CA },
      }),
    ).rejects.toThrow(TypeError);
  });

  it("does not leak Proxy-Authorization to the target", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/headers`, {
      proxy: AUTHED_PROXY,
      proxyTls: { ca: CA },
    });
    const data = await res.json();
    expect(data.headers["Proxy-Authorization"]).toBeUndefined();
  });
});
