/// <reference types="@cloudflare/vitest-pool-workers/types" />
import { expect } from "vitest";
import { SELF } from "cloudflare:test";
import { parityCase, runParity, framing, squidForwards, type Case, type Ctx } from "../support/parity";

// How request bodies go on the wire (Content-Length vs chunked) and when a
// streamed body can follow a redirect, observed on the echo server, which
// reports the framing it received. Buffered bodies are sent with a
// Content-Length, ReadableStream bodies with Transfer-Encoding: chunked (even
// with a user Content-Length header), a forwarded request keeps its
// Content-Length.
const enc = new TextEncoder();

function stream(parts: (string | Uint8Array)[]) {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const p of parts) controller.enqueue(typeof p === "string" ? enc.encode(p) : p);
      controller.close();
    },
  });
}

function post(ctx: Ctx, body: BodyInit | null, init: RequestInit = {}, path = "/echo") {
  return ctx.fetch(`${ctx.echoBase}${path}`, { method: "POST", body, ...init } as RequestInit).then(framing);
}

/** The options a mode adds, for the worker's /forward endpoint (null: native). */
function forwardOptions(ctx: Ctx) {
  return ctx.mode && ctx.mode.kind !== "direct" ? JSON.stringify(ctx.mode.options) : null;
}

/**
 * squid forwards absolute-form requests (http target through the plain HTTP
 * proxy) with framing of its own choosing: a small chunked body that arrives
 * in one piece may reach the origin with a Content-Length. Native fetch
 * through squid would see the same, so framing is masked in that mode.
 */
const SQUID = "<framed by squid>";
const maskFraming = (v: any) =>
  v && typeof v === "object" && "framing" in v ? { ...v, framing: SQUID, contentLength: SQUID } : v;
function squidAware(c: Case): Case {
  return {
    ...c,
    run: async (ctx) => {
      const v = await c.run(ctx);
      return ctx.mode && squidForwards(ctx.mode) ? maskFraming(v) : v;
    },
    expectFor: (mode, native: any) =>
      c.expectFor?.(mode, native) ?? (squidForwards(mode) && native.value ? { value: maskFraming(native.value) } : undefined),
  };
}

async function forward(ctx: Ctx, init: RequestInit) {
  const headers = new Headers(init.headers);
  headers.set("x-forward-to", `${ctx.echoBase}/echo`);
  const options = forwardOptions(ctx);
  if (options) headers.set("x-tunfetch-options", options);
  return framing(await SELF.fetch("http://worker/forward", { method: "POST", ...init, headers }));
}

