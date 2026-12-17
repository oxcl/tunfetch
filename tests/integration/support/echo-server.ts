// A small Node HTTP(S) server started by global-setup.ts (Node only, never
// imported by tests). Unlike httpbin (nginx in front, which refuses chunked
// request bodies and re-frames what it forwards), it reports exactly how a
// request arrived: its framing (Content-Length / chunked), its size and hash,
// and which TCP connection carried it (to observe keep-alive reuse).
//
// Endpoints (any method):
//   /echo                 JSON description of the request (see `describe`)
//   /redirect/<code>      reads the body, then <code> with Location: ?to= (default /echo)
//   /conn                 tiny response for keep-alive tests; query options:
//                           close=1    send `Connection: close`
//                           chunked=1  chunked response body
//                           gzip=1     gzip-encoded body
//                           status=N   response status (e.g. 204)
//                           size=N     body of N bytes
//   /stats                { connections: <accepted so far> }
//
// Every response carries `X-Conn-Id` (per-server connection number) and
// `X-Conn-Request` (index of the request on that connection, from 1).
import { createHash } from "node:crypto";
import http from "node:http";
import https from "node:https";
import type { Socket } from "node:net";
import { gzipSync } from "node:zlib";

type Server = http.Server | https.Server;

export function startEchoServer(port: number, tls?: { key: string; cert: string }): Promise<Server> {
  const ids = new WeakMap<Socket, { id: number; requests: number }>();
  let connections = 0;

  const handler = (req: http.IncomingMessage, res: http.ServerResponse) => {
    const socket = req.socket;
    let conn = ids.get(socket);
    if (!conn) {
      conn = { id: ++connections, requests: 0 };
      ids.set(socket, conn);
    }
    conn.requests += 1;
    res.setHeader("X-Conn-Id", String(conn.id));
    res.setHeader("X-Conn-Request", String(conn.requests));

    const url = new URL(req.url ?? "/", "http://localhost");
    const hash = createHash("sha256");
    let size = 0;
    req.on("data", (chunk: Buffer) => {
      size += chunk.length;
      hash.update(chunk);
    });
    req.on("error", () => {});
    req.on("end", () => {
      const json = (status: number, body: unknown) => {
        res.writeHead(status, { "Content-Type": "application/json" });
        res.end(JSON.stringify(body));
      };
      const path = url.pathname;
      if (path === "/echo") {
        const headers: [string, string][] = [];
        for (let i = 0; i < req.rawHeaders.length; i += 2) {
          headers.push([req.rawHeaders[i].toLowerCase(), req.rawHeaders[i + 1]]);
        }
        const te = req.headers["transfer-encoding"];
        const cl = req.headers["content-length"];
        json(200, {
          method: req.method,
          path: url.pathname + url.search,
          framing: te ? "chunked" : cl !== undefined ? "content-length" : "none",
          contentLength: cl ?? null,
          transferEncoding: te ?? null,
          size,
          sha256: hash.digest("hex"),
          headers,
          conn: conn!.id,
        });
      } else if (path.startsWith("/redirect/")) {
        res.writeHead(Number(path.slice("/redirect/".length)), {
          Location: url.searchParams.get("to") ?? "/echo",
          "Content-Length": "0",
        });
        res.end();
      } else if (path === "/conn") {
        const status = Number(url.searchParams.get("status") ?? 200);
        const headers: Record<string, string> = {};
        if (url.searchParams.get("close") === "1") headers["Connection"] = "close";
        let body: Buffer = Buffer.from(
          url.searchParams.has("size") ? "x".repeat(Number(url.searchParams.get("size"))) : `conn ${conn!.id}`,
        );
        if (url.searchParams.get("gzip") === "1") {
          body = gzipSync(body);
          headers["Content-Encoding"] = "gzip";
        }
        if (status === 204 || status === 304 || req.method === "HEAD") {
          res.writeHead(status, headers);
          res.end();
        } else if (url.searchParams.get("chunked") === "1") {
          res.writeHead(status, headers); // no Content-Length: Node uses chunked
          const half = Math.ceil(body.length / 2);
          res.write(body.subarray(0, half));
          setTimeout(() => res.end(body.subarray(half)), 5);
        } else {
          headers["Content-Length"] = String(body.length);
          res.writeHead(status, headers);
          res.end(body);
        }
      } else if (path === "/stats") {
        json(200, { connections });
      } else {
        json(404, { error: "not found" });
      }
    });
  };

  const server: Server = tls ? https.createServer(tls, handler) : http.createServer(handler);
  // Long enough that idle keep-alive connections survive between test steps.
  server.keepAliveTimeout = 60_000;
  // Dual stack where available ("localhost" may resolve to 127.0.0.1 or ::1),
  // IPv4 only otherwise.
  const listen = (host: string) =>
    new Promise<Server>((resolve, reject) => {
      server.once("error", reject);
      server.listen({ port, host, ipv6Only: false }, () => {
        server.off("error", reject);
        resolve(server);
      });
    });
  return listen("::").catch((e) => {
    if (e?.code !== "EAFNOSUPPORT" && e?.code !== "EADDRNOTAVAIL") throw e;
    return listen("0.0.0.0");
  });
}
