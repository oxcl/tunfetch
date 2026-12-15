import { describe, it, expect } from "vitest";
import { HTTPBIN, core, rejection } from "./helpers";

describe("AbortSignal (core path)", () => {
  it("pre-aborted signal rejects with signal.reason, like fetch()", async () => {
    const ac = new AbortController();
    ac.abort();
    const n = await rejection(fetch(`${HTTPBIN}/get`, { signal: ac.signal }));
    const c = await rejection(core(`${HTTPBIN}/get`, { signal: ac.signal }));
    expect(c).toBe(ac.signal.reason);
    expect(c.name).toBe(n.name);
  });

  it("custom abort reason is propagated", async () => {
    const ac = new AbortController();
    const reason = new Error("custom");
    ac.abort(reason);
    expect(await rejection(core(`${HTTPBIN}/get`, { signal: ac.signal }))).toBe(reason);
  });

  it("aborting mid-request rejects promptly", async () => {
    const ac = new AbortController();
    const start = Date.now();
    setTimeout(() => ac.abort(), 200);
    const err = await rejection(core(`${HTTPBIN}/delay/3`, { signal: ac.signal }));
    expect(err).toBe(ac.signal.reason);
    expect(err.name).toBe("AbortError");
    expect(Date.now() - start).toBeLessThan(2000);
  });

  it("Request.signal is honoured", async () => {
    const ac = new AbortController();
    ac.abort();
    const req = new Request(`${HTTPBIN}/get`, { signal: ac.signal });
    expect(await rejection(core(req))).toBe(ac.signal.reason);
  });

  it("aborting after the response errors the body, like fetch()", async () => {
    const ac = new AbortController();
    const res = await core(`${HTTPBIN}/drip?numbytes=10&duration=3&delay=0`, { signal: ac.signal });
    const reader = res.body!.getReader();
    await reader.read();
    ac.abort();
    const err = await rejection(
      (async () => {
        for (;;) {
          const { done } = await reader.read();
          if (done) return;
        }
      })(),
    );
    expect(err).toBe(ac.signal.reason);
  });
});
