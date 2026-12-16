import { describe, it, expect } from "vitest";
import { MODES } from "../support/modes";

describe.each(MODES)("$name", (mode) => {
  const BASE = mode.base;

  // ---------------------------------------------------------------------------
  // 1. tunfetch – redirect handling
  // ---------------------------------------------------------------------------
  describe("tunfetch redirects", () => {
    it("follows a single redirect", async () => {
      const res = await mode.fetch(`${BASE}/redirect/1`);
      // After following 1 redirect, we should land on /get with 200
      expect(res.status).toBe(200);
    });

    it("follows multiple redirects", async () => {
      const res = await mode.fetch(`${BASE}/redirect/3`);
      expect(res.status).toBe(200);
    });
  });

  // ---------------------------------------------------------------------------
  // 2. tunfetch – redirect-to (custom redirect target)
  // ---------------------------------------------------------------------------
  describe("tunfetch /redirect-to", () => {
    it("redirects to a specified URL", async () => {
      const res = await mode.fetch(
        `${BASE}/redirect-to?url=${BASE}/get`
      );
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.url).toContain("/get");
    });

    it("redirects with a custom status code", async () => {
      const res = await mode.fetch(
        `${BASE}/redirect-to?url=${BASE}/get&status_code=302`
      );
      expect(res.status).toBe(200);
    });

    it("supports relative redirect", async () => {
      const res = await mode.fetch(
        `${BASE}/relative-redirect/2`
      );
      expect(res.status).toBe(200);
    });

    it("supports absolute redirect", async () => {
      const res = await mode.fetch(
        `${BASE}/absolute-redirect/2`
      );
      expect(res.status).toBe(200);
    });
  });
});
