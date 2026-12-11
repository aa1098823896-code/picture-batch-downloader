use std::{
    cell::{Cell, RefCell},
    f64::consts::PI,
    rc::Rc,
};

use wasm_bindgen::{JsValue, closure::Closure, prelude::wasm_bindgen};
use wasm_bindgen_futures::spawn_local;

use super::{
    BResult, J, SETTINGS, chrome, core_call, document, error, global, js_fn, list, localize_tree, message, obj, translate,
    translate_bindings,
    transfer::{construct, encode_canvas, save_editor_blob, source_blob, with_lock},
};

const CROP_FIELDS: [&str; 4] = ["x", "y", "width", "height"];
const TONE_FIELDS: [&str; 6] = ["brightness", "contrast", "saturation", "warmth", "blur", "filter"];

fn by_id(id: &str) -> J {
    document().m("getElementById", &[id.into()])
}

fn action(name: &str) -> J {
    document().m("querySelector", &[format!("[data-action={name}]").into()])
}

fn fields(form: &J) -> J {
    form.get("elements")
}

fn number(fields: &J, name: &str) -> f64 {
    fields.get(name).get("valueAsNumber").num()
}

fn value(fields: &J, name: &str) -> String {
    fields.get(name).get("value").string()
}

fn geometry(op: u32, [a, b, c, d]: [f64; 4]) -> Option<[f64; 4]> {
    crate::EDITOR.with_borrow(|editor| editor.as_ref()?.geometry(op, a, b, c, d))
}

fn appearance_filter(appearance: &J, scale: f64) -> String {
    let mut effects = Vec::with_capacity(6);
    for (property, filter) in [("brightness", "brightness"), ("contrast", "contrast"), ("saturation", "saturate")] {
        let value = appearance.get(property).num();
        if value != 100.0 {
            effects.push(format!("{filter}({value}%)"));
        }
    }
    match appearance.get("filter").string().as_str() {
        "grayscale" => effects.push("grayscale(1)".into()),
        "invert" => effects.push("invert(1)".into()),
        "sepia" => effects.push("sepia(1)".into()),
        _ => (),
    }
    let warmth = appearance.get("warmth").num();
    let blur = appearance.get("blur").num();
    if warmth != 0.0 {
        effects.push(format!("sepia({}%)", 0.65 * warmth));
    }
    if blur != 0.0 {
        effects.push(format!("blur({}px)", blur * scale));
    }
    if effects.is_empty() { "none".into() } else { effects.join(" ") }
}

fn point_coordinates(point: &J) -> [J; 2] {
    [point.get("x"), point.get("y")]
}

fn paint_mark(context: &J, mark: &J) -> BResult<()> {
    context.call("save", &[])?;
    let color = mark.get("color");
    context.set("fillStyle", color.clone());
    context.set("strokeStyle", color);
    let kind = mark.get("type").string();
    if kind == "text" {
        context.set("globalAlpha", mark.get("opacity"));
        context.set("font", format!("600 {}px \"Segoe UI\", \"Microsoft YaHei UI\", sans-serif", mark.get("size").num()));
        context.set("textAlign", mark.get("align"));
        context.set("textBaseline", mark.get("baseline"));
        context.set("shadowColor", "#0009");
        context.set("shadowBlur", 2);
        context.call("fillText", &[mark.get("text"), mark.get("x"), mark.get("y"), mark.get("maxWidth")])?;
    } else {
        let points = mark.get("points").items();
        let first = &points[0];
        let end = points.last().unwrap();
        let [x, y] = point_coordinates(first).map(|v| v.num());
        let [end_x, end_y] = point_coordinates(end).map(|v| v.num());
        let (dx, dy) = (end_x - x, end_y - y);
        let stroke = mark.get("stroke");
        context.set("lineWidth", stroke.clone());
        context.set("lineJoin", "round");
        context.set("lineCap", "round");
        context.call("beginPath", &[])?;
        match kind.as_str() {
            "rectangle" => {
                context.call("rect", &[x.into(), y.into(), dx.into(), dy.into()])?;
            }
            "ellipse" => {
                context.call("ellipse", &[(x + dx / 2.0).into(), (y + dy / 2.0).into(),
                    (dx.abs() / 2.0).into(), (dy.abs() / 2.0).into(), 0.into(), 0.into(), (2.0 * PI).into()])?;
            }
            _ => {
                context.call("moveTo", &point_coordinates(first))?;
                for point in &points[1..] {
                    context.call("lineTo", &point_coordinates(point))?;
                }
                if kind == "arrow" && (dx != 0.0 || dy != 0.0) {
                    let direction = dy.atan2(dx);
                    let length = (dx.hypot(dy) / 2.0).min((stroke.num() * 3.0).max(8.0));
                    for angle in [direction + PI / 6.0, direction - PI / 6.0] {
                        context.call("moveTo", &point_coordinates(end))?;
                        context.call("lineTo", &[(end_x - length * angle.cos()).into(), (end_y - length * angle.sin()).into()])?;
                    }
                }
            }
        }
        context.call("stroke", &[])?;
    }
    context.call("restore", &[])?;
    Ok(())
}

