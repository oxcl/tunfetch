// Regression: on the base commit, every tunfetch() call whose options had
// headers or a method but no body hung forever (the binding cast `undefined`
// to Uint8Array and read `.length`, throwing inside the wasm future so the
// promise never settled).
import { describe, it, expect } from "vitest";
import { HTTPBIN, core } from "./helpers";

describe("requests without a body do not hang (core path)", () => {
  it("GET with an Authorization header", async () => {
    const res = await core(`${HTTPBIN}/basic-auth/user/pass`, {
      headers: { Authorization: `Basic ${btoa("user:pass")}` },
    });
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ authenticated: true, user: "user" });
  });

  it("GET with a Cookie header", async () => {
    const res = await core(`${HTTPBIN}/cookies`, { headers: { Cookie: "a=1; b=2" } });
    expect(res.status).toBe(200);
    expect((await res.json()).cookies).toEqual({ a: "1", b: "2" });
  });

  it("DELETE without body", async () => {
    const res = await core(`${HTTPBIN}/delete`, { method: "DELETE" });
    expect(res.status).toBe(200);
    expect((await res.json()).url).toContain("/delete");
  });

  it("options object with only a method", async () => {
    const res = await core(`${HTTPBIN}/get`, { method: "GET" });
    expect(res.status).toBe(200);
  });
});
