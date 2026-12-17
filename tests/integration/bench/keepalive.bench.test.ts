// Keep-alive benchmark: batches of sequential requests to one origin, the
// way a Worker calls the same API several times while handling one request.
// Not part of the normal run; run with
//
//   TUNFETCH_BENCH=1 flock /tmp/tunfetch-integration.lock \
//     npx vitest run --config tests/integration/vitest.config.ts keepalive
//
// Each row times a batch of BATCH sequential requests (body fully read) and
// reports how many TCP connections the echo server saw for it. Timings are
// wall-clock in local workerd (clocks only advance across I/O), so compare
// rows relative to each other.
import { describe, it, expect, inject } from "vitest";
import { CREDENTIALS, withCredentials } from "../config";
import { tunfetch, type TunfetchInit } from "../support/tunfetch";

const CA = inject("testCaPem");
const ECHO = inject("echoUrl");
const ECHOS = inject("echosUrl");
const HTTP_PROXY = inject("httpProxyOpen");
const SOCKS = inject("socks5ProxyOpen");
const HTTPS_PROXY = withCredentials(inject("httpsProxyAuth"), CREDENTIALS.httpsProxy.user, CREDENTIALS.httpsProxy.pass);

const BATCH = 10;
const ROUNDS = Number(inject("benchIterations")) || 5;

const fmt = (n: number) => n.toFixed(1).padStart(7);

async function batch(url: string, init: TunfetchInit) {
  const conns = new Set<string>();
  const t0 = performance.now();
  for (let i = 0; i < BATCH; i++) {
    const res = await tunfetch(`${url}/conn?i=${i}`, init);
    await res.arrayBuffer();
    expect(res.status).toBe(200);
    conns.add(res.headers.get("x-conn-id") ?? `unknown-${i}`);
  }
  return { ms: performance.now() - t0, conns: conns.size };
}

async function bench(name: string, url: string, init: TunfetchInit) {
  const runs = [];
  for (let r = 0; r < ROUNDS; r++) runs.push(await batch(url, init));
  const ms = runs.map((r) => r.ms).sort((a, b) => a - b);
  const median = ms[Math.floor(ms.length / 2)];
  const conns = Math.max(...runs.map((r) => r.conns));
  const line =
    `BENCH ${name.padEnd(30)} ${BATCH} sequential x ${ROUNDS}: median=${fmt(median)}ms ` +
    `(${fmt(median / BATCH)}ms/request) min=${fmt(ms[0])}ms max=${fmt(ms[ms.length - 1])}ms ` +
    `connections/batch<=${conns}`;
  console.log(line);
}

describe("bench: sequential requests to one origin", () => {
  it("https-proxy -> https (TLS in TLS)", async () => {
    await bench("https-proxy -> https", ECHOS, { proxy: HTTPS_PROXY, proxyTls: { ca: CA }, tls: { ca: CA } });
  });

  it("socks5 -> https", async () => {
    await bench("socks5 -> https", ECHOS, { proxy: SOCKS, tls: { ca: CA } });
  });

  it("http-proxy -> http (absolute form)", async () => {
    await bench("http-proxy -> http", ECHO, { proxy: HTTP_PROXY });
  });

  it("direct core -> https", async () => {
    await bench("direct core -> https", ECHOS, { tls: { ca: CA } });
  });
});
