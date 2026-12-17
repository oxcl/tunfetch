import { readFileSync } from "node:fs";
import path from "node:path";
import { GenericContainer, Wait, type StartedTestContainer } from "testcontainers";
import type { TestProject } from "vitest/node";
import { PORTS, CREDENTIALS } from "./config";
import { startEchoServer } from "./support/echo-server";

declare module "vitest" {
  interface ProvidedContext {
    /** http://localhost:18080 */
    httpbinUrl: string;
    /** https://localhost:18443 (served with the test CA, see certs/) */
    httpsbinUrl: string;
    /** http://127.0.0.1:18080, a second origin for cross-origin redirects */
    httpbinAltUrl: string;
    /** https://127.0.0.1:18443 */
    httpsbinAltUrl: string;
    /** https://localhost:443, same httpbin; for the restricted squid */
    httpsbin443Url: string;
    /** PEM of the test root CA that signed the httpbin and gost certs */
    testCaPem: string;
    /** PEM of an unrelated CA that does NOT validate the test certs */
    otherCaPem: string;
    /** squid, no auth */
    httpProxyOpen: string;
    /** squid, basic auth (CREDENTIALS.squid), URL without credentials */
    httpProxyBasicAuth: string;
    /** squid, CONNECT only allowed to port 443 */
    httpProxyRestricted: string;
    /** gost SOCKS5, no auth */
    socks5ProxyOpen: string;
    /** gost SOCKS5 with user/pass (CREDENTIALS.socks5), URL without credentials */
    socks5ProxyAuth: string;
    /** gost HTTP proxy over TLS with basic auth (CREDENTIALS.httpsProxy), URL without credentials */
    httpsProxyAuth: string;
    /** Node echo server (support/echo-server.ts): http://localhost:18090 */
    echoUrl: string;
    /** the same echo server over TLS (test CA): https://localhost:18493 */
    echosUrl: string;
    /** value of TUNFETCH_MODES (comma separated mode kinds/names), "" = all */
    modeFilter: string;
    /** TUNFETCH_PARITY_DUMP=1: parity suites log the native observations */
    parityDump: boolean;
    /** TUNFETCH_BENCH_N: iterations per benchmark case ("" = default) */
    benchIterations: string;
  }
}

const CERTS_DIR = path.join(__dirname, "certs");
const cert = (name: string) => path.join(CERTS_DIR, name);

// htpasswd entry for testuser:testpass
// Generated with: openssl passwd -apr1 -salt test testpass
const HTPASSWD_CONTENT = "testuser:$apr1$test$3.EOfz90RzUlDQhgH5YIr1";

let containers: StartedTestContainer[] = [];

function squid(configLines: string[], extraFiles: { content: string; target: string }[] = []) {
  return new GenericContainer("ubuntu/squid:5.2-22.04_beta")
    .withNetworkMode("host")
    .withCopyContentToContainer([
      { content: configLines.join("\n"), target: "/etc/squid/squid.conf" },
      ...extraFiles,
    ])
    .withWaitStrategy(Wait.forLogMessage(/Accepting HTTP Socket connections/))
    .start();
}

function gost(listen: string) {
  return new GenericContainer("gogost/gost")
    .withNetworkMode("host")
    .withCopyFilesToContainer([
      { source: cert("server.pem"), target: "/certs/server.pem" },
      { source: cert("server.key"), target: "/certs/server.key" },
    ])
    .withCommand(["-L", listen])
    .withWaitStrategy(Wait.forLogMessage(/listening on/))
    .start();
}

