import { expect } from "vitest";
import { parityCase, runParity, echo } from "../support/parity";

// Request body types accepted by Workers fetch, with the Content-Type and
// Content-Length the server sees.
const H = ["Content-Type", "Content-Length", "Transfer-Encoding"];
const enc = new TextEncoder();

function stripBoundary(e: Awaited<ReturnType<typeof echo>>) {
  const ct = e.headers["content-type"];
  return {
    ...e,
    headers: {
      ...e.headers,
      "content-type": ct?.replace(/boundary=.*/, "boundary=<b>") ?? null,
      // the boundary length varies, so the length does too
      "content-length": ct?.startsWith("multipart/") ? "<n>" : e.headers["content-length"],
    },
  };
}

runParity([
  parityCase(
    "string body",
    async ({ fetch, base }) => echo(await fetch(`${base}/anything`, { method: "POST", body: "hello" }), H),
    { native: (o) => expect(o.value.data).toBe("hello") },
  ),

  parityCase("empty string body", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST", body: "" }), H),
  ),

  parityCase("POST without body", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST" }), H),
  ),

  parityCase("unicode string body", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST", body: "héllo wörld ✓ 🌍 日本語" }), H),
  ),

  parityCase("ArrayBuffer body", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST", body: enc.encode("array buffer").buffer }), H),
  ),

  parityCase("Uint8Array body", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST", body: enc.encode("uint8 array") }), H),
  ),

  parityCase("Uint8Array view with offset", async ({ fetch, base }) => {
    const view = enc.encode("XXXmiddleYYY").subarray(3, 9);
    return echo(await fetch(`${base}/anything`, { method: "POST", body: view }), H);
  }),

  parityCase("DataView body", async ({ fetch, base }) => {
    const bytes = enc.encode("data view");
    return echo(await fetch(`${base}/anything`, { method: "POST", body: new DataView(bytes.buffer) }), H);
  }),

  parityCase("binary body with every byte value", async ({ fetch, base }) => {
    const bytes = new Uint8Array(256).map((_, i) => i);
    return echo(
      await fetch(`${base}/anything`, {
        method: "POST",
        body: bytes,
        headers: { "Content-Type": "application/octet-stream" },
      }),
      H,
    );
  }),

  parityCase("Blob body with type", async ({ fetch, base }) =>
    echo(
      await fetch(`${base}/anything`, { method: "POST", body: new Blob(["blob ", "parts"], { type: "text/x-blob" }) }),
      H,
    ),
  ),

  parityCase("Blob body without type", async ({ fetch, base }) =>
    echo(await fetch(`${base}/anything`, { method: "POST", body: new Blob(["untyped"]) }), H),
  ),

  parityCase(
    "URLSearchParams body",
    async ({ fetch, base }) =>
      echo(
        await fetch(`${base}/anything`, {
          method: "POST",
          body: new URLSearchParams({ a: "1", b: "two words", c: "ü&=" }),
        }),
        H,
      ),
    { native: (o) => expect(o.value.form).toEqual({ a: "1", b: "two words", c: "ü&=" }) },
  ),

  parityCase(
    "FormData body with fields and a file",
    async ({ fetch, base }) => {
      const form = new FormData();
      form.append("field", "value");
      form.append("multi", "1");
      form.append("multi", "2");
      form.append("upload", new File(["file contents"], "hello.txt", { type: "text/plain" }));
      return stripBoundary(await echo(await fetch(`${base}/anything`, { method: "POST", body: form }), H));
    },
    {
      native: (o) => {
        expect(o.value.files).toEqual({ upload: "file contents" });
        expect(o.value.headers["content-type"]).toMatch(/^multipart\/form-data/);
      },
    },
  ),

  parityCase("explicit Content-Type overrides the body's default", async ({ fetch, base }) =>
    echo(
      await fetch(`${base}/anything`, {
        method: "POST",
        body: new URLSearchParams({ a: "1" }),
        headers: { "Content-Type": "text/plain" },
      }),
      H,
    ),
  ),

  // Native fetch sends a stream body with Transfer-Encoding: chunked, which
  // httpbin refuses (501). tunfetch's core buffers the body (see the brief)
  // and sends a Content-Length, so the request succeeds there.
  parityCase(
    "ReadableStream body",
    async ({ fetch, base }) => {
      const chunks = ["stream-", "chunk-", "three"];
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          for (const c of chunks) controller.enqueue(enc.encode(c));
          controller.close();
        },
      });
      const res = await fetch(`${base}/anything`, {
        method: "POST",
        body,
        headers: { "Content-Type": "text/plain" },
        // required by the spec for stream bodies, ignored by workerd
        duplex: "half",
      } as RequestInit);
      if (res.status !== 200) return { status: res.status, chunkedRefused: /Chunked/.test(await res.text()) };
      const e = await echo(res, ["Content-Type", "Content-Length"]);
      return { status: e.status, data: e.data, headers: e.headers };
    },
    {
      native: (o) => expect(o.value).toEqual({ status: 501, chunkedRefused: true }),
      expectFor: (mode) =>
        mode.kind === "direct"
          ? undefined
          : {
              value: {
                status: 200,
                data: "stream-chunk-three",
                headers: { "content-type": "text/plain", "content-length": "18" },
              },
            },
    },
  ),

  parityCase(
    "JSON round-trip",
    async ({ fetch, base }) => {
      const payload = { s: "x", n: 1.5, b: true, nil: null, arr: [1, "2", { deep: ["ü"] }] };
      const res = await fetch(`${base}/anything`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      return ((await res.json()) as any).json;
    },
    { native: (o) => expect(o.value.arr[2].deep).toEqual(["ü"]) },
  ),

  parityCase("1 MB request body is echoed back", async ({ fetch, base }) => {
    const body = "0123456789abcdef".repeat(65536);
    const res = await fetch(`${base}/anything`, { method: "POST", body });
    const data: any = await res.json();
    return { status: res.status, length: data.data.length, same: data.data === body };
  }),

  parityCase("GET with a body rejects", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { method: "GET", body: "nope" });
    return res.status;
  }),

  parityCase("HEAD with a body rejects", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { method: "HEAD", body: "nope" });
    return res.status;
  }),

  parityCase("PUT, PATCH and DELETE with bodies", async ({ fetch, base }) => {
    const out: unknown[] = [];
    for (const method of ["PUT", "PATCH", "DELETE"]) {
      out.push(await echo(await fetch(`${base}/anything`, { method, body: `${method} body` }), H));
    }
    return out;
  }),
]);
