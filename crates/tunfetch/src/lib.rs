//! tunfetch: a drop-in `fetch()` for Cloudflare Workers with proxy support.
//!
//! * `net` — wasm-independent core: request validation, redirects, response
//!   streaming/decoding (`net::fetch`) and connection establishment
//!   (sockets, proxy tunnels).
//! * `bindings` — thin wasm-bindgen layer exposing `tunfetch_core` to the JS
//!   wrapper (`js/tunfetch.js`).

pub mod net;

mod bindings;
mod tls_opts;

pub use bindings::tunfetch_core;
