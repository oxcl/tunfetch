// Fetch-parity harness.
//
// A parity case is a function that performs requests with a given fetch
// implementation against a given httpbin base URL and returns a plain,
// deterministic *observation* (status, selected headers, parsed echo, or the
// kind of error it rejected with). Each case runs:
//
//   1. with native Workers `fetch` against the http httpbin (cached per file),
//   2. with tunfetch in every mode of the matrix (modes.ts),
//
// and the normalised observations must be equal. https-target modes are
// compared with the native http observation (native fetch does not trust the
// test CA); base URLs and hosts are normalised so the scheme/port difference
// disappears. So every expectation in the parity suites is real Workers fetch
// behaviour, never a guess.
import { describe, it, expect, inject } from "vitest";
import { MODES, nativeFetch, type Mode } from "./modes";
import type { FetchLike } from "./tunfetch";

export interface Ctx {
  fetch: FetchLike;
  /** httpbin base URL: http://localhost:18080 natively, per mode otherwise */
  base: string;
  /** same httpbin on the other origin (127.0.0.1) */
  altBase: string;
  /** the echo server (support/echo-server.ts): http://localhost:18090 natively */
  echoBase: string;
  /** the mode, undefined for the native run */
  mode?: Mode;
}

export type Run = (ctx: Ctx) => Promise<unknown>;

export interface CaseOptions {
  /** Only run in modes for which this returns true. */
  only?: (mode: Mode) => boolean;
  /**
   * Assertions on the native observation, documenting what Workers fetch does
   * (and catching a case that silently stopped testing anything).
   */
  native?: (obs: any) => void;
  /**
   * For modes whose behaviour legitimately differs from native (e.g. http
   * proxies answer for unreachable targets): return the expected observation
   * for this mode, or undefined to compare with native as usual.
   */
  expectFor?: (mode: Mode, nativeObs: any) => unknown;
}

export interface Case extends CaseOptions {
  name: string;
  run: Run;
}

const NATIVE: Ctx = {
  fetch: nativeFetch,
  base: inject("httpbinUrl"),
  altBase: inject("httpbinAltUrl"),
  echoBase: inject("echoUrl"),
};

/** Describes a thrown value without its (implementation specific) message. */
export function describeError(e: unknown) {
  if (e instanceof Error || e instanceof DOMException) {
    return { name: (e as Error).name, isTypeError: e instanceof TypeError, isDOMException: e instanceof DOMException };
  }
  return { thrown: e };
}

/** Runs `run`, turning a rejection into `{ rejected: describeError(e) }`. */
export async function observe(run: Run, ctx: Ctx): Promise<unknown> {
  try {
    return { value: await run(ctx) };
  } catch (e) {
    return { rejected: describeError(e) };
  }
}

/** Replaces the mode-specific base URLs/hosts with placeholders. */
export function normalize(value: unknown, ctx: Ctx): unknown {
  const host = new URL(ctx.base).host;
  const altHost = new URL(ctx.altBase).host;
  const echoHost = new URL(ctx.echoBase).host;
  const replacements: [string, string][] = [
    [ctx.base, "<base>"],
    [ctx.altBase, "<alt>"],
    [ctx.echoBase, "<echo>"],
    [encodeURIComponent(ctx.base), "<base>"],
    [encodeURIComponent(ctx.altBase), "<alt>"],
    [host, "<host>"],
    [altHost, "<althost>"],
    [echoHost, "<echohost>"],
  ];
  const fix = (v: unknown): unknown => {
    if (typeof v === "string") {
      let s = v;
      for (const [from, to] of replacements) s = s.split(from).join(to);
      return s;
    }
    if (Array.isArray(v)) return v.map(fix);
    if (v && typeof v === "object") {
      return Object.fromEntries(Object.entries(v).map(([k, x]) => [fix(k) as string, fix(x)]));
    }
    return v;
  };
  return fix(value);
}

// TUNFETCH_PARITY_DUMP=1 logs every native observation
const DUMP = inject("parityDump");

const nativeCache = new Map<string, Promise<unknown>>();
function nativeObservation(c: Case): Promise<unknown> {
  let p = nativeCache.get(c.name);
  if (!p) {
    p = observe(c.run, NATIVE).then((o) => normalize(o, NATIVE));
    nativeCache.set(c.name, p);
  }
  return p;
}

/** Defines parity cases: `parityCase("name", run, options)`. */
export function parityCase(name: string, run: Run, options: CaseOptions = {}): Case {
  return { name, run, ...options };
}

