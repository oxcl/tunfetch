// Request normalisation: every input/body/header form must reach the server
// exactly as native fetch() sends it.
import { describe, it, expect } from "vitest";
import { HTTPBIN, both, core } from "./helpers";

async function echo(res: Response) {
  expect(res.status).toBe(200);
  const d = await res.json();
  return {
    method: d.method,
    url: d.url,
    args: d.args,
    data: d.data,
    form: d.form,
    files: d.files,
    json: d.json,
    contentType: (d.headers["Content-Type"] ?? "").replace(/boundary=.*/, "boundary=*"),
    contentLength: d.headers["Content-Length"],
    custom: d.headers["X-Custom"],
    authorization: d.headers["Authorization"],
  };
}

async function parity(input: () => string | URL | Request, init: () => RequestInit = () => ({})) {
  const r = await both(input, init);
  const [n, c] = await Promise.all([echo(r.native), echo(r.core)]);
  expect(c).toEqual(n);
  return c;
}

describe("input forms", () => {
  it("string", async () => {
    expect((await parity(() => `${HTTPBIN}/anything/s?a=1`)).args).toEqual({ a: "1" });
  });

  it("URL object", async () => {
    await parity(() => new URL(`${HTTPBIN}/anything/u?b=2`));
  });

  it("Request object with method, headers and body", async () => {
    const c = await parity(
      () => new Request(`${HTTPBIN}/anything/r`, { method: "PUT", headers: { "X-Custom": "req" }, body: "from-request" }),
    );
    expect(c.method).toBe("PUT");
    expect(c.data).toBe("from-request");
    expect(c.custom).toBe("req");
  });

  it("Request object overridden by init", async () => {
    const c = await parity(
      () => new Request(`${HTTPBIN}/anything/o`, { method: "PUT", headers: { "X-Custom": "req" }, body: "a" }),
      () => ({ method: "PATCH", headers: { "X-Custom": "init" }, body: "b" }),
    );
    expect(c.method).toBe("PATCH");
    expect(c.custom).toBe("init");
    expect(c.data).toBe("b");
  });
});

describe("body types", () => {
  const cases: Record<string, () => BodyInit> = {
    string: () => "plain text",
    json: () => JSON.stringify({ k: "v", n: 1 }),
    URLSearchParams: () => new URLSearchParams({ a: "1", b: "two words" }),
    FormData: () => {
      const f = new FormData();
      f.append("field", "value");
      f.append("file", new Blob(["file-content"], { type: "text/plain" }), "a.txt");
      return f;
    },
    Blob: () => new Blob(["blob-data"], { type: "application/x-custom" }),
    ArrayBuffer: () => new TextEncoder().encode("array-buffer").buffer,
    Uint8Array: () => new TextEncoder().encode("typed-array"),
  };
  for (const [name, body] of Object.entries(cases)) {
    it(name, async () => {
      await parity(() => `${HTTPBIN}/anything`, () => ({ method: "POST", body: body() }));
    });
  }

  it("empty-body POST sends Content-Length: 0 like fetch()", async () => {
    const c = await parity(() => `${HTTPBIN}/anything`, () => ({ method: "POST" }));
    expect(c.contentLength).toBe("0");
  });

  it("ReadableStream (buffered by the core)", async () => {
    const stream = new ReadableStream({
      start(ctl) {
        ctl.enqueue(new TextEncoder().encode("chunk-1,"));
        ctl.enqueue(new TextEncoder().encode("chunk-2"));
        ctl.close();
      },
    });
    const res = await core(`${HTTPBIN}/anything`, { method: "POST", body: stream, duplex: "half" } as any);
    const data = await res.json();
    expect(data.data).toBe("chunk-1,chunk-2");
    expect(data.headers["Content-Length"]).toBe("15");
  });
});

describe("header forms", () => {
  const forms: Record<string, () => HeadersInit> = {
    object: () => ({ "X-Custom": "o", Authorization: "Bearer t" }),
    array: () => [["X-Custom", "a"], ["Authorization", "Bearer t"]],
    Headers: () => new Headers({ "X-Custom": "h", Authorization: "Bearer t" }),
  };
  for (const [name, headers] of Object.entries(forms)) {
    it(name, async () => {
      const c = await parity(() => `${HTTPBIN}/anything`, () => ({ headers: headers() }));
      expect(c.authorization).toBe("Bearer t");
    });
  }

  it("repeated header values are combined", async () => {
    const c = await parity(() => `${HTTPBIN}/anything`, () => ({ headers: [["X-Custom", "1"], ["X-Custom", "2"]] }));
    expect(c.custom).toBe("1, 2");
  });
});

describe("methods", () => {
  for (const method of ["GET", "POST", "PUT", "PATCH", "DELETE"]) {
    it(method, async () => {
      expect((await parity(() => `${HTTPBIN}/anything`, () => ({ method }))).method).toBe(method);
    });
  }

  it("OPTIONS", async () => {
    const r = await both(() => `${HTTPBIN}/anything`, () => ({ method: "OPTIONS" }));
    expect(r.core.status).toBe(r.native.status);
    expect(r.core.headers.get("allow")).toBe(r.native.headers.get("allow"));
    expect(await r.core.text()).toBe(await r.native.text());
  });

  it("HEAD", async () => {
    const r = await both(() => `${HTTPBIN}/get`, () => ({ method: "HEAD" }));
    expect(r.core.status).toBe(r.native.status);
    expect(r.core.body).toBeNull();
    expect(r.native.body).toBeNull();
  });
});
