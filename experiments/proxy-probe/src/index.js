// Proxy capability probe for Cloudflare Workers.
//
// GET /?token=...                    run every probe
// GET /?token=...&only=a,b           run selected probes
// GET /?token=...&proxy=<url>        override the PROXY_URL secret (host:port + creds reused for all schemes)
//
// Every probe reports the egress IP seen by an IP-echo service so we can tell
// whether the request actually left through the proxy.

import { connect } from "cloudflare:sockets";
import net from "node:net";
import tls from "node:tls";
import https from "node:https";
import { SocksClient } from "socks";
import { HttpsProxyAgent } from "https-proxy-agent";
import { startTls as subtlsStartTls, TrustedCert } from "subtls";
import { makeTLSClient, setCryptoImplementation } from "@reclaimprotocol/tls";
import { webcryptoCrypto } from "@reclaimprotocol/tls/webcrypto";
import ROOTS_PEM from "./mozilla-roots.pem";

setCryptoImplementation(webcryptoCrypto);
let subtlsRoots;
const quietLogger = { trace() {}, debug() {}, info() {}, warn() {}, error() {} };

let TARGET_HOST = "ipv4.webshare.io";
const TIMEOUT_MS = 15000;

const enc = new TextEncoder();
const dec = new TextDecoder();

// ---------------------------------------------------------------- helpers

function concat(a, b) {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}

function indexOfSeq(buf, seq) {
  outer: for (let i = 0; i <= buf.length - seq.length; i++) {
    for (let j = 0; j < seq.length; j++) if (buf[i + j] !== seq[j]) continue outer;
    return i;
  }
  return -1;
}

const IP_RE = /\b(\d{1,3}(?:\.\d{1,3}){3})\b/;
const extractIp = (s) => (s.match(IP_RE) || [])[1] ?? null;

function withTimeout(p, ms = TIMEOUT_MS) {
  return Promise.race([
    p,
    new Promise((_, rej) => setTimeout(() => rej(new Error(`timeout after ${ms}ms`)), ms)),
  ]);
}

function basicAuth(u) {
  return "Basic " + btoa(`${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}`);
}

function httpGet(host, path = "/") {
  return `GET ${path} HTTP/1.1\r\nHost: ${host}\r\nUser-Agent: tunfetch-probe\r\nAccept: */*\r\nConnection: close\r\n\r\n`;
}

/** Buffered reader/writer over a cloudflare:sockets Socket. */
class Conn {
  constructor(sock) {
    this.sock = sock;
    this.attach();
    this.buf = new Uint8Array(0);
  }
  attach() {
    this.w = this.sock.writable.getWriter();
    this.r = this.sock.readable.getReader();
  }
  async write(b) {
    await this.w.write(typeof b === "string" ? enc.encode(b) : b);
  }
  async fill() {
    const { value, done } = await this.r.read();
    if (done) throw new Error("unexpected EOF");
    this.buf = concat(this.buf, value);
  }
  async readExact(n) {
    while (this.buf.length < n) await this.fill();
    const out = this.buf.slice(0, n);
    this.buf = this.buf.slice(n);
    return out;
  }
  async readHead() {
    for (;;) {
      const i = indexOfSeq(this.buf, [13, 10, 13, 10]);
      if (i >= 0) {
        const head = dec.decode(this.buf.slice(0, i));
        this.buf = this.buf.slice(i + 4);
        return head;
      }
      await this.fill();
    }
  }
  async readToEnd(max = 32768) {
    try {
      while (this.buf.length < max) await this.fill();
    } catch (e) {
      if (String(e) !== "Error: unexpected EOF") this.readError = String(e);
    }
    return dec.decode(this.buf);
  }
  /** Upgrade to TLS in place (socket must have been opened with secureTransport: "starttls"). */
  startTls(opts) {
    if (this.buf.length) throw new Error(`${this.buf.length} unread bytes before startTls`);
    this.w.releaseLock();
    this.r.releaseLock();
    this.sock = opts === undefined ? this.sock.startTls() : this.sock.startTls(opts);
    this.attach();
  }
  close() {
    try {
      this.sock.close();
    } catch {}
  }
}