fn paint(canvas: &J, image: &J, edits: &[J], view: &J, white: bool, appearance: Option<J>, draft: Option<J>) -> BResult<()> {
    let size = view.get("size");
    let scale = canvas.get("width").num() / size.get("width").num();
    let context = canvas.call("getContext", &["2d".into()])?;
    context.call("reset", &[])?;
    if white {
        context.set("fillStyle", "#fff");
        context.call("fillRect", &[0.into(), 0.into(), canvas.get("width"), canvas.get("height")])?;
    }
    context.call("scale", &[scale.into(), (canvas.get("height").num() / size.get("height").num()).into()])?;
    context.set("imageSmoothingQuality", "high");
    let mut marks = Vec::new();
    if let Some(draft) = draft {
        context.call("save", &[])?;
        marks.push(draft);
    }
    // Every intermediate clip and annotation stays in its own image coordinate space.
    for edit in edits[..view.get("active").num() as usize].iter().rev() {
        let mark = edit.get("mark");
        let matrix = edit.get("matrix");
        if mark.truthy() {
            context.call("save", &[])?;
            marks.push(mark);
        } else if matrix.truthy() {
            context.call("beginPath", &[])?;
            context.call("rect", &[0.into(), 0.into(), edit.get("width"), edit.get("height")])?;
            context.call("clip", &[])?;
            context.call("transform", &matrix.items())?;
        }
    }
    let appearance = appearance.unwrap_or_else(|| view.get("appearance"));
    context.set("filter", appearance_filter(&appearance, scale));
    context.call("drawImage", &[image.clone(), 0.into(), 0.into()])?;
    while let Some(mark) = marks.pop() {
        context.call("restore", &[])?;
        paint_mark(&context, &mark)?;
    }
    Ok(())
}

fn edit_command(command: &str, fields: J) -> BResult<J> {
    let input = if fields.none() { obj(&[]) } else { fields };
    input.set("op", "editor");
    input.set("action", command);
    core_call(input)
}

struct Pointer {
    id: f64,
    screen: [f64; 2],
    start: [f64; 2],
    moved: bool,
    mark: J,
}

struct EditorUi {
    image: J,
    status: J,
    preview: J,
    crop: J,
    resize: J,
    tone: J,
    annotation: J,
    annotation_options: J,
    outline: J,
    format: J,
    quality: J,
    view: RefCell<J>,
    edits: RefCell<Vec<J>>,
    drag: RefCell<Option<Pointer>>,
    generation: Cell<u32>,
    preview_scheduled: Cell<bool>,
    saving: Cell<bool>,
    prepared: RefCell<Option<(ExportOptions, J)>>,
}

#[derive(PartialEq)]
struct ExportOptions {
    format: String,
    quality: f64,
}

impl EditorUi {
    fn tell(&self, text: &str) {
        self.status.set("textContent", translate(text));
    }

    fn report(&self, failure: JsValue) {
        self.tell(&message(&failure));
    }

    fn view_size(&self) -> [f64; 2] {
        let size = self.view.borrow().get("size");
        [size.get("width").num(), size.get("height").num()]
    }

