import { describe, it, expect } from "vitest";
import { MODES } from "../support/modes";
import { tunfetch } from "../support/tunfetch";

// ---------------------------------------------------------------------------
// 1. tunfetch & basic contract
// ---------------------------------------------------------------------------
describe("tunfetch exports", () => {
  it("exports tunfetch as a function", () => {
    expect(typeof tunfetch).toBe("function");
  });
});

describe.each(MODES)("$name", (mode) => {
  const BASE = mode.base;

  it("tunfetch returns a Promise", () => {
    const result = mode.fetch(`${BASE}/get`);
    expect(result).toBeInstanceOf(Promise);
    // Clean up – we don't care about the result here
    result.then((r) => r.body?.cancel(), () => {});
  });

  // ---------------------------------------------------------------------------
  // 2. HTTPBIN sanity check (proves the container is alive)
  // ---------------------------------------------------------------------------
  describe("httpbin sanity", () => {
    it("tunfetch can reach httpbin /get", async () => {
      const res = await mode.fetch(`${BASE}/get`);
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data).toBeDefined();
    });
  });

  // ---------------------------------------------------------------------------
  // 3. tunfetch – basic GET
  // ---------------------------------------------------------------------------
  describe("tunfetch GET", () => {
    it("performs a basic GET and returns a Response", async () => {
      const res = await mode.fetch(`${BASE}/get`);
      expect(res).toBeInstanceOf(Response);
      expect(res.status).toBe(200);
      expect(res.ok).toBe(true);
      await res.body?.cancel();
    });

    it("response body contains the url field from httpbin", async () => {
      const res = await mode.fetch(`${BASE}/get`);
      const data = await res.json();
      expect(data.url).toBe(`${BASE}/get`);
    });

    it("response.url is the requested URL", async () => {
      const res = await mode.fetch(`${BASE}/get`);
      expect(res.url).toBe(`${BASE}/get`);
      expect(res.redirected).toBe(false);
      await res.body?.cancel();
    });
  });

  // ---------------------------------------------------------------------------
  // 4. tunfetch – error handling
  // ---------------------------------------------------------------------------
  describe("tunfetch error handling", () => {
    it("rejects on invalid URL", async () => {
      await expect(mode.fetch("not-a-valid-url")).rejects.toThrow(TypeError);
    });

    it("rejects when signal is aborted", async () => {
      const controller = new AbortController();
      setTimeout(() => controller.abort(), 1);
      await expect(
        mode.fetch(`${BASE}/delay/5`, { signal: controller.signal })
      ).rejects.toThrow();
    });
  });
});
