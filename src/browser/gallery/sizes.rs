use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use js_sys::{Promise, Uint8Array};
use wasm_bindgen::{JsValue, closure::Closure};
use wasm_bindgen_futures::spawn_local;

use super::{BResult, J, closest, data, document, global, later, list, matches, obj, query_all};

const MAX_JPEG_HEADER: usize = 16_384;

fn valid_content_range(value: &str) -> bool {
    value.strip_prefix("bytes 0-").and_then(|range| range.split_once('/')).is_some_and(|(end, total)| {
        let number = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
        number(end) && (total == "*" || number(total))
    })
}

async fn jpeg_header(url: &str) -> BResult<Option<[u32; 2]>> {
    let response = global().call("fetch", &[url.into(), obj(&[
        ("credentials", "omit".into()),
        ("headers", obj(&[("Range", format!("bytes=0-{}", MAX_JPEG_HEADER - 1).into())])),
        ("signal", global().get("AbortSignal").call("timeout", &[3000.into()])?),
    ])])?.wait().await?;
    let headers = response.get("headers");
    let range = headers.m("get", &["Content-Range".into()]).string();
    let length = headers.m("get", &["Content-Length".into()]).string().parse::<f64>().unwrap_or(0.0);
    let body = response.get("body");
    if response.get("status").num() != 206.0 || !valid_content_range(&range) || length > MAX_JPEG_HEADER as f64 {
        if !body.none() {
            body.call("cancel", &[])?.wait().await?;
        }
        return Ok(None);
    }
    if body.none() {
        return Ok(None);
    }
    let reader = body.call("getReader", &[])?;
    let read = async {
        let mut bytes = Vec::with_capacity(MAX_JPEG_HEADER);
        while bytes.len() < MAX_JPEG_HEADER {
            let chunk = reader.call("read", &[])?.wait().await?;
            if chunk.get("done").truthy() {
                break;
            }
            let value = Uint8Array::new(&chunk.get("value").0);
            let count = (value.length() as usize).min(MAX_JPEG_HEADER - bytes.len());
            let start = bytes.len();
            bytes.resize(start + count, 0);
            value.subarray(0, count as u32).copy_to(&mut bytes[start..]);
        }
        Ok(crate::image_info::jpeg_size(&bytes))
    }.await;
    if let Ok(cancel) = reader.call("cancel", &[]) {
        let _ = cancel.wait().await;
    }
    read
}

async fn decode_original(url: &str) -> [u32; 2] {
    let image = document().m("createElement", &["img".into()]);
    let promise = Promise::new(&mut |resolve, _| {
        let node = image.clone();
        let deadline = Rc::new(RefCell::new(J::default()));
        let timer = Rc::clone(&deadline);
        let settle = J(Closure::once_into_js(move || {
            global().m("clearTimeout", &[timer.borrow().clone()]);
            node.set("onload", JsValue::NULL);
            node.set("onerror", JsValue::NULL);
            let size = list([node.get("naturalWidth"), node.get("naturalHeight")]);
            let _ = resolve.call1(&JsValue::UNDEFINED, &size.0);
            node.m("removeAttribute", &["src".into()]);
        }));
        *deadline.borrow_mut() = global().m("setTimeout", &[settle.clone(), 8000.into()]);
        image.set("onload", settle.clone());
        image.set("onerror", settle);
        image.set("src", url);
    });
    let reply = J(promise.into()).wait().await.unwrap_or_default();
    [reply.at(0).num() as u32, reply.at(1).num() as u32]
}

struct Asset {
    url: String,
    dimensions: Cell<[u32; 2]>,
    thumbnail: bool,
}

impl Asset {
    fn measured(&self) -> bool {
        let [width, height] = self.dimensions.get();
        width != 0 && height != 0
    }
}

#[derive(Default)]
struct State {
    assets: HashMap<String, Rc<Asset>>,
    labels: HashMap<String, Vec<J>>,
    pending: HashMap<String, [u32; 2]>,
    attempted: HashSet<String>,
    queue: VecDeque<String>,
    dimensions_active: bool,
    waiting_to_render: bool,
    in_flight: usize,
}

