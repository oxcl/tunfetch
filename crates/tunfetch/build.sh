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

# Update package.json to use the patched tunfetch.js as entry point
echo "Updating package.json..."
cat > "$PKG_DIR/package.json" << 'PKGJSON'
{
  "name": "tunfetch-wasm",
  "type": "module",
  "collaborators": [
    "oxcl <oxcl@proton.me>"
  ],
  "description": "Drop-in fetch() replacement for Cloudflare Workers with SOCKS5 and HTTP proxy support built with Rust and WASM",
  "version": "0.1.0",
  "license": "LGPLv3",
  "repository": {
    "type": "git",
    "url": "https://github.com/oxcl/tunfetch"
  },
  "files": [
    "tunfetch.js",
    "tunfetch_wasm_cf.js",
    "tunfetch_wasm_bg.wasm",
    "tunfetch_wasm_bg.js",
    "tunfetch_wasm.d.ts",
    "tunfetch.d.ts",
    "snippets/"
  ],
  "main": "tunfetch.js",
  "types": "tunfetch.d.ts",
  "sideEffects": [
    "./tunfetch.js",
    "./tunfetch_wasm_cf.js",
    "./tunfetch_wasm_bg.js",
    "./snippets/*"
  ]
}
PKGJSON

echo "Build complete: $PKG_DIR"
