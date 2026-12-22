import { tunfetch } from "tunfetch-wasm";

// Try several proxies in random order: a proxy that is down, too slow or answers with a server
// error is skipped, and the next one is used. Only use this for requests that are safe to repeat
// (GET and other idempotent requests).
async function fetchViaAnyProxy(url, proxies, { timeoutMs = 5000, ...init } = {}) {
  const order = [...proxies].sort(() => Math.random() - 0.5);
  let lastError = new Error("no proxies configured");

  for (const proxy of order) {
    try {
      const res = await tunfetch(url, { ...init, proxy, signal: AbortSignal.timeout(timeoutMs) });
      if (res.status < 500) return res;
      await res.body?.cancel(); // release the connection before trying the next proxy
      lastError = new Error(`${new URL(proxy).hostname} answered ${res.status}`);
    } catch (err) {
      lastError = err; // refused, timed out, bad credentials, ...
    }
  }
  throw lastError;
}

export default {
  async fetch(request, env) {
    const proxies = env.PROXY_LIST.split(",").map((p) => p.trim()).filter(Boolean);
    try {
      const res = await fetchViaAnyProxy("https://ipv4.icanhazip.com/", proxies);
      return new Response(`egress IP: ${(await res.text()).trim()}\n`);
    } catch (err) {
      return new Response(`all proxies failed: ${err.message}\n`, { status: 502 });
    }
  },
};
