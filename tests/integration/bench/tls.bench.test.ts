// TLS cost benchmark. Not part of the normal run; run with
//
//   TUNFETCH_BENCH=1 flock /tmp/tunfetch-integration.lock \
//     npx vitest run --config tests/integration/vitest.config.ts
//
// Timings are wall-clock in local workerd (clocks only advance across I/O),
// including localhost network and server time, so compare runs relative to
// each other and to the plain-HTTP baselines, not as absolute CPU numbers.
// Connections are only reused within one incoming request, so each timed
// request runs as its own incoming request (through the test worker's
// /sequence endpoint) and opens a fresh connection: "handshake" rows are
// dominated by the TLS handshake(s). The incoming-request overhead is in
// every row, including the plain-HTTP baselines. (See keepalive.bench.test.ts
// for reused connections.)
/// <reference types="@cloudflare/vitest-pool-workers/types" />
import { describe, it, expect, inject } from "vitest";
import { SELF } from "cloudflare:test";
import { CREDENTIALS, PORTS, withCredentials } from "../config";
import { tunfetch, type TunfetchInit } from "../support/tunfetch";

const CA = inject("testCaPem");
const SOCKS = inject("socks5ProxyOpen");
const HTTPS_PROXY = withCredentials(
  inject("httpsProxyAuth"),
  CREDENTIALS.httpsProxy.user,
  CREDENTIALS.httpsProxy.pass,
);
const HTTP = inject("httpbinUrl"); // http://localhost:18080
const HTTPS_EC = inject("httpsbinUrl"); // nginx picks its ECDSA P-256 cert for rustls
// gost's TLS listener (RSA 2048 cert). Spoken to as an origin it answers a
// plain GET with a small error response, which is all a handshake needs.
const HTTPS_RSA = `https://localhost:${PORTS.httpsProxyAuth}`;

const N = Number(inject("benchIterations")) || 20;
const BULK_BYTES = 4 * 1024 * 1024;

const now = () => performance.now();

function stats(samples: number[]) {
  const sorted = [...samples].sort((a, b) => a - b);
  const median = sorted[Math.floor(sorted.length / 2)];
  const mean = samples.reduce((a, b) => a + b, 0) / samples.length;
  return { first: samples[0], median, mean, min: sorted[0], max: sorted[sorted.length - 1] };
}

const fmt = (n: number) => n.toFixed(1).padStart(7);
const results: string[] = [];

function report(name: string, samples: number[]) {
  const s = stats(samples);
  const line =
    `BENCH ${name.padEnd(36)} n=${String(samples.length).padStart(3)} first=${fmt(s.first)}ms ` +
    `median=${fmt(s.median)}ms mean=${fmt(s.mean)}ms min=${fmt(s.min)}ms max=${fmt(s.max)}ms`;
  results.push(line);
  console.log(line);
}

/** One tunfetch() call in a fresh incoming request (so a fresh connection). */
async function inFreshRequest(url: string, init: TunfetchInit) {
  const res = await SELF.fetch("http://worker/sequence", {
    method: "POST",
    body: JSON.stringify({ url, n: 1, options: init }),
  });
  expect(res.status).toBe(200);
  const { statuses } = (await res.json()) as { statuses: number[] };
  return statuses[0];
}

async function timeRequests(name: string, url: string, init: TunfetchInit, n = N) {
  const samples: number[] = [];
  for (let i = 0; i < n; i++) {
    const t0 = now();
    const status = await inFreshRequest(url, init);
    samples.push(now() - t0);
    expect(status).toBeGreaterThan(0);
  }
  report(name, samples);
}

describe("bench: TLS handshake (sequential requests, fresh connection each)", () => {
  it("socks5 -> http (baseline, no TLS)", async () => {
    await timeRequests("socks5 -> http /get", `${HTTP}/get`, { proxy: SOCKS });
  });

  it("socks5 -> https ECDSA", async () => {
    await timeRequests("socks5 -> https(ECDSA) /get", `${HTTPS_EC}/get`, { proxy: SOCKS, tls: { ca: CA } });
  });

  it("socks5 -> https RSA", async () => {
    await timeRequests("socks5 -> https(RSA) gost", `${HTTPS_RSA}/`, { proxy: SOCKS, tls: { ca: CA } });
  });

  it("direct core -> https ECDSA", async () => {
    await timeRequests("direct core -> https(ECDSA) /get", `${HTTPS_EC}/get`, { tls: { ca: CA } });
  });

  it("socks5 -> https ECDSA, rejectUnauthorized:false", async () => {
    await timeRequests("socks5 -> https(ECDSA) insecure", `${HTTPS_EC}/get`, {
      proxy: SOCKS,
      tls: { rejectUnauthorized: false },
    });
  });

  it("https proxy (RSA) -> http", async () => {
    await timeRequests("https-proxy(RSA) -> http /get", `${HTTP}/get`, {
      proxy: HTTPS_PROXY,
      proxyTls: { ca: CA },
    });
  });

  it("https proxy (RSA) -> https ECDSA (TLS in TLS)", async () => {
    await timeRequests("https-proxy(RSA) -> https(ECDSA)", `${HTTPS_EC}/get`, {
      proxy: HTTPS_PROXY,
      proxyTls: { ca: CA },
      tls: { ca: CA },
    });
  });
});

describe("bench: bulk transfer", () => {
  // httpbin caps /bytes and /stream-bytes at 100 KiB, so bulk data goes
  // through /anything, which echoes the request body back: BULK_BYTES up and
  // about BULK_BYTES down per request.
  const payload = "a".repeat(BULK_BYTES);
  const runs = Math.max(3, Math.ceil(N / 4));

  async function bulk(name: string, base: string, init: TunfetchInit) {
    const samples: number[] = [];
    let down = 0;
    for (let i = 0; i < runs; i++) {
      const t0 = now();
      const res = await tunfetch(`${base}/anything`, {
        ...init,
        method: "POST",
        headers: { "content-type": "text/plain" },
        body: payload,
      });
      let chunks = 0;
      let size = 0;
      const reader = res.body!.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks++;
        size += value.byteLength;
      }
      const body = { byteLength: size };
      samples.push(now() - t0);
      if (i === 0) console.log(`BENCH ${name}: ${chunks} body chunks, avg ${(size / chunks / 1024).toFixed(1)} KiB`);
      expect(res.status).toBe(200);
      down = body.byteLength;
    }
    report(name, samples);
    const s = stats(samples);
    const mb = (BULK_BYTES + down) / 1e6;
    const line = `BENCH ${name.padEnd(36)} ${(mb / (s.median / 1000)).toFixed(2)} MB/s (${mb.toFixed(1)} MB up+down, median)`;
    results.push(line);
    console.log(line);
    return s.median;
  }

  it("socks5 bulk http vs https", async () => {
    await bulk("bulk native fetch -> http (ref)", HTTP, {});
    const http = await bulk("bulk socks5 -> http", HTTP, { proxy: SOCKS });
    const https = await bulk("bulk socks5 -> https(ECDSA)", HTTPS_EC, { proxy: SOCKS, tls: { ca: CA } });
    const mb = (2 * BULK_BYTES) / 1e6;
    const line = `BENCH TLS overhead per MB (https - http):    ${((https - http) / mb).toFixed(1)} ms/MB`;
    results.push(line);
    console.log(line);
  });

  it("summary", () => {
    console.log(`\n${results.join("\n")}\n`);
  });
});