/** Send a request over an already-tunnelled Conn and summarise the response. */
async function requestOver(conn, host, path = "/") {
  await conn.write(httpGet(host, path));
  const raw = await conn.readToEnd();
  const [head, ...rest] = raw.split("\r\n\r\n");
  const body = rest.join("\r\n\r\n");
  if (!raw && conn.readError) throw new Error(`read after tunnel failed: ${conn.readError}`);
  return { status: head.split("\r\n")[0], egressIp: extractIp(body), bodySample: body.slice(0, 120), readError: conn.readError };
}

// ------------------------------------------------- proxy handshakes (raw sockets)

async function httpConnectHandshake(conn, proxy, host, port) {
  let req = `CONNECT ${host}:${port} HTTP/1.1\r\nHost: ${host}:${port}\r\n`;
  if (proxy.username) req += `Proxy-Authorization: ${basicAuth(proxy)}\r\n`;
  await conn.write(req + "\r\n");
  const head = await conn.readHead();
  const status = head.split("\r\n")[0];
  if (!/^HTTP\/1\.[01] 200/.test(status)) throw new Error(`CONNECT rejected: ${status}`);
  return status;
}

async function socks5Handshake(conn, proxy, host, port) {
  const user = enc.encode(decodeURIComponent(proxy.username || ""));
  const pass = enc.encode(decodeURIComponent(proxy.password || ""));
  const methods = user.length ? [0x00, 0x02] : [0x00];
  await conn.write(new Uint8Array([0x05, methods.length, ...methods]));
  const [ver, method] = await conn.readExact(2);
  if (ver !== 0x05) throw new Error(`bad SOCKS version ${ver}`);
  if (method === 0x02) {
    await conn.write(new Uint8Array([0x01, user.length, ...user, pass.length, ...pass]));
    const [, st] = await conn.readExact(2);
    if (st !== 0x00) throw new Error(`SOCKS auth failed (status ${st})`);
  } else if (method !== 0x00) {
    throw new Error(`no acceptable SOCKS auth method (0x${method.toString(16)})`);
  }
  const h = enc.encode(host);
  await conn.write(new Uint8Array([0x05, 0x01, 0x00, 0x03, h.length, ...h, port >> 8, port & 0xff]));
  const [, rep, , atyp] = await conn.readExact(4);
  if (rep !== 0x00) throw new Error(`SOCKS CONNECT failed (reply ${rep})`);
  const addrLen = atyp === 0x01 ? 4 : atyp === 0x04 ? 16 : (await conn.readExact(1))[0];
  await conn.readExact(addrLen + 2);
  return "SOCKS5 tunnel established";
}

/** Open a raw tunnel to host:port through the proxy, using the given proxy scheme. */
async function openTunnel(proxy, scheme, host, port, { starttls = false } = {}) {
  const secureTransport = scheme === "https" ? "on" : starttls ? "starttls" : "off";
  const sock = connect({ hostname: proxy.hostname, port: Number(proxy.port) }, { secureTransport });
  const conn = new Conn(sock);
  const handshake =
    scheme === "socks5"
      ? await socks5Handshake(conn, proxy, host, port)
      : await httpConnectHandshake(conn, proxy, host, port);
  return { conn, handshake };
}

// ------------------------------------------------------------------ probes

