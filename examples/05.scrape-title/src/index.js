import { tunfetch } from "tunfetch-wasm";

// tunfetch returns a standard Response, so everything that works on a fetch() response works here,
// for example HTMLRewriter: read the title and the links of a page, fetched through a proxy.
export default {
  async fetch(request, env) {
    const res = await tunfetch(env.TARGET_URL ?? "https://example.com/", {
      proxy: env.PROXY_URL,
      headers: { "user-agent": "tunfetch-example/1.0" },
    });

    let title = "";
    const links = [];
    await new HTMLRewriter()
      .on("title", { text: (chunk) => (title += chunk.text) })
      .on("a[href]", { element: (a) => links.push(a.getAttribute("href")) })
      .transform(res)
      .arrayBuffer(); // consuming the transformed response runs the handlers

    return Response.json({ status: res.status, url: res.url, title: title.trim(), links });
  },
};
