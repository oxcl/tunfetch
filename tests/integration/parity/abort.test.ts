import { expect } from "vitest";
import { parityCase, runParity, describeError } from "../support/parity";

// AbortSignal handling. Rejections are compared by error name/class.
runParity([
  parityCase(
    "pre-aborted signal rejects with AbortError",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/get`, { signal: AbortSignal.abort() });
      return res.status;
    },
    { native: (o) => expect(o.rejected?.name).toBe("AbortError") },
  ),

  parityCase("pre-aborted signal with a custom reason rejects with that reason", async ({ fetch, base }) => {
    const res = await fetch(`${base}/get`, { signal: AbortSignal.abort("custom reason") });
    return res.status;
  }),

  parityCase("pre-aborted signal with an Error reason", async ({ fetch, base }) => {
    const reason = new RangeError("why");
    try {
      await fetch(`${base}/get`, { signal: AbortSignal.abort(reason) });
      return "resolved";
    } catch (e) {
      return { sameObject: e === reason, ...describeError(e) };
    }
  }),

  parityCase(
    "abort while waiting for the response",
    async ({ fetch, base }) => {
      const controller = new AbortController();
      const start = Date.now();
      setTimeout(() => controller.abort(), 300);
      try {
        await fetch(`${base}/delay/3`, { signal: controller.signal });
        return "resolved";
      } catch (e) {
        return { ...describeError(e), early: Date.now() - start < 2500 };
      }
    },
    { native: (o) => expect(o.value).toMatchObject({ name: "AbortError", early: true }) },
  ),

  parityCase("AbortSignal.timeout() rejects", async ({ fetch, base }) => {
    const start = Date.now();
    try {
      await fetch(`${base}/delay/3`, { signal: AbortSignal.timeout(300) });
      return "resolved";
    } catch (e) {
      return { ...describeError(e), early: Date.now() - start < 2500 };
    }
  }),

  parityCase("signal not aborted: request completes", async ({ fetch, base }) => {
    const controller = new AbortController();
    const res = await fetch(`${base}/get`, { signal: controller.signal });
    await res.arrayBuffer();
    controller.abort(); // after completion: no effect
    return res.status;
  }),

  parityCase("abort while reading the body", async ({ fetch, base }) => {
    const controller = new AbortController();
    const res = await fetch(`${base}/drip?numbytes=5&duration=3&delay=0`, { signal: controller.signal });
    const reader = res.body!.getReader();
    await reader.read(); // first byte arrives right away
    const start = Date.now();
    controller.abort();
    try {
      for (;;) {
        const { done } = await reader.read();
        if (done) return { completed: true };
      }
    } catch (e) {
      return { ...describeError(e), early: Date.now() - start < 2500 };
    }
  }),

  parityCase("signal of a Request input is honoured", async ({ fetch, base }) => {
    const req = new Request(`${base}/get`, { signal: AbortSignal.abort() });
    const res = await fetch(req);
    return res.status;
  }),
]);
