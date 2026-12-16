//! wasm-bindgen layer: converts between JS values and the wasm-independent
//! fetch core (`net::fetch`). Keep this file thin; logic belongs in `net::*`.
//!
//! JS → Rust (`tunfetch_core(opts)`):
//!   { url: string, method: string, headers: [name, value][],
//!     body: Uint8Array | null, redirect: "follow" | "manual" | "error",
//!     proxy?: string, tls?: {...}, proxyTls?: {...}, signal?: AbortSignal }
//! Rust → JS (resolved value):
//!   { status, statusText, headers: [name, value][],
//!     body: ReadableStream | null, url, redirected }
//! Failures reject with a `TypeError`, aborts with `signal.reason`.

use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::StreamExt;
use js_sys::{Array, Object, Reflect, Uint8Array};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use worker::Socket;

use crate::net::body::{Abort, BodyError};
use crate::net::connection::{Connection, Connector, Scheme, Target};
use crate::net::fetch::{fetch, FetchError, FetchResponse};
use crate::net::proxy::Proxy;
use crate::net::request::FetchRequest;

#[wasm_bindgen]
pub async fn tunfetch_core(opts: JsValue) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();

    let options = CoreOptions::from_js(&opts).map_err(type_error)?;
    let abort = options.signal.as_ref().map(abort_from_signal);
    let connector = SocketConnector { proxy: options.proxy };

    match fetch(&connector, options.request, abort).await {
        Ok(response) => Ok(response_to_js(response, options.signal)),
        Err(FetchError::Aborted) => Err(abort_reason(options.signal.as_ref())),
        Err(e) => Err(type_error(e.to_string())),
    }
}

// ---------------------------------------------------------------------------
// JS → Rust
// ---------------------------------------------------------------------------

struct CoreOptions {
    request: FetchRequest,
    proxy: Option<Proxy>,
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
        let body = get_body(opts)?;
        let request = FetchRequest::from_parts(&url, &method, headers, body, &redirect).map_err(|e| e.to_string())?;

        let proxy = match get_string(opts, "proxy")? {
            Some(p) if !p.is_empty() => Some(Proxy::from_url(&p).map_err(|e| e.to_string())?),
            _ => None,
        };

        let signal = match get(opts, "signal")? {
            v if v.is_null() || v.is_undefined() => None,
            v => Some(v.dyn_into::<web_sys::AbortSignal>().map_err(|_| "signal must be an AbortSignal")?),
        };

        Ok(CoreOptions { request, proxy, signal })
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

fn get_body(obj: &JsValue) -> Result<Option<Vec<u8>>, String> {
    // Regression note: `body` is checked, never blindly cast. Casting
    // `undefined` to Uint8Array made `.length` throw inside the wasm future,
    // which left the returned promise pending forever.
    let value = get(obj, "body")?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let bytes = value.dyn_into::<Uint8Array>().map_err(|_| "body must be a Uint8Array or null")?;
    Ok(Some(bytes.to_vec()))
}

fn abort_from_signal(signal: &web_sys::AbortSignal) -> Abort {
    let (trigger, abort) = Abort::new();
    if signal.aborted() {
        trigger.fire();
        return abort;
    }
    let callback = Closure::once_into_js(move || trigger.fire());
    let options = web_sys::AddEventListenerOptions::new();
    options.set_once(true);
    let _ = signal.add_event_listener_with_callback_and_add_event_listener_options(
        "abort",
        callback.unchecked_ref(),
        &options,
    );
    abort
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

fn response_to_js(response: FetchResponse, signal: Option<web_sys::AbortSignal>) -> JsValue {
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
            let stream = body.map(move |chunk| match chunk {
                Ok(bytes) => Ok(Uint8Array::from(&bytes[..]).into()),
                Err(BodyError::Aborted) => Err(abort_reason(signal.as_ref())),
                Err(e) => Err(type_error(e.to_string())),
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
    proxy: Option<Proxy>,
}

impl Connector for SocketConnector {
    async fn connect(&self, target: &Target) -> Result<Connection, String> {
        establish_connection(target, self.proxy.as_ref()).await
    }
}

/// Open a connection to `target`, directly or through `proxy`.
///
/// NOTE(merge): this is the only place that knows how connections are made;
/// it is meant to be replaced by `net::transport::open_connection(...)`
/// (which adds TLS and absolute-form requests via HTTP proxies). Keep the
/// `CloseOnDrop` wrapping of the socket: hyper drops the io when a response
/// is done/cancelled, and worker sockets are not closed on drop otherwise.
async fn establish_connection(target: &Target, proxy: Option<&Proxy>) -> Result<Connection, String> {
    if target.scheme == Scheme::Https {
        return Err(format!("https targets are not supported yet ({}:{})", target.host, target.port));
    }
    let (host, port) = match proxy {
        Some(p) => (p.host.clone(), p.port),
        None => (target.host.clone(), target.port),
    };
    let socket = Socket::builder().connect(host, port).map_err(|e| e.to_string())?;
    let socket = CloseOnDrop(Some(socket));
    socket.0.as_ref().unwrap().opened().await.map_err(|e| e.to_string())?;

    let socket = match proxy {
        Some(p) => crate::net::connect::connect_through_proxy(socket, p, target.host.clone(), target.port)
            .await
            .map_err(|e| e.to_string())?,
        None => socket,
    };
    Ok(Connection::origin(socket))
}

/// Closes the worker socket when dropped.
struct CloseOnDrop(Option<Socket>);

impl CloseOnDrop {
    fn socket(&mut self) -> Pin<&mut Socket> {
        Pin::new(self.0.as_mut().expect("socket present until drop"))
    }
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        if let Some(mut socket) = self.0.take() {
            crate::net::rt::spawn_local(async move {
                let _ = socket.close().await;
            });
        }
    }
}

impl AsyncRead for CloseOnDrop {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_read(cx, buf)
    }
}

impl AsyncWrite for CloseOnDrop {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        self.socket().poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_shutdown(cx)
    }
}
