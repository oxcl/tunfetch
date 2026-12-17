import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";
import { CREDENTIALS, withCredentials } from "../config";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");
const PROXY_URL = inject("socks5ProxyAuth"); // socks5://localhost:1081
const { user, pass } = CREDENTIALS.socks5;

describe("SOCKS5 proxy - username/password auth", () => {
  it("succeeds with valid credentials (http target)", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/get`, {
      proxy: withCredentials(PROXY_URL, user, pass),
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPBIN_URL}/get`);
  });

  it("succeeds with valid credentials (https target)", async () => {
    const res = await tunfetch(`${HTTPSBIN_URL}/get`, {
      proxy: withCredentials(PROXY_URL, user, pass),
      tls: { ca: CA },
    });
    expect(res.status).toBe(200);
  });

  it("accepts the socks5h:// alias (and any scheme case)", async () => {
    for (const scheme of ["socks5h", "SOCKS5H", "Socks5"]) {
      const proxy = withCredentials(PROXY_URL, user, pass).replace(/^socks5:/, `${scheme}:`);
      const res = await tunfetch(`${HTTPSBIN_URL}/get`, { proxy, tls: { ca: CA } });
      expect(res.status).toBe(200);
    }
  });

  it("rejects with TypeError on a wrong password", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: withCredentials(PROXY_URL, user, "wrong") }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError on an unknown user", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: withCredentials(PROXY_URL, "nobody", pass) }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when no credentials are given", async () => {
    await expect(tunfetch(`${HTTPBIN_URL}/get`, { proxy: PROXY_URL })).rejects.toThrow(TypeError);
  });

  it("does not send the proxy credentials to the target", async () => {
    const res = await tunfetch(`${HTTPBIN_URL}/headers`, {
      proxy: withCredentials(PROXY_URL, user, pass),
    });
    const data = await res.json();
    expect(data.headers.Authorization).toBeUndefined();
    expect(data.headers["Proxy-Authorization"]).toBeUndefined();
  });
});