pub(super) struct Sizes {
    app: J,
    state: RefCell<State>,
    rerender: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Sizes {
    pub(super) fn new(app: J) -> Self {
        Self { app, state: RefCell::new(State::default()), rerender: RefCell::new(None) }
    }

    pub(super) fn connect(self: &Rc<Self>, rerender: impl Fn() + 'static) {
        self.rerender.replace(Some(Rc::new(rerender)));
        for event_name in ["load", "loadedmetadata"] {
            let sizes = Rc::clone(self);
            self.app.on(event_name, true, move |event| sizes.media_loaded(&event.get("target")));
        }
        self.app.on("error", true, |event| {
            let target = event.get("target");
            let original = data(&target, "thumbnailOriginal");
            if original.truthy() {
                target.m("removeAttribute", &["data-thumbnail-original".into()]);
                target.m("setAttribute", &["data-measure-original".into(), "".into()]);
                target.set("src", original);
            }
        });
    }

    pub(super) fn set_captures(&self, captures: &J) {
        let mut state = self.state.borrow_mut();
        state.assets.clear();
        for capture in captures.items() {
            let tab = capture.get("tab_id").num();
            for asset in capture.get("assets").items() {
                let preview = asset.get("preview").string();
                let url = asset.get("url").string();
                let thumbnail = asset.get("mime").string() == "image/jpeg" &&
                    asset.get("category").string() == "main" && asset.get("product").get("site").string() == "taobao"
                    && !preview.is_empty() && preview != url;
                state.assets.insert(format!("{tab}:{}", asset.get("id").string()), Rc::new(Asset {
                    url, thumbnail,
                    dimensions: Cell::new([asset.get("width").num() as u32, asset.get("height").num() as u32]),
                }));
            }
        }
        state.attempted.clear();
        state.pending.clear();
        state.queue.clear();
    }

    pub(super) fn updates(&self) -> J {
        let state = self.state.borrow();
        if state.pending.is_empty() {
            return J::default();
        }
        list(state.pending.iter().map(|(key, [width, height])| obj(&[
            ("key", key.as_str().into()), ("width", (*width).into()), ("height", (*height).into()),
        ])))
    }

    pub(super) fn acknowledge(&self) {
        self.state.borrow_mut().pending.clear();
    }

    pub(super) fn rendered(self: &Rc<Self>, probes: &J, dimensions_active: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.labels.clear();
            for label in query_all(&self.app, "[data-original-size]") {
                state.labels.entry(data(&label, "originalSize").string()).or_default().push(label);
            }
            state.dimensions_active = dimensions_active;
            state.queue = probes.items().iter().map(J::string).collect();
        }
        for element in query_all(&self.app, "[data-measure-original]") {
            if element.get("complete").truthy() || element.get("readyState").num() >= 1.0 {
                self.media_loaded(&element);
            }
        }
        self.fill();
    }

    fn measure(self: &Rc<Self>, key: &str, url: &str, dimensions: [u32; 2]) {
        let [width, height] = dimensions;
        if width == 0 || height == 0 {
            return;
        }
        let schedule = {
            let mut state = self.state.borrow_mut();
            let Some(asset) = state.assets.get(key) else { return };
            if asset.url != url || asset.dimensions.get() == dimensions {
                return;
            }
            asset.dimensions.set(dimensions);
            state.pending.insert(key.to_owned(), dimensions);
            if let Some(labels) = state.labels.get(key) {
                let text = format!("{width}×{height}");
                for label in labels {
                    label.set("textContent", text.as_str());
                }
            }
            let schedule = state.dimensions_active && !state.waiting_to_render;
            state.waiting_to_render |= schedule;
            schedule
        };
        if schedule {
            let sizes = Rc::clone(self);
            later(60, move || {
                sizes.state.borrow_mut().waiting_to_render = false;
                let update = sizes.rerender.borrow().clone();
                if let Some(update) = update {
                    update();
                }
            });
        }
    }

    fn media_loaded(self: &Rc<Self>, element: &J) {
        if !matches(element, "[data-measure-original]") {
            return;
        }
        let parent = closest(element, "[data-asset-id],[data-preview-asset]");
        let key = data(&parent, "assetId");
        let key = if key.none() { data(&parent, "previewAsset") } else { key };
        let source = element.m("getAttribute", &["src".into()]).string();
        let dimension = |image, video| {
            let size = element.get(image);
            (if size.truthy() { size } else { element.get(video) }).num() as u32
        };
        self.measure(&key.string(), &source, [dimension("naturalWidth", "videoWidth"), dimension("naturalHeight", "videoHeight")]);
    }

    fn has(&self, key: &str, asset: &Rc<Asset>) -> bool {
        self.state.borrow().assets.get(key).is_some_and(|other| Rc::ptr_eq(other, asset))
    }

    fn fill(self: &Rc<Self>) {
        loop {
            let next = {
                let mut state = self.state.borrow_mut();
                if state.in_flight >= 4 {
                    return;
                }
                let Some(key) = state.queue.pop_front() else { return };
                let Some(asset) = state.assets.get(&key).cloned() else { continue };
                if asset.measured() || !state.attempted.insert(key.clone()) {
                    continue;
                }
                state.in_flight += 1;
                (key, asset)
            };
            let sizes = Rc::clone(self);
            spawn_local(async move {
                let (key, asset) = next;
                let header = if asset.thumbnail { jpeg_header(&asset.url).await.ok().flatten() } else { None };
                if sizes.has(&key, &asset) && !asset.measured() {
                    let dimensions = match header {
                        Some(header) => header,
                        None => decode_original(&asset.url).await,
                    };
                    if sizes.has(&key, &asset) {
                        sizes.measure(&key, &asset.url, dimensions);
                    }
                }
                sizes.state.borrow_mut().in_flight -= 1;
                sizes.fill();
            });
        }
    }
}
