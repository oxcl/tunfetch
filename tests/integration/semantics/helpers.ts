import { inject } from "vitest";
import { tunfetch } from "../../../crates/tunfetch/pkg/tunfetch";

// Until direct core requests to https targets are possible, the Rust core is
// exercised through the open HTTP proxy (squid, CONNECT tunnel).
export const HTTPBIN = inject("httpbinUrl") ?? "http://localhost:18080";
export const PROXY = inject("httpProxyOpen") ?? "http://localhost:3128";

/** tunfetch through the Rust core (proxy forces the core path). */
export function core(input: string | URL | Request, init: RequestInit & Record<string, unknown> = {}) {
  return tunfetch(input, { proxy: PROXY, ...init } as any);
}

/** Native Workers fetch, the reference behaviour. */
export function native(input: string | URL | Request, init?: RequestInit) {
  return fetch(input, init);
}

/** Run the same request natively and through the core. */
export async function both(input: () => string | URL | Request, init: () => RequestInit = () => ({})) {
  const [n, c] = await Promise.all([native(input(), init()), core(input(), init() as any)]);
  return { native: n, core: c };
}

export async function rejection(p: Promise<unknown>): Promise<any> {
  try {
    await p;
  } catch (e) {
    return e;
  }
  throw new Error("expected promise to reject");
}

export { tunfetch };
