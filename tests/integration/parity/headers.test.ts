import { expect } from "vitest";
import { parityCase, runParity, echo, pickHeaders } from "../support/parity";

// Request headers in every accepted shape, default request headers, and
// response header access.
runParity([
  parityCase("headers as a plain object", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { headers: { "X-One": "1", "x-two": "2" } });
    return echo(res, ["X-One", "X-Two"]);
  }),

  parityCase("headers as an array of pairs (repeated name)", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, {
      headers: [
        ["X-Multi", "a"],
        ["X-Multi", "b"],
        ["X-Single", "s"],
      ],
    });
    return echo(res, ["X-Multi", "X-Single"]);
  }),

  parityCase("headers as a Headers instance (append)", async ({ fetch, base }) => {
    const headers = new Headers();
    headers.append("X-Multi", "a");
    headers.append("x-multi", "b");
    headers.set("X-Set", "first");
    headers.set("X-Set", "second");
    const res = await fetch(`${base}/anything`, { headers });
    return echo(res, ["X-Multi", "X-Set"]);
  }),

  parityCase("header values are trimmed", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { headers: { "X-Space": "  padded value \t" } });
    return echo(res, ["X-Space"]);
  }),

  parityCase("empty header value", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { headers: { "X-Empty": "" } });
    return echo(res, ["X-Empty"]);
  }),

  parityCase("invalid header name rejects", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, { headers: { "Bad Header": "x" } });
    return res.status;
  }, { native: (o) => expect(o.rejected?.isTypeError).toBe(true) }),

  parityCase("User-Agent, Accept and Authorization are sent as given", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything`, {
      headers: { "User-Agent": "parity/1.0", Accept: "application/json", Authorization: "Bearer t" },
    });
    return echo(res, ["User-Agent", "Accept", "Authorization"]);
  }),

  parityCase(
    "default request headers",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/anything`);
      return echo(res, ["User-Agent", "Accept", "Accept-Encoding", "Accept-Language", "Content-Type", "Content-Length"]);
    },
    {
      // gost (Go) adds its own User-Agent when it forwards an absolute-form
      // request that has none; tunfetch itself sends no User-Agent.
      expectFor: (mode, native: any) =>
        mode.kind === "https-proxy" && mode.target === "http"
          ? { value: { ...native.value, headers: { ...native.value.headers, "user-agent": "Go-http-client/1.1" } } }
          : undefined,
    },
  ),

  parityCase("response header lookup is case-insensitive", async ({ fetch, base }) => {
    const res = await fetch(`${base}/response-headers?X-Mixed-Case=Value`);
    await res.body?.cancel();
    return {
      lower: res.headers.get("x-mixed-case"),
      upper: res.headers.get("X-MIXED-CASE"),
      has: res.headers.has("x-MiXeD-case"),
      missing: res.headers.get("x-not-there"),
    };
  }),

  parityCase(
    "multiple Set-Cookie headers via getSetCookie()",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/cookies/set?first=1&second=2&third=3`, { redirect: "manual" });
      await res.body?.cancel();
      return {
        status: res.status,
        // cookie attributes (Path) are stable; sort for order independence
        setCookie: res.headers.getSetCookie().sort(),
      };
    },
    {
      native: (o) => expect(o.value.setCookie).toHaveLength(3),
      // httpbin marks cookies Secure when the request came in over https
      expectFor: (mode, native: any) =>
        mode.target === "https"
          ? { value: { ...native.value, setCookie: native.value.setCookie.map((c: string) => c.replace("; Path=", "; Secure; Path=")) } }
          : undefined,
    },
  ),

  parityCase("repeated response header is comma-joined by get()", async ({ fetch, base }) => {
    const res = await fetch(`${base}/response-headers?X-Rep=a&X-Rep=b`);
    await res.body?.cancel();
    return pickHeaders(res, ["X-Rep"]);
  }),

  parityCase("content-type and content-length of a JSON response", async ({ fetch, base }) => {
    const res = await fetch(`${base}/json`);
    const body = await res.text();
    return { ...pickHeaders(res, ["Content-Type", "Content-Length"]), bodyLength: body.length };
  }),

  parityCase("response headers are iterable", async ({ fetch, base }) => {
    const res = await fetch(`${base}/response-headers?X-Iter-A=1&X-Iter-B=2`);
    await res.body?.cancel();
    return [...res.headers].filter(([k]) => k.startsWith("x-iter-"));
  }),
]);
