// GET /?token=...  → runs tunfetch through every proxy scheme against http and https targets.
import { tunfetch } from "tunfetch-wasm";

const IP_RE = /\b(\d{1,3}(?:\.\d{1,3}){3})\b/;

async function run(name, fn) {
  const t0 = Date.now();
  try {
    const res = await fn();
    const text = await res.text();
    return { name, ok: true, ms: Date.now() - t0, status: res.status, url: res.url, redirected: res.redirected,
      egressIp: (text.match(IP_RE) || [])[1] ?? null, sample: text.slice(0, 80) };
  } catch (e) {
    return { name, ok: false, ms: Date.now() - t0, error: `${e?.name}: ${e?.message}` };
  }
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (!env.PROBE_TOKEN || url.searchParams.get("token") !== env.PROBE_TOKEN) return new Response("forbidden", { status: 403 });
    const hp = env.PROXY_HOSTPORT, auth = env.PROXY_AUTH;
    const proxies = { http: `http://${auth}@${hp}`, socks5: `socks5://${auth}@${hp}` };
    const cases = [
      ["native direct https", () => tunfetch("https://ipv4.webshare.io/")],
    ];
    for (const [scheme, proxy] of Object.entries(proxies)) {
      cases.push([`${scheme} proxy → http target`, () => tunfetch("http://ipv4.webshare.io/", { proxy })]);
      cases.push([`${scheme} proxy → https target`, () => tunfetch("https://ipv4.webshare.io/", { proxy })]);
      cases.push([`${scheme} proxy → https CF-hosted target`, () => tunfetch("https://api.ipify.org/?format=json", { proxy })]);
      cases.push([`${scheme} proxy → POST json https`, () => tunfetch("https://httpbin.org/post", { proxy, method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ hello: "world" }) })]);
      cases.push([`${scheme} proxy → redirect https→https`, () => tunfetch("https://httpbin.org/redirect/2", { proxy })]);
      cases.push([`${scheme} proxy → gzip`, () => tunfetch("https://httpbin.org/gzip", { proxy })]);
      cases.push([`${scheme} proxy → big page (with UA)`, () => tunfetch("https://www.wikipedia.org/", { proxy, headers: { "user-agent": "tunfetch-check/1.0 (test)" } })]);
      cases.push([`${scheme} proxy → 5MB download`, async () => {
        const res = await tunfetch("https://speed.cloudflare.com/__down?bytes=5000000", { proxy });
        let n = 0; for await (const c of res.body) n += c.byteLength;
        return new Response(`downloaded ${n} bytes`, { status: res.status });
      }]);
      cases.push([`${scheme} proxy → abort via timeout`, async () => {
        try { await tunfetch("https://httpbin.org/delay/5", { proxy, signal: AbortSignal.timeout(500) }); return new Response("not aborted!", { status: 599 }); }
        catch (e) { return new Response(`rejected with ${e.name}`, { status: 299 }); }
      }]);
      cases.push([`${scheme} proxy → manual redirect`, async () => {
        const res = await tunfetch("https://httpbin.org/redirect-to?url=/get&status_code=302", { proxy, redirect: "manual" });
        return new Response(`location=${res.headers.get("location")}`, { status: res.status });
      }]);
    }
    const only = url.searchParams.get("only");
    const results = [];
    for (const [name, fn] of cases) if (!only || name.includes(only)) results.push(await run(name, fn));
    return Response.json(results, { headers: { "cache-control": "no-store" } });
  },
};
