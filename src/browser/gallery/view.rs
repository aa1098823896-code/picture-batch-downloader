use std::collections::HashMap;
use std::rc::Rc;

use super::{
    BResult, Gallery, J, Selection, closest, core_call, data, document, global, list,
    localize_tree, obj, query, query_all, same, translate,
};

pub(super) struct Card {
    node: J,
    check: J,
    size: J,
}

#[derive(Clone)]
struct Identity {
    id: J,
    action: J,
    value: J,
    region: J,
}

pub(super) struct DialogReturn {
    focus: Option<Identity>,
    scroll_top: J,
}

fn region(control: &J) -> J {
    let parent = closest(control, ".asset-card,.asset-section,.settings-block,.settings-heading,#asset-inspector,.filterbar,.toolbar,.collection-tabs,.workbench-rail,.bottom-bar,dialog");
    for label in [parent.get("id"), data(&parent, "assetId"), parent.get("classList").at(0)] {
        if label.truthy() {
            return label;
        }
    }
    "".into()
}

fn identity(app: &J, control: &J) -> Option<Identity> {
    let action = data(control, "action");
    if !action.truthy() || !app.m("contains", &[control.clone()]).truthy() {
        return None;
    }
    Some(Identity { id: control.get("id"), action, value: data(control, "value"), region: region(control) })
}

fn restore_control(controls: &[J], identity: &Identity) -> Option<J> {
    let same_action = |target: &J| {
        same(&data(target, "action"), &identity.action) && same(&data(target, "value"), &identity.value)
    };
    controls.iter().find(|target| identity.id.truthy() && same(&target.get("id"), &identity.id))
        .or_else(|| controls.iter().find(|target| same_action(target) && same(&region(target), &identity.region)))
        .or_else(|| controls.iter().find(|target| same_action(target)))
        .cloned()
}

fn scroll(node: &J, top: J, left: J) {
    if !node.none() {
        node.m("scrollTo", &[obj(&[("top", top), ("left", left), ("behavior", "instant".into())])]);
    }
}

pub(super) fn json_equal(left: &J, right: &J) -> bool {
    let stringify = |value: &J| js_sys::JSON::stringify(&value.0).ok().and_then(|text| text.as_string());
    stringify(left) == stringify(right)
}

impl Gallery {
    pub(super) fn render(self: &Rc<Self>, action: Option<&J>) -> BResult<J> {
        let focused = document().get("activeElement");
        let focus_identity = identity(&self.app, &focused);
        let selection_start = focused.get("selectionStart");
        let caret = selection_start.0.as_f64().is_some().then(|| [selection_start, focused.get("selectionEnd")]);
        let previous_dialog = query(&self.app, "dialog:modal");
        let name = action.map(|action| action.get("name").string()).unwrap_or_default();
        let searching = matches!(name.as_str(), "filter-query" | "filter-source");
        let (previous_settings, pending, cached_cards) = {
            let state = self.state.borrow();
            (
                state.settings.clone(), state.queued_render || state.queued_capture.is_some(),
                list(state.cards.keys().map(|key| J::from(key.as_str()))),
            )
        };
        let inspector_open = if self.surface == "gallery" {
            (!global().m("matchMedia", &["(max-width: 940px)".into()]).get("matches").truthy()).into()
        } else { J::default() };
        let output = core_call(obj(&[
            ("op", "view".into()), ("surface", self.surface.as_str().into()),
            ("settings", previous_settings.clone()), ("action", action.cloned().unwrap_or_default()),
            ("version", self.version.clone()), ("inspector_open", inspector_open),
            ("force_render", pending.into()),
            ("allow_same_results", (searching && previous_dialog.none() && !pending).into()),
            ("size_updates", self.sizes.as_ref().map(|sizes| sizes.updates()).unwrap_or_default()),
            ("dialog_only", true.into()), ("embedded_settings", (!self.embedded_settings.none()).into()),
            ("cached_cards", cached_cards),
        ]))?;
        if let Some(sizes) = &self.sizes {
            sizes.acknowledge();
        }
        let settings = output.get("settings");
        let settings = if settings.none() { previous_settings.clone() } else { settings };
        self.state.borrow_mut().settings = settings.clone();
        let html = output.get("html");
        if html.none() {
            return Ok(output.get("effect"));
        }
        let settings_changed = !json_equal(&previous_settings, &settings);
        let template = document().m("createElement", &["template".into()]);
        template.set("innerHTML", html);
        let content = template.get("content");
        localize_tree(&content);
        if !previous_dialog.none() {
            previous_dialog.m("close", &[]);
        }
        if output.get("dialog_only").truthy() {
            if !previous_dialog.none() {
                previous_dialog.m("remove", &[]);
            }
            self.app.get("firstElementChild").m("append", &[content]);
        } else {
            if searching && !settings_changed && previous_dialog.none() && !pending {
                self.replace_results(&content);
            } else {
                self.replace_view(&content);
            }
            if name == "close-tab" {
                let prefix = format!("{}:", action.unwrap().get("value").string());
                self.state.borrow_mut().cards.retain(|key, _| !key.starts_with(&prefix));
            }
        }
        if let Some(sizes) = &self.sizes {
            sizes.rendered(&output.get("size_probes"), output.get("watch_sizes").truthy());
        }

        let dialog = query(&self.app, "dialog[data-modal]");
        let opens = !dialog.none();
        let closes = !previous_dialog.none() && !opens;
        if opens {
            if previous_dialog.none() {
                self.state.borrow_mut().dialog_return = Some(DialogReturn {
                    focus: focus_identity.clone(),
                    scroll_top: query(&self.app, ".gallery-results").get("scrollTop"),
                });
            }
            dialog.m("showModal", &[]);
            self.focus_control(&output, focus_identity.as_ref(), caret, &focused, &previous_dialog);
        } else if closes {
            let restore = self.state.borrow_mut().dialog_return.take();
            self.focus_control(&output, restore.as_ref().and_then(|item| item.focus.as_ref()), caret, &focused, &previous_dialog);
            if let Some(restore) = restore.filter(|item| !item.scroll_top.none()) {
                scroll(&query(&self.app, ".gallery-results"), restore.scroll_top, J::default());
            }
        } else {
            self.state.borrow_mut().dialog_return = None;
            self.focus_control(&output, focus_identity.as_ref(), caret, &focused, &previous_dialog);
        }
        if settings_changed {
            self.save_settings(settings);
        }
        Ok(output.get("effect"))
    }

