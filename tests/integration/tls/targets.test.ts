import { describe, it, expect, inject } from "vitest";
import { HTTPS_TARGET_MODES, CA } from "../support/modes";
import { tunfetch, type TunfetchInit } from "../support/tunfetch";

// Verification of the TLS connection to https targets (`tls` option), for the
// direct core and every proxy type.
const HTTP = inject("httpbinUrl");
const HTTPS = inject("httpsbinUrl"); // https://localhost:18443
const HTTPS_IP = inject("httpsbinAltUrl"); // https://127.0.0.1:18443
const OTHER_CA = inject("otherCaPem");
// 127.0.0.2 reaches the same httpbin but is not in the certificate's SANs
const HTTPS_MISMATCH = HTTPS_IP.replace("127.0.0.1", "127.0.0.2");

if (HTTPS_TARGET_MODES.length === 0) it.skip("no https-target mode selected (TUNFETCH_MODES)", () => {});

describe.each(HTTPS_TARGET_MODES)("$name", (mode) => {
  // the mode's route (proxy, proxyTls) without its target tls settings
  const { tls: _tls, ...route } = mode.options;
  const go = (url: string, tls: TunfetchInit["tls"], init: TunfetchInit = {}) =>
    tunfetch(url, { ...init, ...route, tls });

  it("tls.ca trusts the test CA", async () => {
    const res = await go(`${HTTPS}/get`, { ca: CA });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPS}/get`);
  });

  it("tls.ca accepts an array of PEMs", async () => {
    const res = await go(`${HTTPS}/get`, { ca: [OTHER_CA, CA] });
    expect(res.status).toBe(200);
    await res.body?.cancel();
  });

  it("IP literal target verifies against the IP SAN", async () => {
    const res = await go(`${HTTPS_IP}/get`, { ca: CA });
    expect(res.status).toBe(200);
    await res.body?.cancel();
  });

  it("rejects with TypeError without the CA (default roots only)", async () => {
    await expect(go(`${HTTPS}/get`, {})).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError with an unrelated CA", async () => {
    await expect(go(`${HTTPS}/get`, { ca: OTHER_CA })).rejects.toThrow(TypeError);
  });

  it("rejects with TypeError when the certificate does not match the host", async () => {
    await expect(go(`${HTTPS_MISMATCH}/get`, { ca: CA })).rejects.toThrow(TypeError);
  });

  it("rejectUnauthorized:false accepts an untrusted certificate", async () => {
    const res = await go(`${HTTPS}/get`, { rejectUnauthorized: false });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPS}/get`);
  });

  it("rejectUnauthorized:false accepts a host mismatch", async () => {
    const res = await go(`${HTTPS_MISMATCH}/get`, { rejectUnauthorized: false });
    expect(res.status).toBe(200);
    await res.body?.cancel();
  });

  it("rejectUnauthorized:true with the CA still verifies", async () => {
    const res = await go(`${HTTPS}/get`, { ca: CA, rejectUnauthorized: true });
    expect(res.status).toBe(200);
    await res.body?.cancel();
  });

  it("rejects with TypeError for an invalid PEM in tls.ca", async () => {
    await expect(go(`${HTTPS}/get`, { ca: "not a certificate" })).rejects.toThrow(TypeError);
  });

  it("follows a redirect from http to https with the same options", async () => {
    const res = await go(`${HTTP}/redirect-to?url=${encodeURIComponent(`${HTTPS}/get`)}`, { ca: CA });
    expect(res.status).toBe(200);
    expect(res.redirected).toBe(true);
    expect(res.url).toBe(`${HTTPS}/get`);
    const data = await res.json();
    expect(data.url).toBe(`${HTTPS}/get`);
  });

  it("follows a redirect from https to http", async () => {
    const res = await go(`${HTTPS}/redirect-to?url=${encodeURIComponent(`${HTTP}/get`)}`, { ca: CA });
    expect(res.status).toBe(200);
    expect(res.url).toBe(`${HTTP}/get`);
    await res.body?.cancel();
  });

  it("large response over TLS (100 KB, seeded) arrives intact", async () => {
    const res = await go(`${HTTPS}/bytes/102400?seed=7`, { ca: CA });
    const viaHttp = await fetch(`${HTTP}/bytes/102400?seed=7`);
    expect(new Uint8Array(await res.arrayBuffer())).toEqual(new Uint8Array(await viaHttp.arrayBuffer()));
  });

  // TLS sessions are cached per isolate for resumption; these requests run
  // back to back so later ones can resume the earlier sessions.
  it("repeat requests to the same target succeed (session resumption)", async () => {
    for (let i = 0; i < 3; i++) {
      const res = await go(`${HTTPS}/get?i=${i}`, { ca: CA });
      expect(res.status).toBe(200);
      const data = await res.json();
      expect(data.args).toEqual({ i: String(i) });
    }
  });

  it("a session accepted with rejectUnauthorized:false is not reused to skip verification", async () => {
    const insecure = await go(`${HTTPS}/get`, { rejectUnauthorized: false });
    expect(insecure.status).toBe(200);
    await insecure.body?.cancel();
    await expect(go(`${HTTPS}/get`, {})).rejects.toThrow(TypeError);
  });

  it("a session trusted via tls.ca is not reused without that CA", async () => {
    const trusted = await go(`${HTTPS}/get`, { ca: CA });
    expect(trusted.status).toBe(200);
    await trusted.body?.cancel();
    await expect(go(`${HTTPS}/get`, { ca: OTHER_CA })).rejects.toThrow(TypeError);
  });
});
