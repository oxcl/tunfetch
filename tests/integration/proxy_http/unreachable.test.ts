import { describe, it, expect, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";

const HTTPBIN_URL = inject("httpbinUrl");
const HTTPSBIN_URL = inject("httpsbinUrl");
const CA = inject("testCaPem");

describe("HTTP proxy - unreachable", () => {
  it("rejects with TypeError when proxy connection is refused", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, {
        proxy: "http://localhost:19999",
      })
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when proxy connection is refused (https target)", async () => {
    await expect(
      tunfetch(`${HTTPSBIN_URL}/get`, {
        proxy: "http://localhost:19999",
        tls: { ca: CA },
      })
    ).rejects.toThrow(TypeError);
  });

  it("rejects when proxy is unreachable", async () => {
    // 10.255.255.1 is unroutable: fails fast or times out depending on the host
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, {
        proxy: "http://10.255.255.1:3128",
        signal: AbortSignal.timeout(5000),
      })
    ).rejects.toThrow();
  });

  it("rejects with TypeError for an unsupported proxy scheme", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: "ftp://localhost:3128" }),
    ).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError for an invalid proxy URL", async () => {
    await expect(
      tunfetch(`${HTTPBIN_URL}/get`, { proxy: "not a url" }),
    ).rejects.toThrow(TypeError);
  });
});
