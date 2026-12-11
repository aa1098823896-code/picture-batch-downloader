mod actions;
mod gestures;
mod selection;
mod sizes;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use wasm_bindgen::{JsValue, closure::Closure, prelude::wasm_bindgen};
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::{
    BResult, J, SETTINGS, chrome, core_call, document, error, global, list, localize_tree, message, obj,
    send_request as request, translate, translate_bindings, ui_language,
};
use super::settings::SettingsDialog;
use gestures::Drag;
use selection::Selection;
use sizes::Sizes;
use view::{Card, DialogReturn};

pub(super) fn query(node: &J, selector: &str) -> J {
    if node.none() { J::default() } else { node.m("querySelector", &[selector.into()]) }
}

pub(super) fn query_all(node: &J, selector: &str) -> Vec<J> {
    node.m("querySelectorAll", &[selector.into()]).items()
}

fn matches(node: &J, selector: &str) -> bool {
    node.get("matches").0.is_function() && node.m("matches", &[selector.into()]).truthy()
}

fn closest(node: &J, selector: &str) -> J {
    if node.get("closest").0.is_function() { node.m("closest", &[selector.into()]) } else { J::default() }
}

fn data(node: &J, key: &str) -> J {
    node.get("dataset").get(key)
}

fn same(left: &J, right: &J) -> bool {
    left.0 == right.0
}

fn or_text(value: J, fallback: &str) -> String {
    if value.truthy() { value.string() } else { fallback.to_owned() }
}

fn prevent(event: &J) {
    event.m("preventDefault", &[]);
}

fn later(delay: u32, task: impl FnOnce() + 'static) -> J {
    global().m("setTimeout", &[J(Closure::once_into_js(task)), delay.into()])
}

fn location_hash() -> String {
    global().get("location").get("hash").string()
}

fn is_id(value: &J) -> bool {
    value.0.as_f64().is_some_and(|number| number.is_finite() && number.fract() == 0.0)
}

#[derive(Default)]
struct State {
    window_id: J,
    cards: HashMap<String, Card>,
    settings: J,
    selection: Option<Selection>,
    scan_generation: u32,
    busy_zip: bool,
    last_download: J,
    drag: Option<Drag>,
    suppressed_click: Option<f64>,
    composing_input: J,
    queued_render: bool,
    queued_capture: Option<J>,
    dialog_return: Option<DialogReturn>,
    latest_settings_write: J,
}

struct Gallery {
    app: J,
    status: J,
    surface: String,
    version: J,
    embedded_settings: J,
    state: RefCell<State>,
    sizes: Option<Rc<Sizes>>,
    settings_dialog: Option<SettingsDialog>,
}

impl Gallery {
    fn notice(&self, text: &str) {
        if !self.status.none() {
            self.status.set("textContent", translate(text));
        }
    }

    fn detached(self: &Rc<Self>, future: impl Future<Output = BResult<J>> + 'static) {
        let page = Rc::clone(self);
        spawn_local(async move {
            if let Err(failure) = future.await {
                page.notice(&message(&failure));
            }
        });
    }

    fn editing_view(&self) -> bool {
        let state = self.state.borrow();
        !state.composing_input.none() || state.drag.is_some() || self.settings_dialog.as_ref().is_some_and(SettingsDialog::is_open)
            || !query(&self.app, "dialog:modal").none()
    }

    fn capture(self: &Rc<Self>, response: J) -> BResult<J> {
        if self.editing_view() {
            self.state.borrow_mut().queued_capture = Some(response);
            return Ok(J::default());
        }
        let captures = response.get("captures");
        core_call(obj(&[("op", "galleryCaptures".into()), ("captures", captures.clone())]))?;
        self.state.borrow_mut().cards.clear();
        if let Some(sizes) = &self.sizes {
            sizes.set_captures(&captures);
        }
        self.render(None)?;
        let issues = response.get("issues");
        if issues.get("length").truthy() {
            self.notice(&translate_bindings(
                "有 {count} 个页面未读到。首个原因：{message}",
                &obj(&[("count", issues.get("length")), ("message", translate(&issues.at(0).get("message").string()).into())]),
            ));
        }
        Ok(J::default())
    }

