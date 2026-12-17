// Static configuration of the integration test infrastructure, shared by
// global-setup.ts (Node) and the tests (workerd). Keep this file free of
// Node-only imports.
//
// All containers bind FIXED host ports, so integration runs from different
// checkouts collide; run them under `flock /tmp/tunfetch-integration.lock`.

export const PORTS = {
  // httpbin (simonkowallik/httpbin:nginx), published from the container.
  httpbinHttp: 18080,
  httpbinHttps: 18443,
  // TCP forwarder (gost, host networking) from 443 to httpbinHttps, so the
  // restricted squid (CONNECT only to port 443) has an https target.
  httpbinHttps443: 443,

  // squid (ubuntu/squid), host networking.
  squidOpen: 3128,
  squidBasicAuth: 3129,
  squidRestricted: 3130,

  // gost (gogost/gost), host networking.
  socks5Open: 1080,
  socks5Auth: 1081,
  httpsProxyAuth: 3131, // HTTP proxy spoken over TLS (test cert), with auth

  // Node echo server (support/echo-server.ts), started in global-setup.
  echoHttp: 18090,
  echoHttps: 18493,
} as const;

export const CREDENTIALS = {
  squid: { user: "testuser", pass: "testpass" },
  socks5: { user: "socksuser", pass: "sockspass" },
  httpsProxy: { user: "proxyuser", pass: "proxypass" },
} as const;

/** Returns `url` with `user:pass@` userinfo (percent-encoded) inserted. */
export function withCredentials(url: string, user: string, pass: string): string {
  const u = new URL(url);
  u.username = encodeURIComponent(user);
  u.password = encodeURIComponent(pass);
  // URL serialisation of non-special schemes (socks5:) keeps the authority as is.
  return u.toString().replace(/\/$/, "");
}
