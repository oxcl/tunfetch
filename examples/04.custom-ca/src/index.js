import { tunfetch } from "tunfetch-wasm";

// Reach an HTTPS service whose certificate is signed by your own certificate authority, through an
// HTTPS proxy that uses its own CA as well. Your CAs are trusted in addition to the built-in
// Mozilla root list, and certificates are still fully verified.
export default {
  async fetch(request, env) {
    const res = await tunfetch(env.INTERNAL_URL, {
      proxy: env.PROXY_URL,
      tls: { ca: env.INTERNAL_CA_PEM }, // for the service behind the proxy
      proxyTls: { ca: env.PROXY_CA_PEM }, // for the connection to the https:// proxy itself
    });
    return new Response(`${res.status} ${await res.text()}`);
  },
};