    fn crop_values(&self) -> [f64; 4] {
        let fields = fields(&self.crop);
        CROP_FIELDS.map(|name| number(&fields, name))
    }

    fn show_crop(&self) {
        let outline = geometry(0, self.crop_values());
        self.outline.set("hidden", outline.is_none());
        if let Some(outline) = outline {
            let style = self.outline.get("style");
            for (name, bound) in ["left", "top", "width", "height"].into_iter().zip(outline) {
                style.set(name, format!("{bound}%"));
            }
        }
    }

    fn set_crop(&self, values: [f64; 4]) {
        let fields = fields(&self.crop);
        for (field, value) in CROP_FIELDS.into_iter().zip(values) {
            fields.get(field).set("value", value);
        }
        self.show_crop();
    }

    fn draw_preview(&self, live: Option<J>) -> BResult<()> {
        let draft = self.drag.borrow().as_ref().map(|drag| drag.mark.clone()).filter(J::truthy);
        paint(&self.preview, &self.image, &self.edits.borrow(), &self.view.borrow(), false, live, draft)
    }

    fn schedule_preview(self: &Rc<Self>) -> BResult<()> {
        if self.preview_scheduled.replace(true) {
            return Ok(());
        }
        let generation = self.generation.get();
        let ui = Rc::clone(self);
        let callback = Closure::once_into_js(move || {
            if ui.generation.get() == generation {
                ui.preview_scheduled.set(false);
                if let Err(failure) = ui.draw_preview(None) {
                    ui.report(failure);
                }
            }
        });
        global().call("requestAnimationFrame", &[J(callback)])?;
        Ok(())
    }

    fn appearance(&self) -> J {
        let controls = fields(&self.tone);
        let result = obj(&[]);
        for name in TONE_FIELDS {
            let input = controls.get(name);
            result.set(name, input.get(if name == "filter" { "value" } else { "valueAsNumber" }));
        }
        result
    }

    fn refresh(&self) -> BResult<()> {
        self.prepared.borrow_mut().take();
        let view = self.view.borrow();
        let size = view.get("size");
        let preview = view.get("preview");
        for name in ["width", "height"] {
            let value = preview.get(name);
            if self.preview.get(name).num() != value.num() {
                self.preview.set(name, value);
            }
        }
        if self.preview_scheduled.replace(false) {
            self.generation.set(self.generation.get().wrapping_add(1));
        }
        self.draw_preview(None)?;
        by_id("image-size").set("textContent", translate_bindings("{width} × {height} 像素", &size));
        let at_origin = view.get("active").num() == 0.0;
        action("undo").set("disabled", at_origin);
        action("redo").set("disabled", !view.get("can_redo").truthy());
        action("reset").set("disabled", at_origin);
        let appearance = view.get("appearance");
        let tone = fields(&self.tone);
        for name in TONE_FIELDS {
            tone.get(name).set("value", appearance.get(name));
        }
        let resize = fields(&self.resize);
        for name in ["width", "height"] {
            resize.get(name).set("value", size.get(name));
        }
        self.set_crop([0.0, 0.0, size.get("width").num(), size.get("height").num()]);
        Ok(())
    }

    fn commit(&self, command: &str, fields: J) -> BResult<()> {
        let view = edit_command(command, fields)?;
        let append = view.get("append");
        let active = view.get("active").num() as usize;
        if append.truthy() {
            let mut edits = self.edits.borrow_mut();
            edits.truncate(active - 1);
            edits.push(append);
        } else if active == 0 && !view.get("can_redo").truthy() {
            self.edits.borrow_mut().clear();
        }
        *self.view.borrow_mut() = view;
        self.tell("");
        self.refresh()
    }

    fn point(&self, screen: [f64; 2]) -> [f64; 2] {
        let rect = self.preview.m("getBoundingClientRect", &[]);
        let coordinates = geometry(1, [screen[0] - rect.get("left").num(), screen[1] - rect.get("top").num(),
            rect.get("width").num(), rect.get("height").num()]);
        coordinates.map_or([0.0, 0.0], |[x, y, _, _]| [x, y])
    }