function makeProbes(proxy, ctx) {
  const P = {};

  // ---- 1. native fetch()
  P.native_direct = async () => {
    const r = await fetch(`https://${TARGET_HOST}/`);
    const t = await r.text();
    return { status: r.status, egressIp: extractIp(t) };
  };

  P.native_fetch_proxy_option = async () => {
    // Not part of the Workers fetch API; checks whether it is silently ignored.
    const r = await fetch(`https://${TARGET_HOST}/`, { proxy: proxy.href });
    const t = await r.text();
    return { status: r.status, egressIp: extractIp(t) };
  };

  P.native_fetch_connect_method = async () => {
    const r = await fetch(`http://${proxy.host}/`, {
      method: "CONNECT",
      headers: { "Proxy-Authorization": basicAuth(proxy) },
    });
    return { status: r.status, body: (await r.text()).slice(0, 200) };
  };

  P.native_fetch_to_proxy_port = async () => {
    // Origin-form request aimed at the proxy with the target in Host.
    const r = await fetch(`http://${proxy.host}/`, {
      headers: { Host: TARGET_HOST, "Proxy-Authorization": basicAuth(proxy) },
    });
    const t = await r.text();
    return { status: r.status, egressIp: extractIp(t), bodySample: t.slice(0, 200) };
  };

  // ---- 2. raw cloudflare:sockets, HTTP proxy
  P.sock_http_absolute_form = async () => {
    const conn = new Conn(connect({ hostname: proxy.hostname, port: Number(proxy.port) }));
    try {
      await conn.write(
        `GET http://${TARGET_HOST}/ HTTP/1.1\r\nHost: ${TARGET_HOST}\r\nProxy-Authorization: ${basicAuth(proxy)}\r\nConnection: close\r\n\r\n`,
      );
      const raw = await conn.readToEnd();
      const [head, ...rest] = raw.split("\r\n\r\n");
      return { status: head.split("\r\n")[0], egressIp: extractIp(rest.join("")) };
    } finally {
      conn.close();
    }
  };

  for (const scheme of ["http", "socks5", "https"]) {
    // plain HTTP inside the tunnel
    P[`sock_${scheme}_tunnel_plain`] = async () => {
      const { conn, handshake } = await openTunnel(proxy, scheme, TARGET_HOST, 80);
      try {
        return { handshake, ...(await requestOver(conn, TARGET_HOST)) };
      } finally {
        conn.close();
      }
    };

    // TLS inside the tunnel via startTls(), with the target name for SNI/cert checks
    P[`sock_${scheme}_tunnel_tls_starttls`] = async () => {
      const { conn, handshake } = await openTunnel(proxy, scheme, TARGET_HOST, 443, { starttls: true });
      try {
        conn.startTls({ expectedServerHostname: TARGET_HOST });
        return { handshake, ...(await requestOver(conn, TARGET_HOST)) };
      } finally {
        conn.close();
      }
    };
  }

  // Diagnostic: startTls() toward a plaintext HTTP port. A real ClientHello sent through the
  // tunnel should provoke a plaintext "400 Bad Request" -> TLS error. A clean EOF means the
  // handshake never went through the tunnel.
  P.diag_starttls_into_port80 = async () => {
    const { conn, handshake } = await openTunnel(proxy, "http", TARGET_HOST, 80, { starttls: true });
    try {
      conn.startTls({ expectedServerHostname: TARGET_HOST });
      const opened = await conn.sock.opened.then((i) => i, (e) => ({ openedError: String(e) }));
      const closed = conn.sock.closed.then(() => "closed-ok", (e) => "closed-err: " + e);
      let writeErr = null;
      try { await conn.write(httpGet(TARGET_HOST)); } catch (e) { writeErr = String(e); }
      const body = await conn.readToEnd();
      return { handshake, opened, writeErr, readError: conn.readError, bytes: body.length, closed: await Promise.race([closed, new Promise((r) => setTimeout(() => r("pending"), 2000))]) };
    } finally {
      conn.close();
    }
  };

  // Same as above but without expectedServerHostname: does it verify against the proxy's name?
  P.sock_http_tunnel_tls_starttls_no_hostname = async () => {
    const { conn, handshake } = await openTunnel(proxy, "http", TARGET_HOST, 443, { starttls: true });
    try {
      conn.startTls();
      return { handshake, ...(await requestOver(conn, TARGET_HOST)) };
    } finally {
      conn.close();
    }
  };

  // Controls: TLS straight to the target, no proxy involved.
  P.ctrl_direct_tls_on = async () => {
    const conn = new Conn(connect({ hostname: TARGET_HOST, port: 443 }, { secureTransport: "on" }));
    try {
      const info = await conn.sock.opened;
      return { info, ...(await requestOver(conn, TARGET_HOST)) };
    } finally {
      conn.close();
    }
  };
  P.ctrl_direct_starttls = async () => {
    const conn = new Conn(connect({ hostname: TARGET_HOST, port: 443 }, { secureTransport: "starttls" }));
    try {
      await conn.sock.opened;
      conn.startTls({ expectedServerHostname: TARGET_HOST });
      const info = await conn.sock.opened.catch((e) => ({ openedError: String(e) }));
      return { info, ...(await requestOver(conn, TARGET_HOST)) };
    } finally {
      conn.close();
    }
  };

  // ---- 3b. userland TLS libraries inside a raw tunnel
  for (const scheme of ["http", "socks5"]) {
    P[`lib_subtls_over_${scheme}`] = async () => {
      subtlsRoots ??= await TrustedCert.databaseFromPEM(ROOTS_PEM);
      const { conn, handshake } = await openTunnel(proxy, scheme, TARGET_HOST, 443);
      try {
        const read = async (n) => {
          try { return await conn.readExact(n); } catch { return undefined; }
        };
        const t0 = Date.now();
        const tlsConn = await subtlsStartTls(TARGET_HOST, subtlsRoots, read, (d) => conn.write(d));
        const handshakeMs = Date.now() - t0;
        await tlsConn.write(enc.encode(httpGet(TARGET_HOST)));
        let body = "";
        for (let chunk; (chunk = await tlsConn.read()) !== undefined; ) body += dec.decode(chunk);
        return { handshake, handshakeMs, status: body.split("\r\n")[0], egressIp: extractIp(body.split("\r\n\r\n").slice(1).join("")) };
      } finally {
        conn.close();
      }
    };

    P[`lib_reclaim_tls_over_${scheme}`] = async () => {
      const { conn, handshake } = await openTunnel(proxy, scheme, TARGET_HOST, 443);
      try {
        let body = "";
        const t0 = Date.now();
        let handshakeMs;
        const done = new Promise((resolve, reject) => {
          const client = makeTLSClient({
            host: TARGET_HOST,
            verifyServerCertificate: true,
            logger: quietLogger,
            async write({ header, content }) {
              await conn.write(concat(header, content));
            },
            onHandshake() {
              handshakeMs = Date.now() - t0;
              client.write(enc.encode(httpGet(TARGET_HOST))).catch(reject);
            },
            onApplicationData(pt) {
              body += dec.decode(pt);
            },
            onTlsEnd(err) {
              err ? reject(err) : resolve();
            },
          });
          (async () => {
            await client.startHandshake();
            for (;;) {
              const { value, done } = await conn.r.read();
              if (done) break;
              await client.handleReceivedBytes(value);
            }
            resolve();
          })().catch(reject);
        });
        await done;
        return { handshake, handshakeMs, status: body.split("\r\n")[0], egressIp: extractIp(body.split("\r\n\r\n").slice(1).join("")) };
      } finally {
        conn.close();
      }
    };
  }

  // ---- 3. Node compat layer (node:net + node:tls)
  P.node_net_connect_then_tls = () =>
    new Promise((resolve, reject) => {
      const s = net.connect({ host: proxy.hostname, port: Number(proxy.port) });
      s.once("error", reject);
      s.once("connect", () => {
        s.write(
          `CONNECT ${TARGET_HOST}:443 HTTP/1.1\r\nHost: ${TARGET_HOST}:443\r\nProxy-Authorization: ${basicAuth(proxy)}\r\n\r\n`,
        );
      });
      let head = "";
      const onData = (d) => {
        head += d.toString("latin1");
        if (!head.includes("\r\n\r\n")) return;
        s.off("data", onData);
        const status = head.split("\r\n")[0];
        if (!/ 200 /.test(status)) return reject(new Error(`CONNECT rejected: ${status}`));
        const t = tls.connect({ socket: s, servername: TARGET_HOST });
        t.once("error", reject);
        t.once("secureConnect", () => t.write(httpGet(TARGET_HOST)));
        let body = "";
        t.on("data", (c) => (body += c.toString()));
        t.on("close", () =>
          resolve({ handshake: status, authorized: t.authorized, authError: String(t.authorizationError ?? ""), bytes: body.length, status: body.split("\r\n")[0], egressIp: extractIp(body.split("\r\n\r\n").slice(1).join("")) }),
        );
      };
      s.on("data", onData);
    });

  // ---- 4. npm libraries
  P.lib_socks_then_node_tls = async () => {
    const { socket } = await SocksClient.createConnection({
      proxy: {
        host: proxy.hostname,
        port: Number(proxy.port),
        type: 5,
        userId: decodeURIComponent(proxy.username),
        password: decodeURIComponent(proxy.password),
      },
      command: "connect",
      destination: { host: TARGET_HOST, port: 443 },
      timeout: TIMEOUT_MS,
    });
    return await new Promise((resolve, reject) => {
      const t = tls.connect({ socket, servername: TARGET_HOST });
      t.once("error", reject);
      t.once("secureConnect", () => t.write(httpGet(TARGET_HOST)));
      let body = "";
      t.on("data", (c) => (body += c.toString()));
      t.on("close", () => resolve({ authorized: t.authorized, authError: String(t.authorizationError ?? ""), bytes: body.length, status: body.split("\r\n")[0], egressIp: extractIp(body.split("\r\n\r\n").slice(1).join("")) }));
    });
  };

  P.lib_https_proxy_agent = () =>
    new Promise((resolve, reject) => {
      const agent = new HttpsProxyAgent(`http://${proxy.username}:${proxy.password}@${proxy.host}`);
      const req = https.get(`https://${TARGET_HOST}/`, { agent }, (res) => {
        let body = "";
        res.on("data", (c) => (body += c));
        res.on("end", () => resolve({ status: res.statusCode, egressIp: extractIp(body) }));
      });
      req.on("error", reject);
    });

  return P;
}