export default async function setup({ provide }: TestProject) {
  console.log("Starting containers...");

  // The image's entrypoint only generates self-signed certs when
  // /etc/nginx/ssl/{cert,key}.pem are missing; nginx.conf loads an RSA
  // (cert.pem) and an ECDSA (eccert.pem) certificate.
  const httpbinPromise = new GenericContainer("simonkowallik/httpbin:nginx")
    .withExposedPorts(
      { container: 80, host: PORTS.httpbinHttp },
      { container: 443, host: PORTS.httpbinHttps },
    )
    .withCopyFilesToContainer([
      { source: cert("server.pem"), target: "/etc/nginx/ssl/cert.pem" },
      { source: cert("server.key"), target: "/etc/nginx/ssl/key.pem" },
      { source: cert("server-ec.pem"), target: "/etc/nginx/ssl/eccert.pem" },
      { source: cert("server-ec.key"), target: "/etc/nginx/ssl/eckey.pem" },
      { source: cert("ca.pem"), target: "/etc/nginx/ssl/chain.pem" },
      { source: cert("dhparam.pem"), target: "/etc/nginx/ssl/dhparam.pem" },
    ])
    .start();

  const openProxyPromise = squid([
    `http_port ${PORTS.squidOpen}`,
    "acl all src all",
    "http_access allow all",
    "cache deny all",
  ]);

  const basicAuthProxyPromise = squid(
    [
      `http_port ${PORTS.squidBasicAuth}`,
      "auth_param basic program /usr/lib/squid/basic_ncsa_auth /etc/squid/passwd",
      "auth_param basic children 5",
      "auth_param basic realm Squid Proxy Server",
      "auth_param basic credentialsttl 2 hours",
      "acl authenticated proxy_auth REQUIRED",
      "http_access allow authenticated",
      "http_access deny all",
      "cache deny all",
    ],
    [{ content: HTPASSWD_CONTENT, target: "/etc/squid/passwd" }],
  );

  // http_access rules are first-match: the deny must come before the allow.
  const restrictedProxyPromise = squid([
    `http_port ${PORTS.squidRestricted}`,
    "acl SSL_ports port 443",
    "acl CONNECT method CONNECT",
    "http_access deny CONNECT !SSL_ports",
    "acl all src all",
    "http_access allow all",
    "cache deny all",
  ]);

  const socksOpenPromise = gost(`socks5://:${PORTS.socks5Open}`);
  const s = CREDENTIALS.socks5;
  const socksAuthPromise = gost(`socks5://${s.user}:${s.pass}@:${PORTS.socks5Auth}`);
  const h = CREDENTIALS.httpsProxy;
  const httpsProxyPromise = gost(
    `https://${h.user}:${h.pass}@:${PORTS.httpsProxyAuth}?certFile=/certs/server.pem&keyFile=/certs/server.key`,
  );

  // A container port can only be published once, so host port 443 is a plain
  // TCP forwarder to httpbin's TLS port.
  const httpbin443Promise = gost(`tcp://:${PORTS.httpbinHttps443}/127.0.0.1:${PORTS.httpbinHttps}`);

  const results = await Promise.allSettled([
    httpbin443Promise,
    httpbinPromise,
    openProxyPromise,
    basicAuthProxyPromise,
    restrictedProxyPromise,
    socksOpenPromise,
    socksAuthPromise,
    httpsProxyPromise,
  ]);
  containers = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
  const echoResults = await Promise.allSettled([
    startEchoServer(PORTS.echoHttp),
    startEchoServer(PORTS.echoHttps, {
      key: readFileSync(cert("server.key"), "utf8"),
      cert: readFileSync(cert("server.pem"), "utf8"),
    }),
  ]);
  const echoServers = echoResults.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
  const failed = [...results, ...echoResults].find((r): r is PromiseRejectedResult => r.status === "rejected");
  const stopEchoServers = () =>
    Promise.all(
      echoServers.map((s) => new Promise((resolve) => {
        s.closeAllConnections();
        s.close(resolve);
      })),
    );
  if (failed) {
    await Promise.all([...containers.map((c) => c.stop()), stopEchoServers()]);
    throw failed.reason;
  }

  const httpbinUrl = `http://localhost:${PORTS.httpbinHttp}`;
  console.log(`httpbin running at ${httpbinUrl}`);

  provide("httpbinUrl", httpbinUrl);
  provide("httpsbinUrl", `https://localhost:${PORTS.httpbinHttps}`);
  provide("httpbinAltUrl", `http://127.0.0.1:${PORTS.httpbinHttp}`);
  provide("httpsbinAltUrl", `https://127.0.0.1:${PORTS.httpbinHttps}`);
  provide("httpsbin443Url", `https://localhost:${PORTS.httpbinHttps443}`);
  provide("testCaPem", readFileSync(cert("ca.pem"), "utf8"));
  provide("otherCaPem", readFileSync(cert("other-ca.pem"), "utf8"));
  provide("httpProxyOpen", `http://localhost:${PORTS.squidOpen}`);
  provide("httpProxyBasicAuth", `http://localhost:${PORTS.squidBasicAuth}`);
  provide("httpProxyRestricted", `http://localhost:${PORTS.squidRestricted}`);
  provide("socks5ProxyOpen", `socks5://localhost:${PORTS.socks5Open}`);
  provide("socks5ProxyAuth", `socks5://localhost:${PORTS.socks5Auth}`);
  provide("httpsProxyAuth", `https://localhost:${PORTS.httpsProxyAuth}`);
  provide("echoUrl", `http://localhost:${PORTS.echoHttp}`);
  provide("echosUrl", `https://localhost:${PORTS.echoHttps}`);
  provide("modeFilter", process.env.TUNFETCH_MODES ?? "");
  provide("parityDump", process.env.TUNFETCH_PARITY_DUMP === "1");
  provide("benchIterations", process.env.TUNFETCH_BENCH_N ?? "");

  return async () => {
    console.log("Stopping containers...");
    await Promise.all([...containers.map((c) => c.stop()), stopEchoServers()]);
  };
}