    fn pointer_down(&self, event: J) -> BResult<()> {
        if !event.get("isPrimary").truthy() || event.get("button").num() != 0.0 {
            return Ok(());
        }
        let screen = screen_point(&event);
        let start = self.point(screen);
        let tool = if self.annotation_options.get("open").truthy() { value(&self.annotation, "tool") }
            else { "crop".into() };
        let color = value(&self.annotation, "color");
        let stroke = number(&self.annotation, "stroke");
        let stroke = if stroke == 0.0 || stroke.is_nan() { 4.0 } else { stroke.clamp(1.0, 50.0) };
        let [width, height] = self.view_size();
        let mark = match tool.as_str() {
            "crop" => J::default(),
            "text" => {
                let text = value(&self.annotation, "text");
                let text = text.trim();
                if text.is_empty() {
                    self.tell("请先输入标注文字");
                    return Ok(());
                }
                text_mark(text, start, width, (stroke * 3.0).max(12.0), 1.0, &color, "left", "middle")
            }
            _ => obj(&[("type", tool.into()), ("points", list([make_point(start)])),
                ("stroke", stroke.into()), ("color", color.into())]),
        };
        if mark.truthy() {
            self.set_crop([0.0, 0.0, width, height]);
        }
        let id = event.get("pointerId");
        *self.drag.borrow_mut() = Some(Pointer { id: id.num(), screen, start, moved: false, mark });
        self.preview.call("setPointerCapture", &[id])?;
        Ok(())
    }

    fn pointer_move(self: &Rc<Self>, event: J) -> BResult<()> {
        let screen = screen_point(&event);
        let mut drag = self.drag.borrow_mut();
        let Some(pointer) = drag.as_mut().filter(|pointer| pointer.id == event.get("pointerId").num()) else {
            return Ok(());
        };
        if !pointer.moved && (screen[0] - pointer.screen[0]).hypot(screen[1] - pointer.screen[1]) < 3.0 {
            return Ok(());
        }
        pointer.moved = true;
        let end = self.point(screen);
        if pointer.mark.truthy() {
            let kind = pointer.mark.get("type").string();
            let points = pointer.mark.get("points");
            let length = points.get("length").num() as usize;
            if kind == "pen" && length < 2_048 {
                points.call("push", &[make_point(end)])?;
            } else if kind != "text" {
                points.set(&length.saturating_sub(1).max(1).to_string(), make_point(end));
            }
            drop(drag);
            self.schedule_preview()?;
        } else if let Some(crop) = geometry(2, [pointer.start[0], pointer.start[1], end[0], end[1]]) {
            drop(drag);
            self.set_crop(crop);
        }
        Ok(())
    }

    fn pointer_up(self: &Rc<Self>, event: J) -> BResult<()> {
        if !self.drag.borrow().as_ref().is_some_and(|pointer| pointer.id == event.get("pointerId").num()) {
            return Ok(());
        }
        self.pointer_move(event)?;
        let completed = self.drag.borrow_mut().take();
        if let Some(completed) = completed
            && completed.mark.truthy() && (completed.moved || completed.mark.get("type").string() == "text")
        {
            self.commit("mark", obj(&[("mark", completed.mark)]))?;
        }
        Ok(())
    }

    fn lost_pointer(self: &Rc<Self>) -> BResult<()> {
        let cancelled = self.drag.borrow_mut().take();
        if cancelled.is_some_and(|pointer| pointer.mark.truthy()) {
            self.schedule_preview()?;
        }
        Ok(())
    }

