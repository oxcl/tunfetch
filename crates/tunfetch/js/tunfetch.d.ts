/** TLS settings for the target server or for an `https://` proxy. */
export interface TunfetchTlsOptions {
  /** Extra trusted CA certificate(s), PEM encoded. */
  ca?: string | string[];
  /** Verify the peer certificate (default `true`). */
  rejectUnauthorized?: boolean;
}

export interface TunfetchInit extends RequestInit {
  /**
   * Proxy URL: `http://`, `https://` or `socks5://`, with optional
   * percent-encoded `user:pass@` credentials.
   */
  proxy?: string;
  /** TLS settings for `https://` targets (uses the built-in TLS stack). */
  tls?: TunfetchTlsOptions;
  /** TLS settings for the connection to an `https://` proxy. */
  proxyTls?: TunfetchTlsOptions;
  /** Also supports `"error"` (Workers fetch() does not). */
  redirect?: "follow" | "manual" | "error";
}

/**
 * Drop-in replacement for `fetch()`. Without `proxy`/`tls` it delegates to
 * the native `fetch()`.
 */
export function tunfetch(input: string | URL | Request, init?: TunfetchInit): Promise<Response>;

export default tunfetch;
