// The test worker. Tests call it through `SELF.fetch()` (cloudflare:test),
// which runs its handler as a separate incoming request, in its own request
// context, in the same isolate as the tests.
//
//   /forward   forwards the incoming request (method, headers, body stream)
//              to the URL in `x-forward-to`, like a proxying Worker would:
//              `tunfetch(new Request(url, request), options)` with the options
//              JSON in `x-tunfetch-options`, or native fetch() without it.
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
    return new Response("OK");
  },
};
