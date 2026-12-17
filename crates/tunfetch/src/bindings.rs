//! wasm-bindgen layer: converts between JS values and the wasm-independent
//! fetch core (`net::fetch`). Keep this file thin; logic belongs in `net::*`.
//!
//! JS → Rust (`tunfetch_core(opts)`):
//!   { url: string, method: string, headers: [name, value][],
//!     body: Uint8Array | ReadableStream | null,
//!     bodyLength?: number (exact length of a ReadableStream body, if known),
//!     redirect: "follow" | "manual" | "error",
//!     proxy?: string, tls?: {...}, proxyTls?: {...}, signal?: AbortSignal }
//! Rust → JS (resolved value):
//!   { status, statusText, headers: [name, value][],
//!     body: ReadableStream | null, url, redirected }
//! Failures reject with a `TypeError`, aborts with `signal.reason`.


use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_util::{FutureExt, Stream, StreamExt};
use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::net::body::{Abort, BodyError};
use crate::net::connection::{Connection, Connector, Target};
use crate::net::fetch::{fetch, FetchError, FetchResponse};
use crate::net::proxy::Proxy;
use crate::net::request::FetchRequest;
use crate::net::request_body::RequestBody;
use crate::net::pool::{Pool, PoolConfig, Reuse, Scope};
use crate::net::transport::{open_connection, JsScope, TransportOptions};
use crate::tls_opts::parse_tls_settings;

/// Message of a JS error value (TypeError from option parsing) as a string.
fn js_error_message(e: JsValue) -> String {
    js_sys::Error::from(e).message().into()
}

#[wasm_bindgen]
pub async fn tunfetch_core(opts: JsValue) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();

    let options = CoreOptions::from_js(&opts).map_err(type_error)?;
    // `listener` (if any) is dropped, removing the JS abort listener, once the
    // request settles: here on error / body-less responses, or together with
    // the response body stream.
    let (abort, listener) = match options.signal.as_ref().map(abort_from_signal) {
        Some((abort, listener)) => (Some(abort), listener),
        None => (None, None),
    };
    let scope = JsScope::current().ok().map(|scope| Rc::new(scope) as Rc<dyn Scope>);
    let connector = SocketConnector { transport: options.transport, scope };

    match fetch(&connector, options.request, abort).await {
        Ok(response) => Ok(response_to_js(response, options.signal, listener)),
        Err(FetchError::Aborted) => Err(abort_reason(options.signal.as_ref())),
        Err(e) => Err(type_error(e.to_string())),
    }
}

// ---------------------------------------------------------------------------
// JS → Rust
// ---------------------------------------------------------------------------

struct CoreOptions {
    request: FetchRequest,
    transport: TransportOptions,
    signal: Option<web_sys::AbortSignal>,
}

impl CoreOptions {
    fn from_js(opts: &JsValue) -> Result<Self, String> {
        if !opts.is_object() {
            return Err("tunfetch_core: options must be an object".into());
        }
        let url = get_string(opts, "url")?.ok_or("tunfetch_core: url is required")?;
        let method = get_string(opts, "method")?.unwrap_or_else(|| "GET".into());
        let redirect = get_string(opts, "redirect")?.unwrap_or_else(|| "follow".into());
        let headers = get_headers(opts)?;
        let signal = match get(opts, "signal")? {
            v if v.is_null() || v.is_undefined() => None,
            v => Some(v.dyn_into::<web_sys::AbortSignal>().map_err(|_| "signal must be an AbortSignal")?),
        };
        let body = get_body(opts, signal.as_ref())?;
        let request = FetchRequest::from_parts(&url, &method, headers, body, &redirect).map_err(|e| e.to_string())?;

        let proxy = match get_string(opts, "proxy")? {
            Some(p) if !p.is_empty() => Some(Proxy::from_url(&p).map_err(|e| e.to_string())?),
            _ => None,
        };

        let tls = parse_tls_settings(&get(opts, "tls")?, "tls").map_err(js_error_message)?;
        let proxy_tls = parse_tls_settings(&get(opts, "proxyTls")?, "proxyTls").map_err(js_error_message)?;
        let transport = TransportOptions { proxy, tls, proxy_tls };

        Ok(CoreOptions { request, transport, signal })
    }
}

fn get(obj: &JsValue, key: &str) -> Result<JsValue, String> {
    Reflect::get(obj, &JsValue::from_str(key)).map_err(|_| format!("cannot read option {key}"))
}

fn get_string(obj: &JsValue, key: &str) -> Result<Option<String>, String> {
    let value = get(obj, key)?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    value.as_string().map(Some).ok_or_else(|| format!("{key} must be a string"))
}