    fn watermark(&self, form: &J) -> BResult<J> {
        let controls = fields(form);
        let text = value(&controls, "text");
        let text = text.trim();
        if text.is_empty() {
            return Err(error("请输入水印文字"));
        }
        let [width, height] = self.view_size();
        let margin = (width.min(height) * 0.04).round().clamp(1.0, 24.0);
        let position = value(&controls, "position");
        let (vertical, horizontal) = position.split_once('-').unwrap_or((&position, "center"));
        let x = match horizontal { "left" => margin, "right" => width - margin, _ => width / 2.0 };
        let y = match vertical { "top" => margin, "bottom" => height - margin, _ => height / 2.0 };
        let baseline = if vertical == "center" { "middle" } else { vertical };
        let mark = text_mark(text, [x, y], (width - 2.0 * margin).max(1.0), number(&controls, "size"),
            number(&controls, "opacity") / 100.0, &value(&controls, "color"), horizontal, baseline);
        Ok(obj(&[("mark", mark)]))
    }

    fn adjust_ratio(&self, event: J) {
        let input = event.get("target");
        let field = input.get("name").string();
        let controls = fields(&self.resize);
        if !controls.get("keepRatio").get("checked").truthy() || !input.get("validity").get("valid").truthy() {
            return;
        }
        let (other, from_height) = match field.as_str() {
            "width" => ("height", 0.0),
            "height" => ("width", 1.0),
            _ => return,
        };
        if let Some([pixels, _, _, _]) = geometry(3, [input.get("valueAsNumber").num(), from_height, 0.0, 0.0]) {
            controls.get(other).set("value", pixels);
        }
    }

    fn refresh_quality(&self) {
        self.prepared.borrow_mut().take();
        let lossless = self.format.get("value").string() == "png";
        self.quality.set("disabled", lossless);
        let label = if lossless { translate("无损") } else { format!("{}%", self.quality.get("value").string()) };
        by_id("quality-value").set("textContent", label);
    }

    fn save(self: &Rc<Self>, save_as: bool) {
        if self.saving.replace(true) {
            return;
        }
        for name in ["save", "save-as"] { action(name).set("disabled", true); }
        self.tell("正在保存图片…");
        let editor = Rc::clone(self);
        spawn_local(async move {
            match editor.export(save_as).await {
                Ok(()) => editor.tell("图片已保存"),
                Err(failure) => editor.report(failure),
            }
            editor.saving.set(false);
            for name in ["save", "save-as"] { action(name).set("disabled", false); }
        });
    }

    fn export_options(&self) -> ExportOptions {
        ExportOptions { format: self.format.get("value").string(), quality: self.quality.get("valueAsNumber").num() / 100.0 }
    }

    fn paint_export(&self, options: &ExportOptions) -> BResult<J> {
        let [width, height] = self.view_size();
        let canvas = construct("OffscreenCanvas", [width.into(), height.into()])?;
        paint(&canvas, &self.image, &self.edits.borrow(), &self.view.borrow(), options.format == "jpeg", None, None)?;
        encode_canvas(&canvas, &format!("image/{}", options.format), options.quality)
    }

    fn prepare_export(&self) {
        let [width, height] = self.view_size();
        if self.saving.get() || self.prepared.borrow().is_some() || width * height > 4_000_000.0 {
            return;
        }
        let options = self.export_options();
        if let Ok(encoding) = self.paint_export(&options)
            && let Ok(pending) = encoding.call("catch", &[js_fn(|_| J::default())])
        {
            self.prepared.replace(Some((options, pending)));
        }
    }

    async fn export(&self, save_as: bool) -> BResult<()> {
        let options = self.export_options();
        let filename = edit_command("export", obj(&[("format", options.format.clone().into())]))?.get("filename").string();
        let mime = format!("image/{}", options.format);
        let prepared = self.prepared.borrow().as_ref().filter(|(key, _)| *key == options).map(|(_, promise)| promise.clone());
        let mut blob = J::default();
        if let Some(promise) = prepared {
            blob = promise.wait().await?;
        }
        if blob.get("type").string() != mime {
            blob = self.paint_export(&options)?.wait().await?;
        }
        if blob.get("type").string() != mime {
            return Err(error("浏览器无法保存为所选格式"));
        }
        save_editor_blob(blob, &filename, save_as).await
    }
}

fn screen_point(event: &J) -> [f64; 2] {
    [event.get("clientX").num(), event.get("clientY").num()]
}

fn make_point([x, y]: [f64; 2]) -> J {
    obj(&[("x", x.into()), ("y", y.into())])
}

