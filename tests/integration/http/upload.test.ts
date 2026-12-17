import { describe, it, expect } from "vitest";
import { MODES, CORE_MODES } from "../support/modes";
import { sha256, type EchoedRequest } from "../support/parity";

// Streamed uploads (ReadableStream request bodies), end to end through every
// mode, against the echo server (httpbin refuses chunked request bodies).
const enc = new TextEncoder();

/** A deterministic byte pattern, generated chunk by chunk on demand. */
function generated(totalBytes: number, chunkSize = 64 * 1024) {
  let sent = 0;
  let pulls = 0;
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (sent >= totalBytes) return controller.close();
      const n = Math.min(chunkSize, totalBytes - sent);
      const chunk = new Uint8Array(n);
      for (let i = 0; i < n; i++) chunk[i] = (sent + i) % 251;
      sent += n;
      pulls++;
      controller.enqueue(chunk);
    },
  });
  return { stream, pulls: () => pulls };
}

function expectedDigest(totalBytes: number) {
  const all = new Uint8Array(totalBytes);
  for (let i = 0; i < totalBytes; i++) all[i] = i % 251;
  return sha256(all);
}

describe.each(MODES)("$name", (mode) => {
  const ECHO = mode.echoBase;

  it("streams an 8 MB upload generated chunk by chunk", async () => {
    const size = 8 * 1024 * 1024;
    const source = generated(size);
    const res = await mode.fetch(`${ECHO}/echo`, { method: "PUT", body: source.stream });
    expect(res.status).toBe(200);
    const echoed = (await res.json()) as EchoedRequest;
    expect(echoed.size).toBe(size);
    expect(echoed.sha256).toBe(await expectedDigest(size));
    expect(echoed.framing).toBe("chunked");
    expect(source.pulls()).toBe(size / (64 * 1024));
  });

  it("delivers a small streamed body intact", async () => {
    const parts = ["chunk-one-", "chunk-two-", "chunk-three"];
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        for (const p of parts) c.enqueue(enc.encode(p));
        c.close();
      },
    });
    const res = await mode.fetch(`${ECHO}/echo`, { method: "POST", body });
    const echoed = (await res.json()) as EchoedRequest;
    expect(echoed.size).toBe(31);
    expect(echoed.sha256).toBe(await sha256(enc.encode(parts.join(""))));
  });

  it("a streamed upload can be followed by more requests", async () => {
    for (let i = 0; i < 3; i++) {
      const res = await mode.fetch(`${ECHO}/echo`, { method: "POST", body: generated(100_000, 7_000).stream });
      expect(((await res.json()) as EchoedRequest).size).toBe(100_000);
    }
  });
});

// Behaviour of the Rust core only: native fetch (the `direct` mode) does not
// cancel the source on abort, and treats an erroring source as the end of the
// body (the server receives a truncated but complete-looking request).
describe.each(CORE_MODES)("$name", (mode) => {
  const ECHO = mode.echoBase;

  it("aborting during the upload rejects with the reason and cancels the source", async () => {
    let cancelReason: unknown = "not cancelled";
    const body = new ReadableStream<Uint8Array>({
      start: (c) => c.enqueue(enc.encode("first chunk")),
      pull: () => new Promise(() => {}),
      cancel: (reason) => {
        cancelReason = reason;
      },
    });
    const controller = new AbortController();
    const reason = new Error("stop the upload");
    setTimeout(() => controller.abort(reason), 200);
    const start = Date.now();
    const err = await mode.fetch(`${ECHO}/echo`, { method: "POST", body, signal: controller.signal }).catch((e) => e);
    expect(err).toBe(reason);
    expect(Date.now() - start).toBeLessThan(2000);
    for (let i = 0; i < 20 && cancelReason === "not cancelled"; i++) await new Promise((r) => setTimeout(r, 10));
    expect(cancelReason).toBe(reason);
  });

  it("an erroring source rejects with a TypeError", async () => {
    let pulls = 0;
    const body = new ReadableStream<Uint8Array>({
      pull(c) {
        if (++pulls < 3) return c.enqueue(enc.encode("data "));
        c.error(new RangeError("source failed"));
      },
    });
    const err = await mode.fetch(`${ECHO}/echo`, { method: "POST", body }).catch((e) => e);
    expect(err).toBeInstanceOf(TypeError);
    expect(err.message).toContain("source failed");
  });

  it("a forwarded body longer than its Content-Length rejects", async () => {
    // A Request input whose runtime stream does not match Content-Length.
    const req = new Request(`${ECHO}/echo`, { method: "POST", body: "twelve bytes", headers: { "Content-Length": "5" } });
    const err = await mode.fetch(req).catch((e) => e);
    expect(err).toBeInstanceOf(TypeError);
  });
});
