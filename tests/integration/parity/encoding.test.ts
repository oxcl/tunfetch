import { expect } from "vitest";
import { parityCase, runParity, pickHeaders, sha256, echo } from "../support/parity";

// Content-Encoding handling: whatever native Workers fetch does (decode or
// pass through, which headers it keeps) tunfetch must do too. Observed in
// workerd: gzip and br bodies are decoded, deflate is passed through still
// encoded; Content-Encoding and the (compressed) Content-Length headers are
// kept; no Accept-Encoding is sent unless the caller sets one.
const H = ["Content-Encoding", "Content-Length", "Content-Type", "Transfer-Encoding"];

async function encodedResponse(res: Response) {
  const buf = await res.arrayBuffer();
  let json: unknown = null;
  try {
    const parsed: any = JSON.parse(new TextDecoder().decode(buf));
    // drop the echoed request headers/origin: they differ per route
    json = { gzipped: parsed.gzipped, deflated: parsed.deflated, brotli: parsed.brotli, method: parsed.method };
  } catch {
    json = "not json (still encoded?)";
  }
  const headers = pickHeaders(res, H);
  const length = headers["content-length"];
  return {
    status: res.status,
    ...headers,
    // the compressed size depends on the echoed request (route specific), so
    // only record whether Content-Length is there and describes the body as read
    "content-length": length === null ? null : "<present>",
    contentLengthMatchesBody: length === null ? null : Number(length) === buf.byteLength,
    json,
  };
}

runParity([
  // X-Pad makes the echoed JSON compressible: for a tiny echo the gzip size can
  // coincide with the decoded size, which would defeat contentLengthMatchesBody.
  parityCase("gzip response", async ({ fetch, base }) => encodedResponse(await fetch(`${base}/gzip`, { headers: { "X-Pad": "a".repeat(400) } })), {
    native: (o) =>
      expect(o.value).toMatchObject({ "content-encoding": "gzip", contentLengthMatchesBody: false, json: { gzipped: true } }),
  }),
  parityCase("deflate response", async ({ fetch, base }) => encodedResponse(await fetch(`${base}/deflate`)), {
    native: (o) =>
      expect(o.value).toMatchObject({
        "content-encoding": "deflate",
        contentLengthMatchesBody: true,
        json: "not json (still encoded?)",
      }),
  }),
  parityCase("brotli response", async ({ fetch, base }) => encodedResponse(await fetch(`${base}/brotli`)), {
    native: (o) => expect(o.value).toMatchObject({ "content-encoding": "br", json: { brotli: true } }),
  }),

  parityCase("gzip response read as a stream", async ({ fetch, base }) => {
    const res = await fetch(`${base}/gzip`);
    const text = await new Response(res.body).text();
    return { gzipped: JSON.parse(text).gzipped };
  }),

  parityCase("Accept-Encoding sent by default", async ({ fetch, base }) =>
    (await echo(await fetch(`${base}/anything`), ["Accept-Encoding"])).headers,
  ),

  parityCase("explicit Accept-Encoding: identity", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { headers: { "Accept-Encoding": "identity" } });
    return (await echo(res, ["Accept-Encoding"])).headers;
  }),

  parityCase("gzip with explicit Accept-Encoding: gzip", async ({ fetch, base }) =>
    encodedResponse(await fetch(`${base}/gzip`, { headers: { "Accept-Encoding": "gzip" } })),
  ),

  parityCase("uncompressed binary is not touched", async ({ fetch, base }) => {
    const res = await fetch(`${base}/image/png`);
    const buf = await res.arrayBuffer();
    return { ...pickHeaders(res, H), sha256: await sha256(buf) };
  }),
]);