fn text_mark(text: &str, [x, y]: [f64; 2], width: f64, size: f64, opacity: f64,
             color: &str, align: &str, baseline: &str) -> J {
    obj(&[("type", "text".into()), ("text", text.into()), ("x", x.into()), ("y", y.into()),
        ("maxWidth", width.into()), ("size", size.into()), ("opacity", opacity.into()),
        ("color", color.into()), ("align", align.into()), ("baseline", baseline.into())])
}

fn listen(ui: &Rc<EditorUi>, target: &J, event: &str, run: impl Fn(&Rc<EditorUi>, J) -> BResult<()> + 'static) {
    let ui = Rc::clone(ui);
    target.on(event, false, move |event| {
        if let Err(failure) = run(&ui, event) {
            ui.report(failure);
        }
    });
}

fn submit(ui: &Rc<EditorUi>, form: &J, command: &'static str, args: impl Fn(&EditorUi, &J) -> BResult<J> + 'static) {
    let controls = form.clone();
    listen(ui, form, "submit", move |ui, event| {
        event.call("preventDefault", &[])?;
        ui.commit(command, args(ui, &controls)?)
    });
}

fn connect(ui: &Rc<EditorUi>) {
    let rotate = by_id("rotate-form");
    let watermark = by_id("watermark-form");
    listen(ui, &ui.preview, "pointerdown", |ui, event| ui.pointer_down(event));
    listen(ui, &ui.preview, "pointermove", EditorUi::pointer_move);
    listen(ui, &ui.preview, "pointerup", EditorUi::pointer_up);
    listen(ui, &ui.preview, "lostpointercapture", |ui, _| ui.lost_pointer());
    listen(ui, &ui.crop, "input", |ui, _| { ui.show_crop(); Ok(()) });
    listen(ui, &ui.annotation.get("tool"), "change", |ui, _| {
        by_id("annotation-text").set("hidden", value(&ui.annotation, "tool") != "text");
        Ok(())
    });
    listen(ui, &ui.tone, "input", |ui, _| ui.draw_preview(Some(ui.appearance())));
    listen(ui, &ui.tone, "change", |ui, _| ui.commit("tone", obj(&[("appearance", ui.appearance())])));
    submit(ui, &ui.crop, "crop", |ui, _| {
        let [x, y, width, height] = ui.crop_values();
        Ok(obj(&[("x", x.into()), ("y", y.into()), ("width", width.into()), ("height", height.into())]))
    });
    submit(ui, &rotate, "rotate", |_, form| Ok(obj(&[("angle", number(&fields(form), "angle").into())])));
    submit(ui, &ui.resize, "resize", |_, form| {
        let inputs = fields(form);
        Ok(obj(&[("size", obj(&[("width", number(&inputs, "width").into()), ("height", number(&inputs, "height").into())]))]))
    });
    submit(ui, &watermark, "mark", EditorUi::watermark);
    listen(ui, &ui.resize, "input", |ui, event| { ui.adjust_ratio(event); Ok(()) });
    for (name, command, key, arg) in [
        ("rotate-left", "rotate", "angle", (-90).into()), ("rotate-right", "rotate", "angle", 90.into()),
        ("flip-horizontal", "flip", "horizontal", true.into()), ("flip-vertical", "flip", "horizontal", false.into()),
        ("undo", "undo", "", J::default()), ("redo", "redo", "", J::default()), ("reset", "reset", "", J::default()),
    ] {
        listen(ui, &action(name), "click", move |ui, _| {
            let args = if key.is_empty() { J::default() } else { obj(&[(key, arg.clone())]) };
            ui.commit(command, args)
        });
    }
    listen(ui, &ui.format, "change", |ui, _| { ui.refresh_quality(); Ok(()) });
    listen(ui, &ui.quality, "input", |ui, _| { ui.refresh_quality(); Ok(()) });
    for (name, save_as) in [("save", false), ("save-as", true)] {
        let button = action(name);
        for event in ["pointerenter", "focus"] {
            listen(ui, &button, event, |ui, _| { ui.prepare_export(); Ok(()) });
        }
        listen(ui, &button, "click", move |ui, _| {
            ui.save(save_as);
            Ok(())
        });
    }
}

