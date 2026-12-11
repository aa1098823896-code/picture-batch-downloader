mod host;
mod locale;
mod settings;
mod popup;
mod gallery;
mod editor_ui;
mod transfer;
mod worker;

use host::*;
use locale::{localize_tree, translate, translate_bindings, ui_language};
use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

#[wasm_bindgen]
pub fn request_core(input: JsValue) -> BResult<JsValue> {
    core_call(J(input)).map(|value| value.0)
}

#[wasm_bindgen]
pub fn editor_core_geometry(operation: u32, a: f64, b: f64, c: f64, d: f64) -> JsValue {
    crate::EDITOR.with_borrow(|session| session.as_ref().and_then(|editor| editor.geometry(operation, a, b, c, d)))
        .map_or(JsValue::NULL, |result| js_sys::Float64Array::from(result.as_slice()).into())
}

pub(super) fn to_json(value: &J) -> BResult<serde_json::Value> {
    let text: String = js_sys::JSON::stringify(&value.0)?.as_string()
        .ok_or_else(|| error("扩展请求格式有误"))?;
    if text.len() > crate::MAX_REQUEST {
        return Err(error("扩展请求太长"));
    }
    serde_json::from_str(&text).map_err(|_| error("扩展请求格式有误"))
}

pub(super) fn from_json(value: &serde_json::Value) -> BResult<J> {
    let text = serde_json::to_string(value).map_err(|_| error("Rust 核心没有返回结果"))?;
    js_sys::JSON::parse(&text).map(J)
}

pub(super) fn core_call(input: J) -> BResult<J> {
    from_json(&crate::request(to_json(&input)?).map_err(error)?)
}
