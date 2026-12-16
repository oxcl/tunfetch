import { tunfetch } from "tunfetch-wasm";

// Set the proxy with: npx wrangler secret put PROXY_URL
// e.g. socks5://user:pass@proxy.example.com:1080 or http://user:pass@proxy.example.com:8080
export default {
  async fetch(request, env) {
    const res = await tunfetch("https://ipv4.icanhazip.com/", { proxy: env.PROXY_URL });
    const ip = (await res.text()).trim();
    return new Response(`status ${res.status}, egress IP seen by the target: ${ip}\n`);
  },
};
