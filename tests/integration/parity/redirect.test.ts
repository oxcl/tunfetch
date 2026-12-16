import { expect } from "vitest";
import { parityCase, runParity, echo, responseProps, pickHeaders, type Ctx } from "../support/parity";

// Redirect modes and the method/body/header rules applied when following.
const BODY_HEADERS = ["Content-Type", "Content-Length", "X-Keep"];

/** /redirect-to on `from` pointing at `to` with the given status. */
const redirectTo = (from: string, to: string, status: number) =>
  `${from}/redirect-to?url=${encodeURIComponent(to)}&status_code=${status}`;

function methodCase(status: number, method: string) {
  return parityCase(`${status} with ${method} and a body`, async ({ fetch, base }: Ctx) => {
    const res = await fetch(redirectTo(base, `${base}/anything`, status), {
      method,
      body: "payload",
      headers: { "Content-Type": "text/plain", "X-Keep": "kept" },
    });
    return { url: res.url, redirected: res.redirected, echo: await echo(res, BODY_HEADERS) };
  });
}

runParity([
  parityCase(
    "follow (default): final response, redirected=true, url of the last hop",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/redirect/3`);
      await res.arrayBuffer();
      return responseProps(res);
    },
    { native: (o) => expect(o.value).toMatchObject({ status: 200, redirected: true, url: "<base>/get" }) },
  ),

  parityCase("relative Location is resolved", async ({ fetch, base }) => {
    const res = await fetch(`${base}/relative-redirect/2`);
    await res.arrayBuffer();
    return responseProps(res);
  }),

  parityCase("absolute Location", async ({ fetch, base }) => {
    const res = await fetch(`${base}/absolute-redirect/2`);
    await res.arrayBuffer();
    return responseProps(res);
  }),

  parityCase(
    "manual: the 3xx response itself, Location untouched",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/relative-redirect/1`, { redirect: "manual" });
      await res.arrayBuffer();
      return { ...responseProps(res), ...pickHeaders(res, ["Location"]) };
    },
    { native: (o) => expect(o.value.status).toBe(302) },
  ),

  parityCase("manual with an absolute Location", async ({ fetch, base }) => {
    const res = await fetch(redirectTo(base, `${base}/get`, 307), { redirect: "manual" });
    await res.arrayBuffer();
    return { ...responseProps(res), ...pickHeaders(res, ["Location"]) };
  }),

  // workerd does not implement redirect: "error": it rejects with a
  // TypeError whether or not the response is a redirect.
  parityCase(
    "redirect 'error' with a redirecting URL rejects with TypeError",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/redirect/1`, { redirect: "error" });
      return res.status;
    },
    { native: (o) => expect(o.rejected?.isTypeError).toBe(true) },
  ),

  // ...but the core implements the spec (as the brief asks): a non-redirect
  // response is returned normally. Only the delegating `direct` mode keeps
  // workerd's TypeError.
  parityCase(
    "redirect 'error' with a non-redirecting URL",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/get`, { redirect: "error" });
      await res.arrayBuffer();
      return responseProps(res);
    },
    {
      native: (o) => expect(o.rejected?.isTypeError).toBe(true),
      expectFor: (mode) =>
        mode.kind === "direct"
          ? undefined
          : {
              value: {
                status: 200,
                statusText: "OK",
                ok: true,
                url: "<base>/get",
                redirected: false,
                type: "default",
                isResponse: true,
              },
            },
    },
  ),

  parityCase("20 redirects are followed", async ({ fetch, base }) => {
    const res = await fetch(`${base}/redirect/20`);
    await res.arrayBuffer();
    return responseProps(res);
  }),

  parityCase("more than 20 redirects reject", async ({ fetch, base }) => {
    const res = await fetch(`${base}/redirect/21`);
    await res.arrayBuffer();
    return responseProps(res);
  }),

  parityCase("/status/302 (httpbin adds Location) is followed", async ({ fetch, base }) => {
    const res = await fetch(`${base}/status/302`);
    await res.arrayBuffer();
    return responseProps(res);
  }),

  methodCase(301, "POST"),
  methodCase(302, "POST"),
  methodCase(303, "POST"),
  methodCase(307, "POST"),
  methodCase(308, "POST"),
  methodCase(301, "PUT"),
  methodCase(303, "PUT"),
  methodCase(307, "PATCH"),

  parityCase("303 after DELETE becomes GET", async ({ fetch, base }) => {
    const res = await fetch(redirectTo(base, `${base}/anything`, 303), { method: "DELETE" });
    return echo(res);
  }),

  parityCase("Authorization is kept on a same-origin redirect", async ({ fetch, base }) => {
    const res = await fetch(redirectTo(base, `${base}/anything`, 302), {
      headers: { Authorization: "Bearer secret", Cookie: "c=1", "X-Custom": "x" },
    });
    return echo(res, ["Authorization", "Cookie", "X-Custom"]);
  }),

  parityCase("Authorization on a cross-origin redirect (localhost -> 127.0.0.1)", async ({ fetch, base, altBase }) => {
    const res = await fetch(redirectTo(base, `${altBase}/anything`, 302), {
      headers: { Authorization: "Bearer secret", Cookie: "c=1", "X-Custom": "x" },
    });
    return { url: res.url, echo: await echo(res, ["Authorization", "Cookie", "X-Custom", "Host"]) };
  }),

  parityCase("cross-origin 307 keeps method and body", async ({ fetch, base, altBase }) => {
    const res = await fetch(redirectTo(base, `${altBase}/anything`, 307), {
      method: "POST",
      body: "cross",
      headers: { Authorization: "Basic dTpw", "Content-Type": "text/plain" },
    });
    return { url: res.url, echo: await echo(res, ["Authorization", "Content-Type"]) };
  }),

  parityCase("redirect back to the original origin", async ({ fetch, base, altBase }) => {
    const back = redirectTo(altBase, `${base}/anything`, 302);
    const res = await fetch(redirectTo(base, back, 302), { headers: { Authorization: "Bearer secret" } });
    return { url: res.url, echo: await echo(res, ["Authorization"]) };
  }),

  parityCase("Set-Cookie on a redirect is not replayed (no cookie jar)", async ({ fetch, base }) => {
    const res = await fetch(`${base}/cookies/set?jar=1`);
    return { url: res.url, cookies: ((await res.json()) as any).cookies };
  }),
]);
