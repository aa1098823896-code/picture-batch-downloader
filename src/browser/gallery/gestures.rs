use std::rc::Rc;
use super::{Gallery, J, closest, data, document, global, later, list, matches, obj, prevent, query, query_all};

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

impl Point {
    fn event(event: &J) -> Self {
        Self { x: event.get("clientX").num(), y: event.get("clientY").num() }
    }
}

struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Bounds {
    fn element(element: &J) -> Self {
        let bounds = element.m("getBoundingClientRect", &[]);
        Self {
            left: bounds.get("left").num(), top: bounds.get("top").num(),
            right: bounds.get("right").num(), bottom: bounds.get("bottom").num(),
        }
    }

    fn contains(&self, point: Point) -> bool {
        point.x >= self.left && point.x <= self.right && point.y >= self.top && point.y <= self.bottom
    }

    fn intersects(&self, other: &Self) -> bool {
        self.right > other.left && self.bottom > other.top &&
            self.left < other.right.max(other.left + 1.0) && self.top < other.bottom.max(other.top + 1.0)
    }
}

pub(super) struct Drag {
    id: f64,
    container: J,
    start: Point,
    offset: Point,
    pointer: Point,
    overlay: J,
}

impl Drag {
    fn bounds(&self, point: Point) -> Bounds {
        let viewport = Bounds::element(&self.container);
        let start_x = viewport.left + self.offset.x;
        let start_y = viewport.top + self.offset.y;
        let x = point.x.max(viewport.left).min(viewport.right);
        let y = point.y.max(viewport.top).min(viewport.bottom);
        Bounds { left: start_x.min(x), top: start_y.min(y), right: start_x.max(x), bottom: start_y.max(y) }
    }

    fn render(&self) {
        if self.overlay.none() || !self.container.get("isConnected").truthy() {
            return;
        }
        let rect = self.bounds(self.pointer);
        let style = self.overlay.get("style");
        for (name, value) in [
            ("left", rect.left), ("top", rect.top), ("width", (rect.right - rect.left).max(1.0)),
            ("height", (rect.bottom - rect.top).max(1.0)),
        ] {
            style.set(name, format!("{value}px"));
        }
    }
}

impl Gallery {
    fn close_preview_dialog(self: &Rc<Self>, dialog: &J) {
        let close = query(dialog, "[data-action=close-preview],[data-action=close-resize]");
        if !close.none() {
            self.apply_control(close);
        }
    }

    fn finish_drag(&self) -> Option<Drag> {
        let drag = self.state.borrow_mut().drag.take()?;
        if !drag.overlay.none() {
            drag.overlay.m("remove", &[]);
        }
        Some(drag)
    }

    fn resume(self: &Rc<Self>) {
        let page = Rc::clone(self);
        later(0, move || page.event_result(page.flush()));
    }

    fn dragging(&self, event: &J) -> bool {
        let id = event.get("pointerId").num();
        self.state.borrow().drag.as_ref().is_some_and(|drag| drag.id == id)
    }

    fn box_start(&self, event: &J) {
        self.state.borrow_mut().suppressed_click = None;
        if event.get("pointerType").string() != "mouse" || !event.get("isPrimary").truthy() || event.get("button").num() != 0.0 {
            return;
        }
        let target = event.get("target");
        let container = closest(&target, "[data-box-select]");
        if container.none() {
            return;
        }
        let control = closest(&target, "button,input,select,textarea,a,[contenteditable]");
        if !control.none() && !matches(&control, ".asset-preview") {
            return;
        }
        self.finish_drag();
        let region = Bounds::element(&container);
        let point = Point::event(event);
        self.state.borrow_mut().drag = Some(Drag {
            id: event.get("pointerId").num(), container, start: point, pointer: point,
            offset: Point { x: point.x - region.left, y: point.y - region.top }, overlay: J::default(),
        });
    }