async fn consume_job() -> BResult<J> {
    let hash = global().get("location").get("hash").string();
    let id = hash.strip_prefix('#').unwrap_or_default();
    if id.len() != 36 || !id.bytes().enumerate().all(|(i, byte)| {
        if matches!(i, 8 | 13 | 18 | 23) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    }) {
        return Err(error("请从素材预览打开图片编辑器"));
    }
    let key = format!("standalone:editor:{id}");
    let lock = key.clone();
    with_lock(&lock, move || async move {
        let session = chrome().get("storage").get("session");
        let name = J::from(key.clone());
        let result = session.call("get", &[name.clone()])?.wait().await?;
        let job = result.get(&key);
        if job.truthy() {
            session.call("remove", &[name])?.wait().await?;
        }
        if job.get("entry").get("kind").string() != "image" {
            return Err(error("编辑请求已失效，或素材无法作为静态图片编辑"));
        }
        Ok(job)
    }).await
}

async fn open_editor(status: J) -> BResult<()> {
    let settings = chrome().get("storage").get("local").call("get", &[SETTINGS.into()])?;
    let job = consume_job().await?;
    let settings = settings.wait().await?.get(SETTINGS);
    let entry = job.get("entry");
    if settings.get("dark").truthy() {
        document().m("querySelector", &[".editor-app".into()]).get("classList").call("add", &["theme-dark".into()])?;
        by_id("editor-icon").set("src", "icon-night-32.png");
    }
    let filename = entry.get("filename").string();
    let title = job.get("title").string();
    by_id("image-title").set("textContent", if title.is_empty() { filename.rsplit('/').next().unwrap_or_default() } else { &title });
    entry.set("transform", JsValue::NULL);
    let blob = source_blob(entry).await?;
    let kind = blob.get("type").string();
    let mime = kind.split(';').next().unwrap_or_default().to_ascii_lowercase();
    if mime == "image/gif" || mime.starts_with("video/") {
        return Err(error("请选择静态图片进行编辑"));
    }
    let input_format = mime.strip_prefix("image/").unwrap_or(&mime);
    let initial = if matches!(input_format, "jpeg" | "png" | "webp") { input_format } else { "png" };
    let image = global().call("createImageBitmap", &[blob])?.wait().await?;
    let close = image.clone();
    global().call("addEventListener", &["pagehide".into(), J(Closure::once_into_js(move || {
        let _ = close.call("close", &[]);
    })), obj(&[("once", true.into())])])?;
    let size = obj(&[("width", image.get("width")), ("height", image.get("height"))]);
    let view = edit_command("open", obj(&[("size", size), ("filename", filename.into())]))?;
    let annotation = obj(&[]);
    for input in by_id("annotation-tools").m("querySelectorAll", &["[name]".into()]).items() {
        annotation.set(&input.get("name").string(), input);
    }
    let ui = Rc::new(EditorUi {
        image, status, annotation, view: RefCell::new(view),
        preview: by_id("image-preview"), crop: by_id("crop-form"), resize: by_id("resize-form"), tone: by_id("tone-form"),
        annotation_options: by_id("annotation-options"), outline: by_id("crop-outline"), format: by_id("image-format"),
        quality: by_id("image-quality"), edits: RefCell::default(), drag: RefCell::default(),
        generation: Cell::default(), preview_scheduled: Cell::default(), saving: Cell::default(), prepared: RefCell::default(),
    });
    ui.format.set("value", initial);
    connect(&ui);
    ui.refresh_quality();
    ui.refresh()?;
    by_id("editor-workspace").set("hidden", false);
    by_id("history-actions").set("hidden", false);
    ui.tell("");
    Ok(())
}

#[wasm_bindgen]
pub async fn start_editor() {
    let status = by_id("editor-status");
    localize_tree(&document());
    if let Err(failure) = open_editor(status.clone()).await {
        let reason = message(&failure);
        status.set("textContent", translate(if reason.is_empty() { "无法打开原图" } else { &reason }));
    }
}
