// First request in a fresh isolate (wasm functions compiled lazily on first
// use): an HTTPS request through the socks5 proxy. See tls.bench.test.ts.
import { it, inject } from "vitest";
import { tunfetch } from "../support/tunfetch";

it("cold: first request is socks5 -> https", async () => {
  const t0 = performance.now();
  const res = await tunfetch(`${inject("httpsbinUrl")}/get`, {
    proxy: inject("socks5ProxyOpen"),
    tls: { ca: inject("testCaPem") },
  });
  await res.arrayBuffer();
  const t1 = performance.now();
  const again = await tunfetch(`${inject("httpsbinUrl")}/get`, {
    proxy: inject("socks5ProxyOpen"),
    tls: { ca: inject("testCaPem") },
  });
  await again.arrayBuffer();
  console.log(`BENCH cold socks5 -> https: first=${(t1 - t0).toFixed(1)}ms second=${(performance.now() - t1).toFixed(1)}ms`);
});
