#![cfg(any(test, target_arch = "wasm32"))]

mod download;
mod editor;
mod image_info;
mod model;
mod scan;
mod site_rules;
mod ui;
#[cfg(target_arch = "wasm32")]
mod browser;

use serde_json::Value;
use std::cell::RefCell;

const MAX_REQUEST: usize = 24 * 1024 * 1024;
const MAX_MEMBER: usize = 128 * 1024 * 1024;

fn request(input: Value) -> Result<Value, String> {
    match input.get("op").and_then(Value::as_str) {
        Some("scanPlan") => scan::scan_plan(input.get("page_url").and_then(Value::as_str).unwrap_or_default(), None),
        Some("collect") => scan::collect(input, None),
        Some("view") => VIEW.with_borrow_mut(|view| view.render(input)),
        Some("galleryCaptures") => VIEW.with_borrow_mut(|view| view.set_captures(input)),
        Some("editor") => EDITOR.with_borrow_mut(|session| editor::request(session, input)),
        Some("convertedSize") => editor::converted_size(input),
        Some("downloads") => download::plan(input),
        Some("migrateSettings") => serde_json::to_value(model::migrate_settings(&input)).map_err(|error| error.to_string()),
        _ => Err("不支持的扩展操作".into()),
    }
}

thread_local! {
    static VIEW: RefCell<ui::View> = RefCell::new(ui::View::default());
    static EDITOR: RefCell<Option<editor::Editor>> = const { RefCell::new(None) };
}
