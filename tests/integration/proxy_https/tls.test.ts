import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";
import { CREDENTIALS, withCredentials } from "../config";

// Verification of the TLS connection to the proxy itself (proxyTls).
const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");
const PROXY_URL = inject("httpsProxyAuth"); // https://localhost:3131
const { user, pass } = CREDENTIALS.httpsProxy;
const AUTHED_PROXY = withCredentials(PROXY_URL, user, pass);
const AUTHED_PROXY_IP = AUTHED_PROXY.replace("localhost", "127.0.0.1");

describe("HTTPS proxy - proxy certificate verification", () => {
  it("rejects with TypeError when the proxy cert is not trusted (no proxyTls.ca)", async () => {
    await expect(tunfetch(`${HTTPBIN_URL}/get`, { proxy: AUTHED_PROXY })).rejects.toThrow(TypeError);
  });

  it("target tls.ca does not apply to the proxy connection", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: AUTHED_PROXY, tls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });

  it("proxyTls.rejectUnauthorized:false accepts the untrusted proxy cert", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
      proxyTls: { rejectUnauthorized: false },
    });
    expect(res.status).toBe(200);
  });

  it("proxyTls.ca accepts an array of PEMs", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY,
      proxyTls: { ca: [CA] },
    });
    expect(res.status).toBe(200);
  });

  it("proxy addressed by IP literal verifies against the IP SAN", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: AUTHED_PROXY_IP,
      proxyTls: { ca: CA },
    });
    expect(res.status).toBe(200);
  });

  it("proxyTls settings do not apply to the target", async () => {
    // proxy verification disabled, target verification still on (no tls.ca)
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, {
        proxy: AUTHED_PROXY,
        proxyTls: { rejectUnauthorized: false },
      }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when the https proxy is refused", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: "https://localhost:19997", proxyTls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when the proxy does not speak TLS", async () => {
    // squid on 3128 is a plain HTTP proxy
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, {
        proxy: inject("httpProxyOpen").replace("http://", "https://"),
        proxyTls: { ca: CA },
      }),
    ).rejects.toThrow(TypeError);
  });
});
