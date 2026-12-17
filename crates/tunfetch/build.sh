#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PKG_DIR="$SCRIPT_DIR/pkg"

echo "Building tunfetch with wasm-pack..."
wasm-pack build --target bundler "$SCRIPT_DIR"


# in order for the js bindings to work with cloudflare workers they have to be patched
# https://developers.cloudflare.com/workers/languages/rust/#:~:text=If%20you%20are%20using,to/mylib.js%22%3B
# The patched instantiation lives in tunfetch_wasm_cf.js; the public entry
# point tunfetch.js is the JS wrapper from js/ which imports it.
# tunfetch_wasm_cf.js MUST be listed in package.json "sideEffects" below:
# otherwise bundlers (wrangler/esbuild) resolve tunfetch_core straight from
# tunfetch_wasm_bg.js and drop the instantiation.
echo "Patching wasm instantiation for Cloudflare Workers..."
cat > "$PKG_DIR/tunfetch_wasm_cf.js" << 'PATCH'
import * as imports from "./tunfetch_wasm_bg.js";
import wkmod from "./tunfetch_wasm_bg.wasm";

const instance = new WebAssembly.Instance(wkmod, {
  "./tunfetch_wasm_bg.js": imports,
});
imports.__wbg_set_wasm(instance.exports);
if (typeof instance.exports.__wbindgen_start === "function") {
  instance.exports.__wbindgen_start();
}

export * from "./tunfetch_wasm_bg.js";
PATCH

echo "Installing JS wrapper..."
cp "$SCRIPT_DIR/js/tunfetch.js" "$PKG_DIR/tunfetch.js"
cp "$SCRIPT_DIR/js/tunfetch.d.ts" "$PKG_DIR/tunfetch.d.ts"

echo "Copying README and LICENSE..."
cp "$SCRIPT_DIR/../../README.md" "$PKG_DIR/README.md"
cp "$SCRIPT_DIR/../../LICENSE" "$PKG_DIR/LICENSE"

# The npm version follows the crate version in Cargo.toml.
VERSION=$(grep -m1 '^version' "$SCRIPT_DIR/Cargo.toml" | sed -E 's/.*"(.*)".*/\1/')

# Update package.json to use the patched tunfetch.js as entry point
echo "Updating package.json (version $VERSION)..."
cat > "$PKG_DIR/package.json" << PKGJSON
{
  "name": "tunfetch-wasm",
  "version": "$VERSION",
  "description": "Drop-in fetch() replacement for Cloudflare Workers with HTTP, HTTPS and SOCKS5 proxy support and userland TLS, built with Rust and WebAssembly",
  "keywords": ["cloudflare", "workers", "fetch", "proxy", "socks5", "http-proxy", "https-proxy", "tls", "wasm"],
  "license": "LGPL-3.0-only",
  "author": "oxcl <oxcl@proton.me>",
  "repository": {
    "type": "git",
    "url": "git+https://github.com/oxcl/tunfetch.git"
  },
  "homepage": "https://github.com/oxcl/tunfetch#readme",
  "bugs": "https://github.com/oxcl/tunfetch/issues",
  "type": "module",
  "main": "tunfetch.js",
  "types": "tunfetch.d.ts",
  "exports": {
    ".": {
      "types": "./tunfetch.d.ts",
      "default": "./tunfetch.js"
    },
    "./package.json": "./package.json"
  },
  "files": [
    "tunfetch.js",
    "tunfetch.d.ts",
    "tunfetch_wasm_cf.js",
    "tunfetch_wasm_bg.wasm",
    "tunfetch_wasm_bg.js",
    "tunfetch_wasm.d.ts",
    "snippets/",
    "README.md",
    "LICENSE"
  ],
  "sideEffects": [
    "./tunfetch.js",
    "./tunfetch_wasm_cf.js",
    "./tunfetch_wasm_bg.js",
    "./snippets/*"
  ]
}
PKGJSON

echo "Build complete: $PKG_DIR"
