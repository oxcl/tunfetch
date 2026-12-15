//! Binding helper: JS `tls` / `proxyTls` option objects -> [`TlsSettings`].

use js_sys::{Array, Reflect};
use wasm_bindgen::JsValue;

use crate::net::tls::TlsSettings;

fn type_error(msg: String) -> JsValue {
    js_sys::TypeError::new(&msg).into()
}

fn is_nullish(v: &JsValue) -> bool {
    v.is_undefined() || v.is_null()
}

/// Read `{ ca?: string | string[], rejectUnauthorized?: boolean }`.
/// `undefined` / `null` yields the defaults (webpki roots, verification on).
pub fn parse_tls_settings(value: &JsValue, name: &str) -> Result<TlsSettings, JsValue> {
    let mut settings = TlsSettings::default();
    if is_nullish(value) {
        return Ok(settings);
    }
    if !value.is_object() {
        return Err(type_error(format!("{name} must be an object")));
    }

    let ca = Reflect::get(value, &"ca".into())?;
    if let Some(pem) = ca.as_string() {
        settings.ca_pems.push(pem);
    } else if Array::is_array(&ca) {
        for item in Array::from(&ca).iter() {
            let pem = item
                .as_string()
                .ok_or_else(|| type_error(format!("{name}.ca must contain only strings")))?;
            settings.ca_pems.push(pem);
        }
    } else if !is_nullish(&ca) {
        return Err(type_error(format!(
            "{name}.ca must be a string or an array of strings"
        )));
    }

    let reject = Reflect::get(value, &"rejectUnauthorized".into())?;
    if let Some(reject) = reject.as_bool() {
        settings.reject_unauthorized = reject;
    } else if !is_nullish(&reject) {
        return Err(type_error(format!("{name}.rejectUnauthorized must be a boolean")));
    }

    Ok(settings)
}
