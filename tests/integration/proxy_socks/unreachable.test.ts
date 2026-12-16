import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");

describe("SOCKS5 proxy - unreachable", () => {
  it("rejects with TypeError when the proxy connection is refused", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: "socks5://localhost:19998" }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when the proxy connection is refused (https target)", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, { proxy: "socks5://localhost:19998", tls: { ca: CA } }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects when the proxy is unroutable", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, {
        proxy: "socks5://10.255.255.1:1080",
        signal: AbortSignal.timeout(5000),
      }),
    ).rejects.toThrow();
  });
});