/** Plain-http targets through the squid HTTP proxy are forwarded by squid. */
export const squidForwards = (mode: Mode) => mode.kind === "http-proxy" && mode.target === "http";

function maskStatusText(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(maskStatusText);
  if (v && typeof v === "object") {
    return Object.fromEntries(
      Object.entries(v).map(([k, x]) => [k, k === "statusText" && typeof x === "string" ? "<set by proxy>" : maskStatusText(x)]),
    );
  }
  return v;
}

/**
 * Registers the cases: one native-behaviour test per case, then every case
 * for every mode, grouped by mode (`describe.each(MODES)("$name")`).
 */
export function runParity(cases: Case[], modes: Mode[] = MODES) {
  describe("native fetch", () => {
    for (const c of cases) {
      it(c.name, async () => {
        const obs: any = await nativeObservation(c);
        if (DUMP) console.log(`[native] ${c.name}: ${JSON.stringify(obs)}`);
        c.native?.(obs);
      });
    }
  });

  describe.each(modes)("$name", (mode) => {
    const ctx: Ctx = { fetch: mode.fetch, base: mode.base, altBase: mode.altBase, echoBase: mode.echoBase, mode };
    for (const c of cases) {
      if (c.only && !c.only(mode)) continue;
      it(c.name, async () => {
        let expected = await nativeObservation(c);
        let actual = normalize(await observe(c.run, ctx), ctx);
        const override = c.expectFor?.(mode, expected);
        if (override !== undefined) expected = override;
        if (squidForwards(mode)) {
          // squid forwarding an absolute-form request regenerates the status
          // line with its own reason phrases ("CREATED" -> "Created", 418 ->
          // "Unassigned"); native fetch through the same proxy would see the
          // same, so statusText says nothing about tunfetch in this mode.
          expected = maskStatusText(expected);
          actual = maskStatusText(actual);
        }
        expect(actual).toEqual(expected);
      });
    }
  });
}

// ---------------------------------------------------------------------------
// Observation helpers
// ---------------------------------------------------------------------------

/** Picks headers (case-insensitively) from httpbin's echoed `headers` object. */
export function pickEchoedHeaders(headers: Record<string, string>, names: string[]) {
  const lower = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), v]));
  return Object.fromEntries(names.map((n) => [n.toLowerCase(), lower[n.toLowerCase()] ?? null]));
}

/** Picks response headers; multi-valued ones come back comma-joined. */
export function pickHeaders(res: Response, names: string[]) {
  return Object.fromEntries(names.map((n) => [n.toLowerCase(), res.headers.get(n)]));
}

/** The response's own properties (not the body). */
export function responseProps(res: Response) {
  return {
    status: res.status,
    statusText: res.statusText,
    ok: res.ok,
    url: res.url,
    redirected: res.redirected,
    type: res.type,
    isResponse: res instanceof Response,
  };
}

/**
 * httpbin /anything echo, reduced to the fields that do not depend on the
 * route (no origin, no proxy-added headers), plus the selected request headers.
 */
export async function echo(res: Response, headerNames: string[] = []) {
  const data: any = await res.json();
  return {
    status: res.status,
    method: data.method,
    url: data.url,
    args: data.args,
    data: data.data,
    form: data.form,
    files: data.files,
    json: data.json,
    headers: pickEchoedHeaders(data.headers ?? {}, headerNames),
  };
}

/** The echo server's description of a request (support/echo-server.ts /echo). */
export interface EchoedRequest {
  method: string;
  path: string;
  framing: "chunked" | "content-length" | "none";
  contentLength: string | null;
  transferEncoding: string | null;
  size: number;
  sha256: string;
  headers: [string, string][];
  conn: number;
}

/** How a request body arrived at the echo server (framing, length, digest). */
export async function framing(res: Response) {
  if (res.status !== 200) return { status: res.status };
  const e = (await res.json()) as EchoedRequest;
  return { status: res.status, method: e.method, framing: e.framing, contentLength: e.contentLength, size: e.size, sha256: e.sha256 };
}

export async function sha256(buf: ArrayBuffer | Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", buf as BufferSource);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Reads a body completely via getReader(), returning size and digest. */
export async function drain(res: Response) {
  if (!res.body) return { body: null };
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    size += value.byteLength;
  }
  const all = new Uint8Array(size);
  let off = 0;
  for (const c of chunks) {
    all.set(c, off);
    off += c.byteLength;
  }
  return { size, sha256: await sha256(all), readAnyChunk: chunks.length > 0 };
}