    fn refresh(self: &Rc<Self>) -> BResult<J> {
        if self.editing_view() {
            self.state.borrow_mut().queued_render = true;
            Ok(J::default())
        } else {
            self.render(None)
        }
    }

    fn flush(self: &Rc<Self>) -> BResult<J> {
        if self.editing_view() {
            return Ok(J::default());
        }
        let (capture, render) = {
            let mut state = self.state.borrow_mut();
            (state.queued_capture.take(), std::mem::take(&mut state.queued_render))
        };
        if let Some(capture) = capture {
            self.capture(capture)
        } else if render {
            self.render(None)
        } else {
            Ok(J::default())
        }
    }

    fn highlight_settings(&self) {
        if self.surface != "settings" {
            return;
        }
        let links = query_all(&self.app, ".settings-nav a");
        let hash = location_hash();
        let active = links.iter().position(|link| link.get("hash").string() == hash).unwrap_or(0);
        for (index, link) in links.iter().enumerate() {
            if index == active {
                link.m("setAttribute", &["aria-current".into(), "location".into()]);
            } else {
                link.m("removeAttribute", &["aria-current".into()]);
            }
        }
    }

    async fn scan(self: Rc<Self>, scope: String, open: bool, tab_id: J) -> BResult<J> {
        let (generation, window_id) = {
            let mut state = self.state.borrow_mut();
            state.scan_generation = state.scan_generation.wrapping_add(1);
            (state.scan_generation, state.window_id.clone())
        };
        self.notice("正在提取…");
        let answer = request(obj(&[
            ("type", "standalone:scan".into()), ("scope", scope.into()), ("open", open.into()),
            ("tab_id", tab_id), ("window_id", window_id),
        ])).await;
        if generation != self.state.borrow().scan_generation {
            return Ok(J::default());
        }
        let answer = answer?;
        self.notice("");
        if open { Ok(J::default()) } else { self.capture(answer) }
    }

    fn save_settings(self: &Rc<Self>, snapshot: J) {
        let previous = self.state.borrow().latest_settings_write.clone();
        let page = Rc::clone(self);
        let write = future_to_promise(async move {
            if !previous.none() {
                let _ = previous.wait().await;
            }
            let storage = chrome().get("storage").get("local");
            let result = match storage.call("set", &[obj(&[(SETTINGS, snapshot)])]) {
                Ok(reply) => reply.wait().await,
                Err(failure) => Err(failure),
            };
            if let Err(failure) = result {
                page.notice(&message(&failure));
            }
            Ok(JsValue::UNDEFINED)
        });
        self.state.borrow_mut().latest_settings_write = J(write.into());
    }

    fn apply_control(self: &Rc<Self>, control: J) {
        let value = data(&control, "value");
        let value = if value.none() { control.get("value") } else { value };
        let checked = matches(&control, "input[type=checkbox],input[type=radio]")
            .then(|| control.get("checked")).unwrap_or_default();
        self.dispatch(obj(&[
            ("name", data(&control, "action")),
            ("value", if value.none() { "".into() } else { value }),
            ("checked", checked),
        ]));
    }

    fn dispatch(self: &Rc<Self>, action: J) {
        let result = (|| -> BResult<J> {
            if action.get("name").string() == "open-settings" && self.surface != "settings" {
                if let Some(dialog) = &self.settings_dialog {
                    let section = action.get("value").string();
                    dialog.open(Some(&section))?;
                }
            } else {
                let applied = self.state.borrow().selection.as_ref().is_some_and(|selection| selection.apply(&action));
                if !applied {
                    self.perform(self.render(Some(&action))?)?;
                }
            }
            self.flush()
        })();
        if let Err(failure) = result {
            self.notice(&message(&failure));
        }
    }

