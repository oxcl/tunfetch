import { expect } from "vitest";
import { parityCase, runParity, echo, responseProps } from "../support/parity";

// The `input` argument: string, URL, Request, and Request combined with init.
runParity([
  parityCase("string input", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything?x=1`);
    return { props: responseProps(res), echo: await echo(res) };
  }),

  parityCase("URL input", async ({ fetch, base }) => {
    const url = new URL("/anything", base);
    url.searchParams.set("q", "a b&c");
    const res = await fetch(url);
    return { props: responseProps(res), echo: await echo(res) };
  }),

  parityCase("Request input (GET)", async ({ fetch, base }) => {
    const res = await fetch(new Request(`${base}/anything`));
    return { props: responseProps(res), echo: await echo(res) };
  }),

  parityCase(
    "Request input carrying method, headers and body",
    async ({ fetch, base }) => {
      const req = new Request(`${base}/anything`, {
        method: "PUT",
        headers: { "Content-Type": "application/json", "X-From-Request": "yes" },
        body: JSON.stringify({ from: "request" }),
      });
      const res = await fetch(req);
      return echo(res, ["Content-Type", "X-From-Request", "Content-Length"]);
    },
    {
      native: (o) => {
        expect(o.value.method).toBe("PUT");
        expect(o.value.json).toEqual({ from: "request" });
      },
    },
  ),

  parityCase("Request input with init overriding method and headers", async ({ fetch, base }) => {
    const req = new Request(`${base}/anything`, {
      method: "POST",
      headers: { "X-A": "from-request", "X-B": "from-request" },
      body: "request body",
    });
    const res = await fetch(req, { method: "PATCH", headers: { "X-A": "from-init" }, body: "init body" });
    return echo(res, ["X-A", "X-B"]);
  }),

  parityCase("Request input whose body was already used rejects", async ({ fetch, base }) => {
    const req = new Request(`${base}/anything`, { method: "POST", body: "once" });
    await req.text();
    const res = await fetch(req);
    return echo(res);
  }),

  parityCase("URL fragment is not sent", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything?a=1#fragment`);
    return { url: res.url, echo: await echo(res) };
  }),

  parityCase("non-ASCII path and query are percent-encoded", async ({ fetch, base }) => {
    const res = await fetch(`${base}/anything/ünï cødé?q=✓&space=a b`);
    return { url: res.url, echo: await echo(res) };
  }),

  parityCase(
    "lowercase method names are normalised",
    async ({ fetch, base }) => {
      const res = await fetch(`${base}/anything`, { method: "post", body: "x" });
      return echo(res);
    },
    { native: (o) => expect(o.value.method).toBe("POST") },
  ),

  parityCase("custom method is sent as is", async ({ fetch, base }) => {
    const res = await fetch(`${base}/status/200`, { method: "PROPFIND" });
    return { status: res.status, body: await res.text() };
  }),

  parityCase("relative URL rejects", async ({ fetch }) => {
    const res = await fetch("/anything");
    return res.status;
  }, { native: (o) => expect(o.rejected).toBeDefined() }),

  parityCase("URL with credentials", async ({ fetch, base }) => {
    const url = new URL("/basic-auth/user/pass", base);
    url.username = "user";
    url.password = "pass";
    const res = await fetch(url);
    return { status: res.status, body: res.status === 200 ? await res.json() : await res.text() };
  }),
]);
