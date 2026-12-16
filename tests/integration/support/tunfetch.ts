// Typed access to the built package (crates/tunfetch/pkg, produced by
// crates/tunfetch/build.sh). Tests import tunfetch from here so the public
// API they are written against is spelled out in one place.
import * as pkg from "../../../crates/tunfetch/pkg/tunfetch";

export interface TlsOptions {
  /** Extra trusted root(s), PEM. */
  ca?: string | string[];
  /** Verify the peer certificate (default true). */
  rejectUnauthorized?: boolean;
}

export interface TunfetchInit extends RequestInit {
  /** http://, https:// or socks5:// proxy URL, credentials in the userinfo. */
  proxy?: string;
  /** TLS settings for https:// targets. */
  tls?: TlsOptions;
  /** TLS settings for the connection to an https:// proxy. */
  proxyTls?: TlsOptions;
}

export type FetchLike = (input: string | URL | Request, init?: TunfetchInit) => Promise<Response>;

export const tunfetch = (pkg as unknown as { tunfetch: FetchLike }).tunfetch;