fn get_headers(obj: &JsValue) -> Result<Vec<(String, String)>, String> {
    let value = get(obj, "headers")?;
    if value.is_null() || value.is_undefined() {
        return Ok(Vec::new());
    }
    if !Array::is_array(&value) {
        return Err("headers must be an array of [name, value] pairs".into());
    }
    Array::from(&value)
        .iter()
        .map(|entry| {
            let pair = entry.dyn_into::<Array>().map_err(|_| "header entry must be a [name, value] pair")?;
            match (pair.get(0).as_string(), pair.get(1).as_string()) {
                (Some(name), Some(value)) if pair.length() == 2 => Ok((name, value)),
                _ => Err("header entry must be a [name, value] pair of strings".to_string()),
            }
        })
        .collect()
}

fn get_body(obj: &JsValue, signal: Option<&web_sys::AbortSignal>) -> Result<RequestBody, String> {
    // Regression note: `body` is checked, never blindly cast. Casting
    // `undefined` to Uint8Array made `.length` throw inside the wasm future,
    // which left the returned promise pending forever.
    let value = get(obj, "body")?;
    if value.is_null() || value.is_undefined() {
        return Ok(RequestBody::None);
    }
    if let Some(bytes) = value.dyn_ref::<Uint8Array>() {
        return Ok(RequestBody::Bytes(Bytes::from(bytes.to_vec())));
    }
    let stream = value
        .dyn_into::<web_sys::ReadableStream>()
        .map_err(|_| "body must be a Uint8Array, a ReadableStream or null")?;
    let length = match get(obj, "bodyLength")?.as_f64() {
        Some(n) if n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 => Some(n as u64),
        _ => None,
    };
    let reader = stream
        .get_reader()
        .dyn_into::<web_sys::ReadableStreamDefaultReader>()
        .map_err(|_| "cannot read the request body stream")?;
    Ok(RequestBody::stream(JsBodyStream { reader, read: None, signal: signal.cloned(), done: false }, length))
}

/// A JS `ReadableStream` request body as a Rust stream. Each poll issues at
/// most one `read()`, so the source is pulled only as fast as the connection
/// takes data. Dropped before its end (abort, failed request), it cancels the
/// source, with the abort reason when the signal fired.
struct JsBodyStream {
    reader: web_sys::ReadableStreamDefaultReader,
    read: Option<JsFuture>,
    signal: Option<web_sys::AbortSignal>,
    done: bool,
}

impl Stream for JsBodyStream {
    type Item = Result<Bytes, String>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        if self.read.is_none() {
            let read = JsFuture::from(self.reader.read());
            self.read = Some(read);
        }
        let result = std::task::ready!(self.read.as_mut().expect("read in flight").poll_unpin(cx));
        self.read = None;
        let result = match result {
            Ok(result) => result,
            Err(e) => {
                self.done = true; // the source is errored: nothing to cancel
                return Poll::Ready(Some(Err(stream_error_message(&e))));
            }
        };
        if Reflect::get(&result, &JsValue::from_str("done")).ok().and_then(|d| d.as_bool()) == Some(true) {
            self.done = true;
            return Poll::Ready(None);
        }
        let value = Reflect::get(&result, &JsValue::from_str("value")).unwrap_or(JsValue::UNDEFINED);
        Poll::Ready(Some(chunk_bytes(&value).ok_or_else(|| {
            "The request body stream produced a chunk that is not a string, ArrayBuffer or ArrayBufferView".to_string()
        })))
    }
}

impl Drop for JsBodyStream {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let reason = match &self.signal {
            Some(signal) if signal.aborted() => signal.reason(),
            _ => JsValue::UNDEFINED,
        };
        let cancelled = self.reader.cancel_with_reason(&reason);
        // The source may already be closed or errored: ignore the outcome.
        let on_rejected = Closure::once(|_: JsValue| {});
        let _ = cancelled.catch(&on_rejected);
        on_rejected.forget();
    }
}

/// Bytes of a stream chunk: workerd accepts typed arrays, `ArrayBuffer`s and
/// strings (UTF-8 encoded) in request body streams.
fn chunk_bytes(value: &JsValue) -> Option<Bytes> {
    if let Some(bytes) = value.dyn_ref::<Uint8Array>() {
        return Some(Bytes::from(bytes.to_vec()));
    }
    if let Some(buffer) = value.dyn_ref::<js_sys::ArrayBuffer>() {
        return Some(Bytes::from(Uint8Array::new(buffer).to_vec()));
    }
    if js_sys::ArrayBuffer::is_view(value) {
        let number = |key: &str| Reflect::get(value, &JsValue::from_str(key)).ok()?.as_f64();
        let buffer = Reflect::get(value, &JsValue::from_str("buffer")).ok()?;
        let view = Uint8Array::new_with_byte_offset_and_length(&buffer, number("byteOffset")? as u32, number("byteLength")? as u32);
        return Some(Bytes::from(view.to_vec()));
    }
    value.as_string().map(|s| Bytes::from(s.into_bytes()))
}