runParity(
  [
  parityCase(
    "string body: Content-Length",
    (ctx) => post(ctx, "hello"),
    { native: (o) => expect(o.value).toMatchObject({ framing: "content-length", contentLength: "5", size: 5 }) },
  ),
  parityCase("empty string body: Content-Length 0", (ctx) => post(ctx, "")),
  parityCase("no body: Content-Length 0", (ctx) => post(ctx, null)),
  parityCase("ArrayBuffer body", (ctx) => post(ctx, enc.encode("array buffer").buffer)),
  parityCase("Uint8Array body", (ctx) => post(ctx, enc.encode("uint8"))),
  parityCase("Blob body", (ctx) => post(ctx, new Blob(["blob ", "parts"]))),
  parityCase("URLSearchParams body", (ctx) => post(ctx, new URLSearchParams({ a: "1", b: "two" }))),
  parityCase("FormData body", async (ctx) => {
    const form = new FormData();
    form.append("field", "value");
    const res = await post(ctx, form);
    // the multipart boundary (and so length and digest) is random
    return { status: res.status, framing: res.framing };
  }),

  parityCase(
    "ReadableStream body: chunked",
    (ctx) => post(ctx, stream(["stream-", "chunk-", "three"])),
    {
      native: (o) => expect(o.value).toMatchObject({ framing: "chunked", contentLength: null, size: 18 }),
    },
  ),
  parityCase(
    "empty ReadableStream body: chunked, no data",
    (ctx) => post(ctx, stream([])),
    { native: (o) => expect(o.value).toMatchObject({ framing: "chunked", size: 0 }) },
  ),
  parityCase(
    "ReadableStream body with a Content-Length header: still chunked",
    (ctx) => post(ctx, stream(["abc"]), { headers: { "Content-Length": "3" } }),
    { native: (o) => expect(o.value.framing).toBe("chunked") },
  ),
  parityCase(
    "ReadableStream of strings and ArrayBuffers",
    (ctx) =>
      post(
        ctx,
        new ReadableStream<any>({
          start(c) {
            c.enqueue("text ");
            c.enqueue(enc.encode("buffer").buffer);
            c.enqueue(new DataView(enc.encode(" view").buffer));
            c.close();
          },
        }),
      ),
    { native: (o) => expect(o.value.size).toBe(16) },
  ),
  parityCase(
    "Request input with a string body: Content-Length",
    async (ctx) => framing(await ctx.fetch(new Request(`${ctx.echoBase}/echo`, { method: "POST", body: "from request" }))),
    { native: (o) => expect(o.value.framing).toBe("content-length") },
  ),
  parityCase(
    "Request input with a Blob body: Content-Length",
    async (ctx) => framing(await ctx.fetch(new Request(`${ctx.echoBase}/echo`, { method: "PUT", body: new Blob(["blob"]) }))),
  ),
  parityCase(
    "Request input with a stream body: chunked",
    async (ctx) => framing(await ctx.fetch(new Request(`${ctx.echoBase}/echo`, { method: "POST", body: stream(["a", "b"]) }))),
    { native: (o) => expect(o.value.framing).toBe("chunked") },
  ),
  parityCase(
    "forwarded request with Content-Length keeps it",
    (ctx) => forward(ctx, { body: "forwarded body" }),
    { native: (o) => expect(o.value).toMatchObject({ framing: "content-length", contentLength: "14" }) },
  ),
  parityCase(
    "forwarded chunked request stays chunked",
    (ctx) => forward(ctx, { body: stream(["forwarded ", "stream"]) }),
    { native: (o) => expect(o.value).toMatchObject({ framing: "chunked", size: 16 }) },
  ),

  // Redirects: a stream body cannot be resent, so every redirect but 303
  // rejects (workerd applies the Fetch spec rule to 301/302 as well).
  ...[301, 302, 307, 308].map((code) =>
    parityCase(
      `${code} with a ReadableStream body rejects`,
      (ctx) => post(ctx, stream(["payload"]), {}, `/redirect/${code}`),
      { native: (o) => expect(o.rejected).toMatchObject({ name: "TypeError" }) },
    ),
  ),
  parityCase(
    "303 with a ReadableStream body becomes a GET without body",
    (ctx) => post(ctx, stream(["payload"]), { method: "PUT" }, "/redirect/303"),
    { native: (o) => expect(o.value).toMatchObject({ method: "GET", framing: "none" }) },
  ),
  parityCase(
    "307 with a buffered body resends it",
    (ctx) => post(ctx, "payload", {}, "/redirect/307"),
    { native: (o) => expect(o.value).toMatchObject({ method: "POST", framing: "content-length", size: 7 }) },
  ),
  parityCase(
    "manual 307 with a ReadableStream body returns the redirect",
    async (ctx) => {
      const res = await ctx.fetch(`${ctx.echoBase}/redirect/307`, { method: "POST", body: stream(["x"]), redirect: "manual" });
      await res.arrayBuffer();
      return { status: res.status, location: res.headers.get("location") };
    },
    { native: (o) => expect(o.value.status).toBe(307) },
  ),

  parityCase(
    "abort during the upload rejects with an Error",
    async (ctx) => {
      const body = new ReadableStream<Uint8Array>({
        start: (c) => c.enqueue(enc.encode("first")),
        pull: () => new Promise(() => {}),
      });
      const controller = new AbortController();
      setTimeout(() => controller.abort(new Error("stop")), 200);
      const start = Date.now();
      try {
        await ctx.fetch(`${ctx.echoBase}/echo`, { method: "POST", body, signal: controller.signal });
        return "resolved";
      } catch (e: any) {
        return { name: e?.name, message: e?.message, early: Date.now() - start < 2000 };
      }
    },
    { native: (o) => expect(o.value).toEqual({ name: "Error", message: "stop", early: true }) },
  ),
  ].map(squidAware),
);
