import { describe, it, expect } from "vitest";
import { MODES } from "../support/modes";
import { sha256, squidForwards } from "../support/parity";

describe.each(MODES)("$name", (mode) => {
  const BASE = mode.base;

  // ---------------------------------------------------------------------------
  // 1. Output streaming – response body as ReadableStream
  // ---------------------------------------------------------------------------
  describe("output streaming (response body)", () => {
    it("can read response body incrementally via getReader()", async () => {
      const res = await mode.fetch(`${BASE}/stream-bytes/4096`);
      expect(res.status).toBe(200);
      expect(res.body).not.toBeNull();

      const reader = res.body!.getReader();
      const chunks: Uint8Array[] = [];
      let totalBytes = 0;

      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        totalBytes += value.length;
      }

      expect(totalBytes).toBe(4096);
      expect(chunks.length).toBeGreaterThan(0);
    });

    it("receives data in chunks (not a single monolithic read)", async () => {
      // 64 KB is more than one TLS record (16 KB), so even a TLS route that
      // coalesces small chunks must deliver several reads
      const res = await mode.fetch(`${BASE}/stream-bytes/65536?chunk_size=1024`);
      expect(res.status).toBe(200);

      const reader = res.body!.getReader();
      const chunkSizes: number[] = [];

      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        chunkSizes.push(value.length);
      }

      // With 64 KB we should get multiple chunks
      expect(chunkSizes.length).toBeGreaterThan(1);
    });

    it("streams data before full response is buffered", async () => {
      const res = await mode.fetch(`${BASE}/drip?numbytes=2048&duration=2&delay=0`);
      expect(res.status).toBe(200);

      const reader = res.body!.getReader();
      const firstChunk = await reader.read();

      // We should receive at least some data before the 2s duration completes
      expect(firstChunk.done).toBe(false);
      expect(firstChunk.value!.length).toBeGreaterThan(0);

      // Drain the rest
      while (true) {
        const { done } = await reader.read();
        if (done) break;
      }
    });
  });

  // ---------------------------------------------------------------------------
  // 2. Input streaming – request body as ReadableStream
  //
  // httpbin refuses chunked request bodies (501), so stream uploads go to the
  // echo server, which reports what it received. Large uploads, aborts and
  // erroring sources are covered in upload.test.ts.
  // ---------------------------------------------------------------------------
  describe("input streaming (request body)", () => {
    const ECHO = mode.echoBase;
    const enc = new TextEncoder();
    const streamOf = (parts: string[]) =>
      new ReadableStream<Uint8Array>({
        start(controller) {
          for (const p of parts) controller.enqueue(enc.encode(p));
          controller.close();
        },
      });

    it("sends a ReadableStream as request body", async () => {
      const payload = "hello from streaming input";
      const res = await mode.fetch(`${ECHO}/echo`, { method: "POST", body: streamOf([payload]) });
      expect(res.status).toBe(200);
      const data = (await res.json()) as any;
      expect(data.size).toBe(payload.length);
      // squid may re-frame a small body that arrives in one piece
      if (!squidForwards(mode)) expect(data.framing).toBe("chunked");
    });

    it("sends a multi-chunk stream that the server receives in full", async () => {
      const parts = ["chunk-one-", "chunk-two-", "chunk-three"];
      const res = await mode.fetch(`${ECHO}/echo`, { method: "POST", body: streamOf(parts) });
      expect(res.status).toBe(200);
      const data = (await res.json()) as any;
      expect(data.size).toBe(parts.join("").length);
      expect(data.sha256).toBe(await sha256(enc.encode(parts.join(""))));
    });

    it("sends a stream of many tiny chunks", async () => {
      const parts = Array.from({ length: 1000 }, () => "x");
      const res = await mode.fetch(`${ECHO}/echo`, { method: "POST", body: streamOf(parts) });
      expect(res.status).toBe(200);
      const data = (await res.json()) as any;
      expect(data.size).toBe(1000);
    });
  });
});
