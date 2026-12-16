import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl"); // port 18443: CONNECT denied
const HTTPSBIN_443_URL = inject("httpsbin443Url"); // port 443: CONNECT allowed
const CA = inject("testCaPem");
const PROXY_URL = inject("httpProxyRestricted");

describe("HTTP proxy - restricted CONNECT (only port 443 allowed)", () => {
  it("HTTP target works (no CONNECT needed)", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: PROXY_URL,
    });
    expect(res.status).toBe(200);
  });

  it("CONNECT to port 443 is allowed", async () => {
    // httpbin's TLS port is also published on host port 443
    const res = await tunfetch(`${HTTPSBIN_443_URL}/get`, {
      proxy: PROXY_URL,
      tls: { ca: CA },
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe("https://localhost/get");
  });

  it("CONNECT to another port is denied and rejects with TypeError", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: PROXY_URL, tls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });
});
