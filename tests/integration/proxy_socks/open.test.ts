import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPBIN_ALT_URL = inject("httpbinAltUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");
const PROXY_URL = inject("socks5ProxyOpen"); // socks5://localhost:1080

describe("SOCKS5 proxy - no auth", () => {
  it("GET http target (domain name target)", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, { proxy: PROXY_URL });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPBIN_URL}/get`);
  });

  it("GET http target (IPv4 literal target)", async () => {
    const res = await tunfetch(`${HTTPBIN_ALT_URL}/get`, { proxy: PROXY_URL });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPBIN_ALT_URL}/get`);
  });

  it("POST with body", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/post`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ via: "socks" }),
      proxy: PROXY_URL,
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.json).toEqual({ via: "socks" });
  });

  it("GET https target with tls.ca", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get`, { proxy: PROXY_URL, tls: { ca: CA } });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPSBIN_URL}/get`);
  });

  it("credentials given to a no-auth proxy are not required (still works)", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL.replace("socks5://", "socks5://someone:secret@"),
    });
    expect(res.status).toBe(200);
  });

  it("rejects with TypeError when the target is unreachable through the proxy", async () => {
    await expect(
      tunfetch("http://localhost:19999/get", { proxy: PROXY_URL }),
    ).rejects.toThrow(TypeError);
  });
});