    fn event(self: &Rc<Self>, node: &J, name: &str, capture: bool, handler: impl Fn(&Rc<Self>, J) + 'static) {
        let page = Rc::clone(self);
        node.on(name, capture, move |event| handler(&page, event));
    }

    fn event_result(&self, result: BResult<J>) {
        if let Err(failure) = result {
            self.notice(&message(&failure));
        }
    }

    fn connect_events(self: &Rc<Self>) {
        self.connect_gestures();
        let control = |event: &J| closest(&event.get("target"), "[data-action]");
        self.event(&self.app, "click", false, move |page, event| {
            let target = control(&event);
            if !target.none() && !matches(&target, "input,select,textarea") {
                prevent(&event);
                page.apply_control(target);
            }
        });
        self.event(&self.app, "change", false, move |page, event| {
            let target = control(&event);
            if matches(&target, "select,input[type=checkbox],input[type=radio],input[type=file]") {
                page.apply_control(target);
            }
        });
        self.event(&self.app, "compositionstart", false, move |page, event| {
            let target = control(&event);
            if matches(&target, "input,textarea") {
                page.state.borrow_mut().composing_input = target;
            }
        });
        self.event(&self.app, "compositionend", false, move |page, event| {
            let target = control(&event);
            if !same(&target, &page.state.borrow().composing_input) {
                return;
            }
            let page = Rc::clone(page);
            later(0, move || {
                {
                    let mut state = page.state.borrow_mut();
                    if !same(&target, &state.composing_input) {
                        return;
                    }
                    state.composing_input = J::default();
                }
                if target.get("isConnected").truthy() {
                    page.apply_control(target);
                }
                page.event_result(page.flush());
            });
        });
        self.event(&self.app, "input", false, move |page, event| {
            let target = control(&event);
            if !event.get("isComposing").truthy() && !same(&target, &page.state.borrow().composing_input)
                && matches(&target, "textarea,input:not([type=checkbox],[type=radio],[type=file],[name=width])")
            {
                page.apply_control(target);
            }
        });
        self.event(&self.app, "submit", false, |page, event| {
            let form = event.get("target");
            if matches(&form, "form[data-resize-form]") {
                prevent(&event);
                page.dispatch(obj(&[
                    ("name", "apply-resize".into()), ("value", form.get("elements").get("width").get("value")),
                ]));
            }
        });
        let page = Rc::clone(self);
        let change = Closure::<dyn FnMut(JsValue, JsValue)>::new(move |changes: JsValue, area: JsValue| {
            let change = J(changes).get(SETTINGS);
            if area.as_string().as_deref() != Some("local") || change.none() {
                return;
            }
            let incoming = change.get("newValue");
            let incoming = if incoming.truthy() { incoming } else { obj(&[]) };
            if view::json_equal(&incoming, &page.state.borrow().settings) {
                return;
            }
            page.state.borrow_mut().settings = incoming;
            page.event_result(page.refresh());
        });
        chrome().get("storage").get("onChanged").m("addListener", &[J(change.into_js_value())]);
    }

    fn connect_panel_tabs(self: &Rc<Self>) {
        let page = Rc::clone(self);
        let activated = Closure::<dyn FnMut(JsValue)>::new(move |info| {
            let info = J(info);
            if !same(&info.get("windowId"), &page.state.borrow().window_id) {
                return;
            }
            let work = Rc::clone(&page);
            page.detached(async move {
                let tab = chrome().get("tabs").call("get", &[info.get("tabId")])?.wait().await.unwrap_or_default();
                if tab.get("active").truthy() && is_web_page(&tab) {
                    work.scan("page".to_owned(), false, tab.get("id")).await?;
                }
                Ok(J::default())
            });
        });
        chrome().get("tabs").get("onActivated").m("addListener", &[J(activated.into_js_value())]);

        let page = Rc::clone(self);
        let updated = Closure::<dyn FnMut(JsValue, JsValue, JsValue)>::new(move |id, change, tab| {
            let tab = J(tab);
            if J(change).get("status").string() == "complete" && tab.get("active").truthy()
                && same(&tab.get("windowId"), &page.state.borrow().window_id) && is_web_page(&tab)
            {
                page.detached(Rc::clone(&page).scan("page".to_owned(), false, J(id)));
            }
        });
        chrome().get("tabs").get("onUpdated").m("addListener", &[J(updated.into_js_value())]);
    }

