use super::{BResult, J, SETTINGS, chrome, document, error, global, js_fn2, localize_tree, message, obj,
    send_request, settings::SettingsDialog, translate};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::spawn_local;

struct Popup {
    root: J,
    status: J,
    settings: RefCell<J>,
    window_request: J,
    dialog: SettingsDialog,
}

impl Popup {
    fn apply(&self, settings: J) {
        if settings.none() {
            return;
        }
        let dark = settings.get("dark").truthy();
        let theme = self.root.get("classList");
        theme.m("toggle", &["theme-dark".into(), dark.into()]);
        theme.m("toggle", &["theme-light".into(), (!dark).into()]);
        self.root.m("querySelector", &[".theme-button img".into()])
            .set("src", if dark { "icon-night-48.png" } else { "icon-48.png" });
        let shortcuts = settings.get("shortcuts");
        for (action, name) in [("side-panel", "open_panel"), ("scan-page", "scan_page"), ("scan-window", "scan_window")] {
            let key = shortcuts.get(name).string();
            let control = self.root.m("querySelector", &[format!("[data-action=\"{action}\"] kbd").into()]);
            control.set("hidden", !settings.get("shortcuts_enabled").truthy() || key.is_empty());
            control.set("textContent", key.get(3..).map_or_else(String::new, |key| format!("Alt + {key}")));
        }
        *self.settings.borrow_mut() = settings;
    }

    fn report(&self, problem: &wasm_bindgen::JsValue) {
        self.status.set("textContent", translate(&message(problem)));
    }

    async fn use_control(&self, action: &str) -> BResult<()> {
        match action {
            "side-panel" => {
                let window = self.window_request.clone().wait().await?;
                let id = window.get("id");
                if !id.num().is_finite() {
                    return Err(error("当前窗口尚未就绪"));
                }
                chrome().get("sidePanel").call("open", &[obj(&[("windowId", id)])])?.wait().await?;
            }
            "scan-page" | "scan-window" => {
                self.status.set("textContent", translate("正在提取…"));
                let window = self.window_request.clone().wait().await.unwrap_or_default();
                let scope = if action == "scan-window" { "window" } else { "page" };
                send_request(obj(&[("type", "standalone:scan".into()), ("scope", scope.into()),
                    ("window_id", window.get("id"))])).await?;
            }
            "toggle-theme" => {
                let mut settings = self.settings.borrow().clone();
                if settings.none() {
                    settings = load_settings().await?;
                }
                let copy = global().get("Object").m("assign", &[obj(&[]), settings.clone(),
                    obj(&[("dark", (!settings.get("dark").truthy()).into())])]);
                self.apply(copy.clone());
                chrome().get("storage").get("local").call("set", &[obj(&[(SETTINGS, copy)])])?.wait().await?;
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.status.set("textContent", "");
        global().m("close", &[]);
        Ok(())
    }
}

async fn load_settings() -> BResult<J> {
    let stored = chrome().get("storage").get("local").call("get", &[SETTINGS.into()])?.wait().await?.get(SETTINGS);
    if !stored.none() {
        return Ok(stored);
    }
    Ok(send_request(obj(&[("type", "standalone:settings".into())])).await?.get("settings"))
}

#[wasm_bindgen]
pub fn start_popup() {
    let document = document();
    let root = document.m("querySelector", &[".surface-popup".into()]);
    let status = document.m("querySelector", &["#status".into()]);
    let version = chrome().get("runtime").m("getManifest", &[]).get("version").string();
    document.m("querySelector", &["#version".into()]).set("textContent", format!("v{version}"));
    localize_tree(&document);
    let popup = Rc::new(Popup {
        root: root.clone(),
        status,
        settings: RefCell::default(),
        window_request: chrome().get("windows").m("getCurrent", &[]),
        dialog: SettingsDialog::connect(|| {}),
    });
    root.on("click", false, {
        let popup = popup.clone();
        move |event| {
            let button = event.get("target").call("closest", &["button[data-action]".into()]).unwrap_or_default();
            let action = button.get("dataset").get("action").string();
            if action == "open-settings" {
                if let Err(problem) = popup.dialog.open(None) {
                    popup.report(&problem);
                }
                return;
            }
            let popup = popup.clone();
            spawn_local(async move {
                if let Err(problem) = popup.use_control(&action).await {
                    popup.report(&problem);
                }
            });
        }
    });
    let updates = js_fn2({
        let popup = popup.clone();
        move |changes, area| {
            if area.string() == "local" {
                popup.apply(changes.get(SETTINGS).get("newValue"));
            }
            J::default()
        }
    });
    chrome().get("storage").get("onChanged").m("addListener", &[updates]);
    spawn_local(async move {
        match load_settings().await {
            Ok(settings) => popup.apply(settings),
            Err(problem) => popup.report(&problem),
        }
    });
}