// ------------------------------------------------------------------ handler

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    if (!env.PROBE_TOKEN || url.searchParams.get("token") !== env.PROBE_TOKEN) {
      return new Response("forbidden", { status: 403 });
    }
    const proxyStr = url.searchParams.get("proxy") || env.PROXY_URL;
    if (!proxyStr) return new Response("no proxy configured", { status: 400 });
    const proxy = new URL(proxyStr);
    TARGET_HOST = url.searchParams.get("target") || "ipv4.webshare.io";

    const probes = makeProbes(proxy, ctx);
    const only = url.searchParams.get("only");
    const names = only ? only.split(",").filter((n) => probes[n]) : Object.keys(probes);

    const results = {};
    for (const name of names) {
      const t0 = Date.now();
      try {
        const r = await withTimeout(probes[name]());
        results[name] = { ok: true, ms: Date.now() - t0, ...r };
      } catch (e) {
        results[name] = { ok: false, ms: Date.now() - t0, error: String(e?.stack || e).split("\n").slice(0, 3).join(" | ") };
      }
    }

    const direct = results.native_direct?.egressIp;
    for (const r of Object.values(results)) {
      // Cloudflare's own egress IP varies between subrequests, so compare /16 prefixes.
      if (r.egressIp && direct) r.viaProxy = r.egressIp.split(".").slice(0, 2).join(".") !== direct.split(".").slice(0, 2).join(".");
    }
    return Response.json({ proxy: `${proxy.protocol}//***@${proxy.host}`, directEgressIp: direct ?? null, results }, {
      headers: { "cache-control": "no-store" },
    });
  },
};
