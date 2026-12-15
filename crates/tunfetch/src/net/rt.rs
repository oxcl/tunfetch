//! Minimal runtime glue: spawning `!Send` background tasks.
//!
//! On wasm, tasks run on the JS microtask queue via `wasm-bindgen-futures`;
//! natively (unit tests) on a tokio `LocalSet`.

use std::future::Future;

#[cfg(target_arch = "wasm32")]
pub fn spawn_local<F: Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_local<F: Future<Output = ()> + 'static>(future: F) {
    tokio::task::spawn_local(future);
}
