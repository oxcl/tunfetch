/* @ts-self-types="./tunfetch.d.ts" */
// tunfetch: drop-in fetch() for Cloudflare Workers with proxy support.
//
// Without `proxy`/`tls` the call is delegated to the native fetch() (perfect
// parity, and direct sockets cannot reach Cloudflare-hosted sites anyway).
// Otherwise the request is normalised through `new Request(...)` and handed
// to the Rust core (`tunfetch_core`) as a plain object. Buffered bodies are
// passed as bytes (sent with a Content-Length), stream bodies as the stream
// itself (pulled as the connection accepts data), like workerd's fetch().
import { tunfetch_core } from "./tunfetch_wasm_cf.js";

const CUSTOM_KEYS = ["proxy", "tls", "proxyTls"];
const REDIRECT_MODES = ["follow", "manual", "error"];

function hasValue(v) {
  return v !== undefined && v !== null;
}

function withoutKeys(init, keys) {
  const out = {};
  for (const key of Object.keys(init)) {
    if (!keys.includes(key)) out[key] = init[key];
  }
  // RequestInit members may also be inherited/non-enumerable (e.g. a Request
  // passed as init); copy the standard ones explicitly when present.
  for (const key of [
    "method", "headers", "body", "redirect", "signal", "cf", "cache",
    "integrity", "keepalive", "duplex", "credentials", "mode", "referrer",
    "referrerPolicy",
  ]) {
    if (!keys.includes(key) && !(key in out) && init[key] !== undefined) out[key] = init[key];
  }
  return out;
}

// Whether a ReadableStream is a JS (userland) stream rather than a runtime
// stream (a buffer-backed body, a forwarded request body, ...): only runtime
// streams support BYOB readers. Acquiring and releasing a reader does not
// disturb the stream.
function isUserlandStream(stream) {
  try {
    stream.getReader({ mode: "byob" }).releaseLock();
    return false;
  } catch {
    return true;
  }
}

// How the body of the normalised `request` is sent, matching what workerd's
// fetch() puts on the wire:
//   { bytes: true }              buffered (string, BufferSource, Blob, FormData,
//                                URLSearchParams): read here, sent with Content-Length
//   { stream: true, length? }    streamed; Content-Length when the length is
//                                known (a forwarded request with Content-Length),
//                                Transfer-Encoding: chunked otherwise
function classifyBody(input, opts, request) {
  if (request.body === null) return null;
  if (opts.body !== undefined && opts.body !== null) {
    // workerd ignores a Content-Length header on ReadableStream bodies.
    return opts.body instanceof ReadableStream ? { stream: true } : { bytes: true };
  }
  if (!(input instanceof Request) || isUserlandStream(request.body)) {
    return { stream: true };
  }
  // A Request input with a runtime stream: an incoming request (whose framing
  // headers are visible) or a Request built from a buffer.
  const length = request.headers.get("content-length");
  if (length !== null && /^\d+$/.test(length.trim())) {
    const n = Number(length.trim());
    return n === 0 ? { bytes: true } : { stream: true, length: n };
  }
  if (request.headers.has("transfer-encoding")) return { stream: true };
  return { bytes: true };
}

function toTypeError(err) {
  if (err instanceof TypeError) return err;
  const message = err && typeof err === "object" && "message" in err ? String(err.message) : String(err);
  return new TypeError(message, { cause: err });
}

/**
 * @param {string | URL | Request} input
 * @param {RequestInit & { proxy?: string, tls?: object, proxyTls?: object }} [init]
 * @returns {Promise<Response>}
 */
export async function tunfetch(input, init) {
  const opts = init ?? {};
  const proxy = opts.proxy;
  const tls = opts.tls;
  const useCore = (hasValue(proxy) && proxy !== "") || hasValue(tls);

  if (!useCore) {
    if (init == null) return fetch(input);
    if (!CUSTOM_KEYS.some((k) => k in init)) return fetch(input, init);
    return fetch(input, withoutKeys(init, CUSTOM_KEYS));
  }

  if (hasValue(proxy) && typeof proxy !== "string") {
    throw new TypeError("tunfetch: the proxy option must be a string URL");
  }

  // workerd's Request constructor rejects redirect: "error"; the core
  // implements it, so take it out before normalising.
  const redirect = opts.redirect ?? (input instanceof Request ? input.redirect : undefined) ?? "follow";
  if (!REDIRECT_MODES.includes(redirect)) {
    throw new TypeError(`Invalid redirect value, must be one of "follow", "manual" or "error".`);
  }
  const dropKeys = [...CUSTOM_KEYS, "redirect"];
  const request = new Request(input, withoutKeys(opts, dropKeys));

  const signal = opts.signal ?? request.signal ?? null;
  if (signal) signal.throwIfAborted();

  const kind = classifyBody(input, opts, request);
  let body = null;
  if (kind && kind.bytes) {
    body = new Uint8Array(await request.arrayBuffer());
    if (signal) signal.throwIfAborted();
  } else if (kind) {
    body = request.body;
  }

  const core = {
    url: request.url,
    method: request.method,
    headers: [...request.headers],
    body,
    redirect,
    signal,
  };
  if (kind && kind.length !== undefined) core.bodyLength = kind.length;
  if (hasValue(proxy) && proxy !== "") core.proxy = proxy;
  if (hasValue(tls)) core.tls = tls;
  if (hasValue(opts.proxyTls)) core.proxyTls = opts.proxyTls;

  let result;
  try {
    result = await tunfetch_core(core);
  } catch (err) {
    if (signal && signal.aborted && err === signal.reason) throw err;
    throw toTypeError(err);
  }

  const headers = new Headers();
  for (const [name, value] of result.headers) headers.append(name, value);
  let response;
  try {
    response = new Response(result.body, {
      status: result.status,
      statusText: result.statusText,
      headers,
    });
  } catch (err) {
    if (result.body) result.body.cancel().catch(() => {});
    throw toTypeError(err);
  }
  return withUrl(response, result.url, result.redirected);
}

// Response.url / redirected can't be set through the constructor: define them
// on the instance, and keep them on clones.
function withUrl(response, url, redirected) {
  const clone = response.clone;
  Object.defineProperty(response, "url", { value: url, enumerable: true });
  Object.defineProperty(response, "redirected", { value: redirected, enumerable: true });
  Object.defineProperty(response, "clone", {
    value: function () {
      return withUrl(clone.call(this), url, redirected);
    },
  });
  return response;
}

export default tunfetch;
