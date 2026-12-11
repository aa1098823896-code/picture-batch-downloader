pub(super) mod site_rules;

use super::{BResult, J, chrome, document, global, obj, translate};
use js_sys::{Function, Reflect};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, UnwrapThrowExt};

#[derive(Clone)]
pub(super) struct SettingsDialog {
    active: Rc<RefCell<J>>,
    on_close: Rc<dyn Fn()>,
}

impl SettingsDialog {
    pub fn connect(on_close: impl Fn() + 'static) -> Self {
        Self { active: Rc::default(), on_close: Rc::new(on_close) }
    }

    pub fn is_open(&self) -> bool {
        self.active.borrow().get("open").truthy()
    }

    pub fn open(&self, section: Option<&str>) -> BResult<()> {
        if self.is_open() {
            return Ok(());
        }
        let document = document();
        let panel = document.m("createElement", &["dialog".into()]);
        let frame = document.m("createElement", &["iframe".into()]);
        let title = translate("图片批量下载设置");
        let location = chrome().get("runtime").m("getURL", &["settings.html".into()]).string();
        let hash = if section == Some("rename") { "#rename" } else { "" };
        frame.set("title", &title);
        frame.set("src", format!("{location}{hash}"));
        panel.set("className", "settings-dialog");
        panel.m("setAttribute", &["aria-label".into(), title.into()]);
        panel.m("append", &[frame]);
        panel.on("cancel", false, |event| {
            event.m("preventDefault", &[]);
            close(&event.get("currentTarget"));
        });
        panel.on("click", false, |event| {
            let panel = event.get("currentTarget");
            if event.get("target").0 != panel.0 {
                return;
            }
            let rect = panel.m("getBoundingClientRect", &[]);
            let x = event.get("clientX").num();
            let y = event.get("clientY").num();
            if x < rect.get("left").num() || x > rect.get("right").num()
                || y < rect.get("top").num() || y > rect.get("bottom").num()
            {
                close(&panel);
            }
        });
        let active = Rc::downgrade(&self.active);
        let on_close = self.on_close.clone();
        panel.on("close", false, move |event| {
            let panel = event.get("currentTarget");
            panel.m("remove", &[]);
            if let Some(active) = active.upgrade() && active.borrow().0 == panel.0 {
                *active.borrow_mut() = J::default();
            }
            on_close();
        });
        *self.active.borrow_mut() = panel.clone();
        document.get("body").m("append", std::slice::from_ref(&panel));
        if let Err(problem) = panel.call("showModal", &[]) {
            panel.m("remove", &[]);
            *self.active.borrow_mut() = J::default();
            return Err(problem);
        }
        Ok(())
    }

}

fn close(panel: &J) {
    if panel.none() {
        return;
    }
    let document = panel.get("firstElementChild").get("contentDocument");
    if !document.none() {
        let ctor: Function = global().get("Event").0.dyn_into().unwrap_throw();
        let args = super::list(["settings-close".into(), obj(&[("cancelable", true.into())])]);
        let event = Reflect::construct(&ctor, args.0.unchecked_ref()).unwrap_throw();
        if document.m("dispatchEvent", &[event.into()]).0.as_bool() == Some(false) {
            return;
        }
    }
    panel.m("close", &[]);
}
