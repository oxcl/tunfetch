import { describe, it, expect } from "vitest";
import { MODES } from "../support/modes";

describe.each(MODES)("$name", (mode) => {
  const BASE = mode.base;

  // ---------------------------------------------------------------------------
  // 1. tunfetch – /anything catch-all
  // ---------------------------------------------------------------------------
  describe("tunfetch /anything", () => {
    it("GET /anything echoes request data", async () => {
      const res = await mode.fetch(`${BASE}/anything`);
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.method).toBe("GET");
      expect(data.url).toContain("/anything");
    });

    it("POST /anything echoes body and method", async () => {
      const res = await mode.fetch(`${BASE}/anything/test-path`, {
        method: "POST",
        body: "anything-body",
      });
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.method).toBe("POST");
      expect(data.url).toContain("/anything/test-path");
      expect(data.data).toBe("anything-body");
    });

    it("PUT /anything works", async () => {
      const res = await mode.fetch(`${BASE}/anything`, {
        method: "PUT",
        body: "put-body",
      });
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.method).toBe("PUT");
    });

    it("DELETE /anything works", async () => {
      const res = await mode.fetch(`${BASE}/anything`, {
        method: "DELETE",
      });
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.method).toBe("DELETE");
    });

    it("PATCH /anything works", async () => {
      const res = await mode.fetch(`${BASE}/anything`, {
        method: "PATCH",
        body: "patch-body",
      });
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.method).toBe("PATCH");
    });
  });
});