    fn box_move(self: &Rc<Self>, event: &J) {
        if !self.dragging(event) {
            return;
        }
        if self.state.borrow().drag.as_ref().is_some_and(|drag| !drag.container.get("isConnected").truthy()) {
            self.finish_drag();
            self.resume();
            return;
        }
        let mut state = self.state.borrow_mut();
        let Some(drag) = state.drag.as_mut() else { return };
        let point = Point::event(event);
        if drag.overlay.none() {
            if (point.x - drag.start.x).abs().max((point.y - drag.start.y).abs()) < 10.0 {
                return;
            }
            drag.overlay = document().m("createElement", &["div".into()]);
            drag.overlay.get("style").set("cssText", "position:fixed;pointer-events:none;z-index:10;border:1px solid #6c60ec;background:#6c60ec2b");
            document().get("body").m("append", &[drag.overlay.clone()]);
        }
        drag.pointer = point;
        drag.render();
    }

    fn box_end(self: &Rc<Self>, event: &J) {
        if !self.dragging(event) {
            return;
        }
        let Some(drag) = self.finish_drag() else { return };
        self.resume();
        if drag.overlay.none() || !drag.container.get("isConnected").truthy() {
            return;
        }
        let bounds = drag.bounds(Point::event(event));
        let keys: Vec<_> = query_all(&drag.container, "[data-asset-id]").into_iter()
            .filter(|asset| Bounds::element(asset).intersects(&bounds))
            .map(|asset| data(&asset, "assetId"))
            .collect();
        self.state.borrow_mut().suppressed_click = Some(drag.id);
        if !keys.is_empty() {
            self.dispatch(obj(&[("name", "box-select".into()), ("value", list(keys))]));
        }
    }

    fn connect_box_gestures(self: &Rc<Self>) {
        let window = global();
        self.event(&self.app, "pointerdown", false, |page, event| page.box_start(&event));
        self.event(&self.app, "selectstart", false, |page, event| {
            if page.state.borrow().drag.is_some() {
                prevent(&event);
            }
        });
        self.event(&window, "pointermove", false, |page, event| page.box_move(&event));
        self.event(&window, "scroll", true, |page, _| {
            if let Some(drag) = &page.state.borrow().drag {
                drag.render();
            }
        });
        self.event(&window, "pointerup", false, |page, event| page.box_end(&event));
        self.event(&self.app, "click", true, |page, event| {
            let suppressed = page.state.borrow_mut().suppressed_click.take();
            if suppressed == event.get("pointerId").0.as_f64() && suppressed.is_some() && event.get("detail").num() > 0.0 {
                prevent(&event);
                event.m("stopImmediatePropagation", &[]);
            }
        });
        self.event(&window, "pointercancel", false, |page, event| {
            if page.dragging(&event) {
                page.finish_drag();
                page.resume();
            }
        });
        self.event(&window, "blur", false, |page, _| {
            if page.finish_drag().is_some() {
                page.resume();
            }
        });
    }

    pub(super) fn connect_gestures(self: &Rc<Self>) {
        if self.surface == "gallery" {
            self.connect_box_gestures();
        }
        self.event(&self.app, "cancel", true, |page, event| {
            let target = event.get("target");
            if matches(&target, "dialog[data-modal]") {
                prevent(&event);
                page.close_preview_dialog(&target);
            }
        });
        self.event(&self.app, "click", false, |page, event| {
            let target = event.get("target");
            if matches(&target, "dialog[data-modal]") && !Bounds::element(&target).contains(Point::event(&event)) {
                page.close_preview_dialog(&target);
            }
        });
        if self.surface == "settings" {
            self.event(&global(), "hashchange", false, |page, _| page.highlight_settings());
        }
        if !self.embedded_settings.none() {
            self.event(&document(), "settings-close", false, |page, event| {
                prevent(&event);
                page.detached(Rc::clone(page).close_settings());
            });
            self.event(&document(), "keydown", false, |page, event| {
                if event.get("key").string() == "Escape" && !event.get("defaultPrevented").truthy() &&
                    !event.get("isComposing").truthy()
                {
                    prevent(&event);
                    page.detached(Rc::clone(page).close_settings());
                }
            });
        }
    }
}
