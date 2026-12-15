import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../../../crates/tunfetch/pkg/tunfetch";

// httpbin's TLS port uses a self-signed certificate.
const HTTPSBIN_URL = inject("httpsbinUrl");
const HTTPBIN_URL = inject("httpbinUrl");
const PROXY_OPEN = inject("httpProxyOpen");
const PROXY_AUTH = inject("httpProxyBasicAuth");
const PROXY_RESTRICTED = inject("httpProxyRestricted");

const INSECURE = { rejectUnauthorized: false };

function withCreds(proxyUrl: string, user: string, pass: string): string {
  const u = new URL(proxyUrl);
  u.username = user;
  u.password = pass;
  return u.toString();
}

describe("userland TLS (rustls)", () => {
  it("direct https with rejectUnauthorized: false", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get?x=1`, { tls: INSECURE });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.args).toEqual({ x: "1" });
  });

  it("direct https rejects an untrusted certificate by default", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { tls: {} }),
    ).rejects.toBeTruthy();
  });

  it("https through an http proxy (CONNECT + TLS)", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get`, {
      proxy: PROXY_OPEN,
      tls: INSECURE,
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toContain("/get");
  });

  it("https through an authenticating http proxy", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/bytes/1024`, {
      proxy: withCreds(PROXY_AUTH, "testuser", "testpass"),
      tls: INSECURE,
    });
    expect(res.status).toBe(200);
    expect((await res.arrayBuffer()).byteLength).toBe(1024);
  });

  it("https through an http proxy fails when the proxy refuses CONNECT", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: PROXY_AUTH, tls: INSECURE }),
    ).rejects.toBeTruthy();
  });
});

describe("plain http via http proxy uses absolute-form (no CONNECT)", () => {
  it("works through a proxy that only allows CONNECT to 443", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, { proxy: PROXY_RESTRICTED });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toContain("/get");
  });

  it("proxy 407 comes back as a normal response", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, { proxy: PROXY_AUTH });
    expect(res.status).toBe(407);
    await res.arrayBuffer();
  });

  it("credentials from the proxy URL are sent as Proxy-Authorization", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: withCreds(PROXY_AUTH, "testuser", "testpass"),
    });
    expect(res.status).toBe(200);
  });
});
