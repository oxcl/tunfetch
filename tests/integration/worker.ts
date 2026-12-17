// The test worker. Tests call it through `SELF.fetch()` (cloudflare:test),
// which runs its handler as a separate incoming request, in its own request
// context, in the same isolate as the tests.
//
//   /forward   forwards the incoming request (method, headers, body stream)
//              to the URL in `x-forward-to`, like a proxying Worker would:
//              `tunfetch(new Request(url, request), options)` with the options
//              JSON in `x-tunfetch-options`, or native fetch() without it.
//   /sequence  POST { url, n, options }: n sequential tunfetch(url, options)
//              calls (bodies read), answers { conns: [X-Conn-Id...], statuses };
//              each call to it is a separate incoming request (own
//              connections).
//   /upload    POST { url, options }: one tunfetch(url, { method: "POST",
//              ...options }) call with a streamed body ("hello", which cannot
//              be resent), answers { status, body }, or { error } when it
//              rejects.
import { tunfetch } from "../../crates/tunfetch/pkg/tunfetch";

const FORWARD_HEADERS = ["x-forward-to", "x-tunfetch-options"];

export default {
  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname === "/forward") {
      const target = request.headers.get("x-forward-to")!;
      const options = request.headers.get("x-tunfetch-options");
      const forwarded = new Request(target, request);
      for (const name of FORWARD_HEADERS) forwarded.headers.delete(name);
      return options ? tunfetch(forwarded, JSON.parse(options)) : fetch(forwarded);
    }
    if (url.pathname === "/sequence") {
      const { url: target, n, options } = (await request.json()) as { url: string; n: number; options: object };
      const conns: (string | null)[] = [];
      const statuses: number[] = [];
      for (let i = 0; i < n; i++) {
        const res = await tunfetch(target, options);
        await res.arrayBuffer();
        statuses.push(res.status);
        conns.push(res.headers.get("x-conn-id"));
      }
      return Response.json({ conns, statuses });
    }
    if (url.pathname === "/upload") {
      const { url: target, options } = (await request.json()) as { url: string; options: object };
      const body = new ReadableStream({
        start(controller) {
          controller.enqueue(new TextEncoder().encode("hello"));
          controller.close();
        },
      });
      try {
        const res = await tunfetch(target, { ...options, method: "POST", body, duplex: "half" } as RequestInit);
        return Response.json({ status: res.status, body: await res.text() });
      } catch (e) {
        return Response.json({ error: String(e) });
      }
    }
    return new Response("OK");
  },
};
