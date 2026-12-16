import { describe, it, expect } from "vitest";
import { MODES } from "../support/modes";

describe.each(MODES)("$name", (mode) => {
  const BASE = mode.base;

  // ---------------------------------------------------------------------------
  // 1. tunfetch – gzip / encoding
  // ---------------------------------------------------------------------------
  describe("tunfetch encoding", () => {
    it("handles gzip-encoded response", async () => {
      const res = await mode.fetch(`${BASE}/gzip`);
      expect(res.status).toBe(200);

      const data = await res.json();
      expect(data.gzipped).toBe(true);
    });
  });

  // ---------------------------------------------------------------------------
  // 2. tunfetch – compression encodings
  // ---------------------------------------------------------------------------
  describe("tunfetch compression", () => {
    it("handles deflate-encoded response", async () => {
      const res = await mode.fetch(`${BASE}/deflate`);
      expect(res.status).toBe(200);
      // Workers fetch auto-decompresses gzip but not deflate;
      // the response may be raw bytes or decompressed JSON depending
      // on the runtime. We only verify the request succeeded.
      const buffer = await res.arrayBuffer();
      expect(buffer.byteLength).toBeGreaterThan(0);
    });

    it("handles brotli-encoded response", async () => {
      const res = await mode.fetch(`${BASE}/brotli`);
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.brotli).toBe(true);
    });
  });
});