    async fn start(self: Rc<Self>) -> BResult<J> {
        if let Some(sizes) = &self.sizes {
            let page = Rc::downgrade(&self);
            sizes.connect(move || {
                if let Some(page) = page.upgrade() {
                    page.event_result(page.refresh());
                }
            });
        }
        document().get("documentElement").set("lang", ui_language());
        if !self.embedded_settings.none() {
            document().get("documentElement").get("classList").m("add", &["embedded-settings".into()]);
        }
        localize_tree(&document());
        let current = chrome().get("windows").call("getCurrent", &[]);
        let stored = chrome().get("storage").get("local").call("get", &[list([SETTINGS.into(), "Imagepage".into()])])?;
        let current = if let Ok(current) = current { current.wait().await.unwrap_or_default() } else { J::default() };
        let stored = stored.wait().await?;
        let saved = stored.get(SETTINGS);
        let initial = if !saved.get("drag_download").none() {
            saved
        } else {
            request(obj(&[("type", "standalone:settings".into())])).await?.get("settings")
        };
        {
            let mut state = self.state.borrow_mut();
            state.window_id = current.get("id");
            state.settings = initial;
        }
        self.render(None)?;
        self.connect_events();
        if self.surface == "settings" {
            super::settings::site_rules::connect(query(&self.app, "#site-rules-panel"));
        }
        let hash = location_hash();
        let id = hash.strip_prefix('#').unwrap_or(&hash);
        if self.surface == "settings" && !id.is_empty() {
            let section = document().m("getElementById", &[id.into()]);
            if !section.none() {
                section.m("scrollIntoView", &[obj(&[("block", "start".into())])]);
            }
        }
        if self.surface == "gallery" {
            if !id.is_empty() {
                return self.capture(request(obj(&[("type", "standalone:read".into()), ("id", id.into())])).await?);
            }
            let legacy = stored.get("Imagepage");
            let exact = legacy.get("image").items().into_iter().find(|tab| same(&tab.get("id"), &legacy.get("active")));
            if let Some(id) = exact.map(|tab| tab.get("id")).filter(is_id) {
                return self.scan("page".to_owned(), false, id).await;
            }
        } else if self.surface == "panel" {
            self.connect_panel_tabs();
            return self.scan("page".to_owned(), false, J::default()).await;
        }
        Ok(J::default())
    }
}

fn is_web_page(tab: &J) -> bool {
    let url = tab.get("url").string();
    url.starts_with("http://") || url.starts_with("https://")
}

#[wasm_bindgen]
pub fn start_gallery() {
    let doc = document();
    let app = query(&doc, "#app");
    let surface = data(&doc.get("body"), "surface").string();
    let embedded_settings = if surface == "settings" {
        closest(&global().get("frameElement"), "dialog.settings-dialog")
    } else { J::default() };
    let sizes = (surface != "settings").then(|| Rc::new(Sizes::new(app.clone())));
    let page = Rc::new_cyclic(|weak: &std::rc::Weak<Gallery>| Gallery {
        app, status: query(&doc, "#status"), settings_dialog: (surface != "settings").then(|| {
            let weak = weak.clone();
            SettingsDialog::connect(move || {
                if let Some(page) = weak.upgrade() {
                    page.event_result(page.flush());
                }
            })
        }), surface, embedded_settings, sizes,
        version: chrome().get("runtime").m("getManifest", &[]).get("version"),
        state: RefCell::new(State { settings: obj(&[]), ..State::default() }),
    });
    page.detached(Rc::clone(&page).start());
}