    fn focus_control(
        &self, output: &J, restore: Option<&Identity>, caret: Option<[J; 2]>,
        before: &J, previous_dialog: &J,
    ) {
        let focus = output.get("focus");
        let requested = if focus.0.is_string() { focus } else { focus.get("action") };
        if !requested.truthy() && previous_dialog.none() && same(&document().get("activeElement"), before) {
            return;
        }
        let controls = query_all(&self.app, "[data-action]");
        let active = controls.iter().find(|control| requested.truthy() &&
            (same(&data(control, "action"), &requested) || same(&control.get("id"), &requested)))
            .cloned().or_else(|| restore.and_then(|restore| restore_control(&controls, restore)));
        if let Some(active) = active {
            active.m("focus", &[obj(&[("preventScroll", true.into())])]);
            if let Some(caret) = caret.filter(|_| active.get("selectionStart").0.as_f64().is_some()) {
                active.m("setSelectionRange", &caret);
            }
        }
    }

    fn replace_results(&self, content: &J) {
        self.update_cards(content);
        let results = query(&self.app, ".gallery-results");
        results.m("replaceChildren", &query(content, ".gallery-results").get("childNodes").items());
        for selector in [".toolbar", ".asset-summary", ".asset-meters", ".inspector-actions", "[data-action=\"copy-links\"]"] {
            let next = query(content, selector);
            let previous = query(&self.app, selector);
            if !next.none() && !previous.none() {
                previous.m("replaceWith", &[next]);
            }
        }
        self.state.borrow_mut().selection = Some(Selection::new(&self.app));
    }

    fn replace_view(&self, content: &J) {
        let viewport = document().get("scrollingElement");
        let scroll_top = viewport.get("scrollTop");
        let positions = [".gallery-results", "#asset-inspector", ".collection-tabs", ".settings-scroll"].map(|selector| {
            let region = query(&self.app, selector);
            (selector, region.get("scrollTop"), region.get("scrollLeft"))
        });
        let open_panels: Vec<_> = query_all(&self.app, "details[id][open]").iter().map(|element| element.get("id")).collect();
        let current_rules = query(&self.app, "#site-rules-panel");
        if !current_rules.none() {
            let replacement = query(content, "#site-rules-panel");
            if !replacement.none() {
                replacement.m("replaceWith", &[current_rules]);
            }
        }
        self.update_cards(content);
        self.app.m("replaceChildren", &[content.clone()]);
        if self.surface != "settings" {
            self.state.borrow_mut().selection = Some(Selection::new(&self.app));
        }
        self.highlight_settings();
        for id in open_panels {
            let panel = document().m("getElementById", &[id]);
            if !panel.none() {
                panel.set("open", true);
            }
        }
        for (selector, top, left) in positions {
            if top.truthy() || left.truthy() {
                scroll(&query(&self.app, selector), top, left);
            }
        }
        if scroll_top.truthy() {
            scroll(&viewport, scroll_top, J::default());
        }
    }

    fn update_cards(&self, content: &J) {
        let next_cards = query_all(content, ".asset-card");
        let mut state = self.state.borrow_mut();
        if !next_cards.is_empty() {
            let previous_images: HashMap<_, _> = query_all(&self.app, "[data-asset-id] img").into_iter()
                .map(|image| (data(&closest(&image, "[data-asset-id]"), "assetId").string(), image))
                .collect();
            for node in next_cards {
                let key = data(&node, "assetId").string();
                let image = query(&node, "img");
                if !image.none() {
                    if let Some(previous) = previous_images.get(&key).filter(|previous|
                        same(&image.m("getAttribute", &["src".into()]), &previous.m("getAttribute", &["src".into()])))
                    {
                        image.m("replaceWith", &[previous.clone()]);
                    }
                }
                state.cards.insert(key, Card {
                    check: query(&node, ".card-check"),
                    size: query(&node, "[data-original-size]"),
                    node,
                });
            }
        }
        for slot in query_all(content, "[data-card-key]") {
            let key = data(&slot, "cardKey").string();
            if let Some(card) = state.cards.get(&key) {
                let checked = data(&slot, "selected").string() == "true";
                let dimensions = translate(&data(&slot, "size").string());
                if card.size.get("textContent").string() != dimensions {
                    card.size.set("textContent", dimensions);
                }
                if card.check.get("checked").truthy() != checked {
                    card.check.set("checked", checked);
                }
                card.node.get("classList").m("toggle", &["is-selected".into(), checked.into()]);
                slot.m("replaceWith", &[card.node.clone()]);
            }
        }
    }
}
