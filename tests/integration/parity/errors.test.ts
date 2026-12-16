import { expect } from "vitest";
import { parityCase, runParity, type Ctx } from "../support/parity";
import { isHttpProxy } from "../support/modes";

// Rejections: invalid input and network errors.
//
// Native workerd rejects *network* errors with a plain `Error` ("Network
// connection lost.", "internal error" for DNS failures), not a TypeError.
// Parity therefore only requires an Error instance for those; the brief's
// stricter TypeError is asserted by the proxy_* suites.

/** Requests `url`; a rejection becomes `{ error: <is Error instance> }`. */
async function networkFailure({ fetch }: Ctx, url: string) {
  try {
    const res = await fetch(url);
    await res.body?.cancel();
    // a plain-http URL through an http(s) proxy goes in absolute-form: the
    // proxy answers with a 5xx response instead
    return { status: res.status >= 500 ? "5xx" : res.status };
  } catch (e) {
    return { error: e instanceof Error, hasMessage: typeof (e as Error)?.message === "string" };
  }
}
const PROXY_ANSWERS = { value: { status: "5xx" } };

runParity([
  parityCase(
    "invalid URL rejects with TypeError",
    async ({ fetch }) => (await fetch("not a valid url")).status,
    { native: (o) => expect(o.rejected?.isTypeError).toBe(true) },
  ),

  parityCase("unsupported scheme rejects with TypeError", async ({ fetch }) => (await fetch("ftp://localhost/file")).status, {
    native: (o) => expect(o.rejected?.isTypeError).toBe(true),
  }),

  parityCase("empty URL rejects with TypeError", async ({ fetch }) => (await fetch("")).status),

  parityCase("invalid method rejects with TypeError", async ({ fetch, base }) =>
    (await fetch(`${base}/get`, { method: "GET POST" })).status,
  ),

  parityCase("invalid redirect mode rejects with TypeError", async ({ fetch, base }) =>
    (await fetch(`${base}/get`, { redirect: "sometimes" as RequestRedirect })).status,
  ),

  parityCase(
    "connection refused rejects with an Error",
    (ctx) => networkFailure(ctx, "http://localhost:19999/get"),
    {
      native: (o) => expect(o.value).toEqual({ error: true, hasMessage: true }),
      expectFor: (mode) => (isHttpProxy(mode) ? PROXY_ANSWERS : undefined),
    },
  ),

  parityCase("connection refused on an https URL rejects with an Error", (ctx) =>
    networkFailure(ctx, "https://localhost:19999/get"),
  ),

  parityCase(
    "unresolvable host rejects with an Error",
    (ctx) => networkFailure(ctx, "http://does-not-exist.invalid/get"),
    { expectFor: (mode) => (isHttpProxy(mode) ? PROXY_ANSWERS : undefined) },
  ),
]);
