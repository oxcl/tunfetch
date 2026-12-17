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

/// Milliseconds on a monotonic-enough clock, for idle timeouts. On Workers
/// `Date.now()` only advances across I/O, which is fine for that.
#[cfg(target_arch = "wasm32")]
pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn now_ms() -> f64 {
    thread_local! {
        static START: std::time::Instant = std::time::Instant::now();
    }
    START.with(|start| start.elapsed().as_secs_f64() * 1000.0)
}
