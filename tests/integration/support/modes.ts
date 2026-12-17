// The mode matrix: every way tunfetch can perform a request, crossed with
// http and https targets where meaningful.
//
//   direct           no proxy/tls options -> tunfetch delegates to native fetch
//   direct-tls-core  only `tls` given     -> Rust core, direct TLS connection
//   http-proxy       squid (plain HTTP proxy)
//   https-proxy      gost HTTP proxy over TLS, with basic auth
//   socks5-proxy     gost SOCKS5, with user/pass
//
// https targets use httpbin's TLS port with `tls.ca` = the test CA. The
// `direct` mode only has an http target: native fetch does not trust the
// test CA.
//
// Use with describe.each so test names carry the mode:
//
//   describe.each(MODES)("$name", (mode) => {
//     it("...", async () => { const res = await mode.fetch(`${mode.base}/get`); });
//   });
//
// Set TUNFETCH_MODES (comma separated kinds or names, e.g.
// "direct,socks5-proxy") to run a subset.
import { inject } from "vitest";
import { CREDENTIALS, withCredentials } from "../config";
import { tunfetch, type FetchLike, type TunfetchInit } from "./tunfetch";

export type ModeKind = "direct" | "direct-tls-core" | "http-proxy" | "https-proxy" | "socks5-proxy";
export type TargetScheme = "http" | "https";
export type ModeOptions = Pick<TunfetchInit, "proxy" | "tls" | "proxyTls">;

export interface Mode {
  /** e.g. "socks5-proxy -> https" */
  name: string;
  kind: ModeKind;
  target: TargetScheme;
  /** httpbin base URL for this mode (http://localhost:18080 or https://localhost:18443) */
  base: string;
  /** the same httpbin on a different origin (127.0.0.1) */
  altBase: string;
  /**
   * The Node echo server (support/echo-server.ts) for this mode: reports the
   * request framing and the connection it arrived on.
   */
  echoBase: string;
  /** the options this mode adds to every request */
  options: ModeOptions;
  /**
   * True when requests go in absolute-form to an http(s) proxy (http target
   * through an http/https proxy). Connection failures to the target are then
   * reported by the proxy as a 5xx response instead of a network error.
   */
  absoluteForm: boolean;
  /** tunfetch with this mode's options merged into init */
  fetch: FetchLike;
}

export const CA = inject("testCaPem");
const tlsCa = { ca: CA };

const HTTP = { base: inject("httpbinUrl"), altBase: inject("httpbinAltUrl"), echoBase: inject("echoUrl") };
const HTTPS = { base: inject("httpsbinUrl"), altBase: inject("httpsbinAltUrl"), echoBase: inject("echosUrl") };

export const PROXIES = {
  http: inject("httpProxyOpen"),
  https: withCredentials(
    inject("httpsProxyAuth"),
    CREDENTIALS.httpsProxy.user,
    CREDENTIALS.httpsProxy.pass,
  ),
  socks5: withCredentials(inject("socks5ProxyAuth"), CREDENTIALS.socks5.user, CREDENTIALS.socks5.pass),
};

function mode(kind: ModeKind, target: TargetScheme, proxyOptions: ModeOptions): Mode {
  const urls = target === "https" ? HTTPS : HTTP;
  const options: ModeOptions = { ...proxyOptions, ...(target === "https" ? { tls: tlsCa } : {}) };
  return {
    name: `${kind} -> ${target}`,
    kind,
    target,
    ...urls,
    options,
    absoluteForm: target === "http" && (kind === "http-proxy" || kind === "https-proxy"),
    fetch: (input, init) => tunfetch(input, { ...init, ...options }),
  };
}

export const ALL_MODES: Mode[] = [
  mode("direct", "http", {}),
  mode("direct-tls-core", "https", {}),
  mode("http-proxy", "http", { proxy: PROXIES.http }),
  mode("http-proxy", "https", { proxy: PROXIES.http }),
  mode("https-proxy", "http", { proxy: PROXIES.https, proxyTls: tlsCa }),
  mode("https-proxy", "https", { proxy: PROXIES.https, proxyTls: tlsCa }),
  mode("socks5-proxy", "http", { proxy: PROXIES.socks5 }),
  mode("socks5-proxy", "https", { proxy: PROXIES.socks5 }),
];

const filter = inject("modeFilter")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);

/** ALL_MODES, narrowed by TUNFETCH_MODES if set. */
export const MODES: Mode[] = filter.length
  ? ALL_MODES.filter((m) => filter.includes(m.kind) || filter.includes(m.name))
  : ALL_MODES;

export const HTTP_TARGET_MODES = MODES.filter((m) => m.target === "http");
export const HTTPS_TARGET_MODES = MODES.filter((m) => m.target === "https");
/** Modes that go through the Rust core (everything but `direct`). */
export const CORE_MODES = MODES.filter((m) => m.kind !== "direct");

/** http:// or https:// proxy: plain-http URLs are sent to it in absolute-form. */
export const isHttpProxy = (m: Mode) => m.kind === "http-proxy" || m.kind === "https-proxy";

/** Native Workers fetch, typed like tunfetch (custom keys are ignored by it). */
export const nativeFetch: FetchLike = (input, init) => fetch(input, init);