/// Message of an error a body stream failed with.
fn stream_error_message(e: &JsValue) -> String {
    if let Some(error) = e.dyn_ref::<js_sys::Error>() {
        return String::from(error.message());
    }
    e.as_string().unwrap_or_else(|| "the request body stream errored".to_string())
}

/// An `abort` listener registered on a JS `AbortSignal`; removed on drop so a
/// long-lived signal shared by many requests does not accumulate listeners.
struct AbortListener {
    signal: web_sys::AbortSignal,
    callback: Closure<dyn FnMut()>,
}

impl Drop for AbortListener {
    fn drop(&mut self) {
        let _ = self
            .signal
            .remove_event_listener_with_callback("abort", self.callback.as_ref().unchecked_ref());
    }
}

fn abort_from_signal(signal: &web_sys::AbortSignal) -> (Abort, Option<AbortListener>) {
    let (trigger, abort) = Abort::new();
    if signal.aborted() {
        trigger.fire();
        return (abort, None);
    }
    let mut trigger = Some(trigger);
    let callback = Closure::<dyn FnMut()>::new(move || {
        if let Some(trigger) = trigger.take() {
            trigger.fire();
        }
    });
    let options = web_sys::AddEventListenerOptions::new();
    options.set_once(true);
    let _ = signal.add_event_listener_with_callback_and_add_event_listener_options(
        "abort",
        callback.as_ref().unchecked_ref(),
        &options,
    );
    (abort, Some(AbortListener { signal: signal.clone(), callback }))
}

// ---------------------------------------------------------------------------
// Rust → JS
// ---------------------------------------------------------------------------

fn type_error(message: impl AsRef<str>) -> JsValue {
    js_sys::TypeError::new(message.as_ref()).into()
}

fn abort_reason(signal: Option<&web_sys::AbortSignal>) -> JsValue {
    match signal {
        Some(signal) => signal.reason(),
        None => type_error("The operation was aborted"),
    }
}

fn set(obj: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), value);
}

fn response_to_js(
    response: FetchResponse,
    signal: Option<web_sys::AbortSignal>,
    listener: Option<AbortListener>,
) -> JsValue {
    let obj = Object::new();
    set(&obj, "status", &JsValue::from(response.status));
    set(&obj, "statusText", &JsValue::from_str(&response.status_text));

    let headers = Array::new();
    for (name, value) in &response.headers {
        headers.push(&Array::of2(&JsValue::from_str(name), &JsValue::from_str(value)));
    }
    set(&obj, "headers", &headers);

    let body = match response.body {
        Some(body) => {
            let stream = body.map(move |chunk| {
                // The abort listener lives as long as the body stream.
                let _listener = &listener;
                match chunk {
                    Ok(bytes) => Ok(Uint8Array::from(&bytes[..]).into()),
                    Err(BodyError::Aborted) => Err(abort_reason(signal.as_ref())),
                    Err(e) => Err(type_error(e.to_string())),
                }
            });
            // Pull-based: backpressure is respected, and cancelling the JS
            // stream drops the Rust body, which closes the connection.
            JsValue::from(wasm_streams::ReadableStream::from_stream(stream).into_raw())
        }
        None => JsValue::NULL,
    };
    set(&obj, "body", &body);
    set(&obj, "url", &JsValue::from_str(&response.url));
    set(&obj, "redirected", &JsValue::from_bool(response.redirected));
    obj.into()
}

// ---------------------------------------------------------------------------
// Connections
// ---------------------------------------------------------------------------

struct SocketConnector {
    transport: TransportOptions,
    /// The incoming request this call runs on behalf of (`None`: no reuse).
    scope: Option<Rc<dyn Scope>>,
}

thread_local! {
    /// Idle keep-alive connections, per isolate. Each is only handed out to
    /// calls made on behalf of the incoming request that opened it.
    static POOL: Rc<Pool> = Rc::new(Pool::new(PoolConfig::default()));
}

impl Connector for SocketConnector {
    async fn connect(&self, target: &Target) -> Result<Connection, String> {
        establish_connection(target, &self.transport).await
    }

    fn reuse(&self, target: &Target) -> Option<Reuse> {
        Some(Reuse {
            pool: POOL.with(Rc::clone),
            key: self.transport.connection_key(target),
            scope: self.scope.clone()?,
        })
    }
}

/// Open a connection to `target` (direct or via the configured proxy, with
/// userland TLS where needed). See `net::transport::open_connection`.
async fn establish_connection(target: &Target, transport: &TransportOptions) -> Result<Connection, String> {
    open_connection(target, transport).await.map_err(|e| e.to_string())
}
