import { tunfetch } from "tunfetch-wasm";

// A gateway: every request to this Worker is forwarded to ORIGIN_URL through the proxy, so the
// origin only ever sees the proxy's IP address. Request and response bodies are streamed, so
// large uploads and downloads pass through without being held in memory.
export default {
  async fetch(request, env) {
    const incoming = new URL(request.url);
    const target = new URL(incoming.pathname + incoming.search, env.ORIGIN_URL);

    return tunfetch(target, {
      method: request.method,
      headers: request.headers,
      body: request.body,
      redirect: "manual", // hand redirects back to the client untouched
      proxy: env.PROXY_URL,
      signal: request.signal,
    });
  },
};
