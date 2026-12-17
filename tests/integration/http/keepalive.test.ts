/// <reference types="@cloudflare/vitest-pool-workers/types" />
import { describe, it, expect } from "vitest";
import { SELF } from "cloudflare:test";
import { MODES, type Mode } from "../support/modes";

// Keep-alive: tunfetch() calls made while handling one incoming request
// reuse idle connections to the same origin (through the same proxy). The
// echo server tags every response with the TCP connection it arrived on
// (X-Conn-Id), which shows reuse wherever tunfetch's own connection reaches
// it: direct core connections and tunnels. Absolute-form requests (http
// target through an http(s) proxy) reach it over the proxy's connections,
// and `direct` uses native fetch, so those modes only check correctness.

/** Whether X-Conn-Id identifies tunfetch's own connection in this mode. */
const seesOwnConnection = (mode: Mode) => mode.kind !== "direct" && !mode.absoluteForm;

async function connOf(mode: Mode, path: string, init: RequestInit = {}) {
  const res = await mode.fetch(`${mode.echoBase}${path}`, init);
  const body = await res.text();
  return { status: res.status, conn: res.headers.get("x-conn-id"), body };
}

describe.each(MODES)("$name", (mode) => {
  it("sequential requests succeed and reuse one connection", async () => {
    const results = [];
    for (let i = 0; i < 5; i++) results.push(await connOf(mode, `/conn?i=${i}`));
    for (const r of results) expect(r.status).toBe(200);
    if (seesOwnConnection(mode)) expect(new Set(results.map((r) => r.conn)).size).toBe(1);
  });

  it("chunked, gzip, HEAD and 204 responses leave the connection reusable", async () => {
    const steps: [string, RequestInit?][] = [
      ["/conn?chunked=1&size=3000"],
      ["/conn?gzip=1&size=5000"],
      ["/conn", { method: "HEAD" }],
      ["/conn?status=204"],
      ["/conn?gzip=1&chunked=1&size=100"],
      ["/conn"],
    ];
    const results = [];
    for (const [path, init] of steps) results.push(await connOf(mode, path, init));
    expect(results.map((r) => r.status)).toEqual([200, 200, 200, 204, 200, 200]);
    expect(results[0].body.length).toBe(3000);
    expect(results[1].body).toBe("x".repeat(5000));
    if (seesOwnConnection(mode)) expect(new Set(results.map((r) => r.conn)).size).toBe(1);
  });

  it("concurrent responses read interleaved use separate connections", async () => {
    const [a, b] = await Promise.all([
      mode.fetch(`${mode.echoBase}/conn?size=70000&chunked=1`),
      mode.fetch(`${mode.echoBase}/conn?size=50000`),
    ]);
    const ra = a.body!.getReader();
    const rb = b.body!.getReader();
    let na = 0;
    let nb = 0;
    for (let doneA = false, doneB = false; !doneA || !doneB; ) {
      if (!doneB) {
        const r = await rb.read();
        doneB = r.done;
        nb += r.value?.length ?? 0;
      }
      if (!doneA) {
        const r = await ra.read();
        doneA = r.done;
        na += r.value?.length ?? 0;
      }
    }
    expect([na, nb]).toEqual([70000, 50000]);
    if (seesOwnConnection(mode)) expect(a.headers.get("x-conn-id")).not.toBe(b.headers.get("x-conn-id"));
    // both connections are reusable afterwards
    const next = await connOf(mode, "/conn");
    expect(next.status).toBe(200);
  });

  it("a cancelled body closes its connection; the next request still works", async () => {
    const res = await mode.fetch(`${mode.echoBase}/conn?size=200000&chunked=1`);
    const reader = res.body!.getReader();
    await reader.read();
    await reader.cancel();
    const next = await connOf(mode, "/conn");
    expect(next.status).toBe(200);
    if (seesOwnConnection(mode)) expect(next.conn).not.toBe(res.headers.get("x-conn-id"));
  });

  it("a Connection: close response is not reused", async () => {
    const first = await connOf(mode, "/conn?close=1");
    const second = await connOf(mode, "/conn");
    expect([first.status, second.status]).toEqual([200, 200]);
    if (seesOwnConnection(mode)) expect(second.conn).not.toBe(first.conn);
  });

  it("a redirect to the same origin reuses the connection", async () => {
    const res = await mode.fetch(`${mode.echoBase}/redirect/302?to=/conn`);
    expect(res.status).toBe(200);
    expect(res.redirected).toBe(true);
    await res.text();
    const after = await connOf(mode, "/conn");
    if (seesOwnConnection(mode)) expect(after.conn).toBe(res.headers.get("x-conn-id"));
  });

  it("separate incoming requests use their own connections", async () => {
    const sequence = () =>
      SELF.fetch("http://worker/sequence", {
        method: "POST",
        body: JSON.stringify({ url: `${mode.echoBase}/conn`, n: 3, options: mode.options }),
      }).then(async (res: Response) => {
        expect(res.status).toBe(200);
        const { conns, statuses } = (await res.json()) as { conns: string[]; statuses: number[] };
        expect(statuses).toEqual([200, 200, 200]);
        return conns;
      });
    // this (test) context leaves an idle connection behind
    const mine = await connOf(mode, "/conn");
    // two incoming requests one after the other, then two at once
    const first = await sequence();
    const second = await sequence();
    const [third, fourth] = await Promise.all([sequence(), sequence()]);
    // and this context can still use its own connections
    const mineAgain = await connOf(mode, "/conn");
    expect(mineAgain.status).toBe(200);
    if (seesOwnConnection(mode)) {
      for (const conns of [first, second, third, fourth]) {
        expect(new Set(conns).size).toBe(1); // reuse within the request
        expect(conns).not.toContain(mine.conn); // never another request's
      }
      const all = [first, second, third, fourth].map((c) => c[0]);
      expect(new Set(all).size).toBe(4);
      expect(mineAgain.conn).toBe(mine.conn);
    }
  });

  it("a request that cannot be resent works after another incoming request left idle connections", async () => {
    // A connection of a finished request must never be picked up by another
    // one. For a GET that would go unnoticed (the failed attempt is retried
    // on a fresh connection), a streamed POST cannot be retried and fails.
    const sequence = { url: `${mode.echoBase}/conn`, n: 2, options: mode.options };
    for (let i = 0; i < 3; i++) {
      await SELF.fetch("http://worker/sequence", { method: "POST", body: JSON.stringify(sequence) });
      const res = await SELF.fetch("http://worker/upload", {
        method: "POST",
        body: JSON.stringify({ url: `${mode.echoBase}/echo`, options: mode.options }),
      });
      const result = (await res.json()) as { status?: number; body?: string; error?: string };
      expect(result.error).toBeUndefined();
      expect(result.status).toBe(200);
      const echoed = JSON.parse(result.body!) as { size: number };
      expect(echoed.size).toBe(5);
    }
  });
});
