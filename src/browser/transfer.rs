use std::collections::HashSet;

use js_sys::{Function, Promise, Reflect};
use url::Url;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::{BResult, J, chrome, core_call, error, global, list, message, obj};
use crate::download::download_source::{can_have_referrer_rule, referrer};

const RULE_LOCK: &str = "picture-downloader:download-rule-ids";
const RULE_START: i32 = 1_500_000_000;
const RULE_END: i32 = RULE_START + 9_999;
const BLOB_CHANNEL: &str = "picture-downloader:blob";

pub(super) fn construct(name: &str, arguments: impl IntoIterator<Item = J>) -> BResult<J> {
    let constructor = global().get(name).0.dyn_into::<Function>()?;
    Reflect::construct(&constructor, &list(arguments).0.unchecked_into()).map(J)
}

pub(super) fn plan_downloads(assets: J, settings: J, mode: &str, title: J) -> BResult<J> {
    core_call(obj(&[
        ("op", "downloads".into()), ("assets", assets), ("settings", settings), ("mode", mode.into()),
        ("now_ms", js_sys::Date::now().into()), ("title", title),
    ]))
}

pub(super) async fn with_lock<F, Fut>(name: &str, work: F) -> BResult<J>
where
    F: FnOnce() -> Fut + 'static,
    Fut: std::future::Future<Output = BResult<J>> + 'static,
{
    let enter = Closure::once(move || future_to_promise(async move { work().await.map(|value| value.0) }));
    global().get("navigator").get("locks")
        .call("request", &[name.into(), J(enter.as_ref().clone())])?.wait().await
}

fn url_without_credentials(address: J) -> Option<Url> {
    let url = Url::parse(&address.string()).ok()?;
    (url.username().is_empty() && url.password().is_none()).then_some(url)
}

struct Request {
    url: Url,
    referer: String,
    same_origin: bool,
}

impl Request {
    fn for_entry(entry: &J) -> BResult<Self> {
        let mut url = url_without_credentials(entry.get("url")).ok_or_else(|| error("素材地址无效"))?;
        if !matches!(url.scheme(), "https" | "http" | "data" | "blob") {
            return Err(error("素材地址无效"));
        }
        let source = url_without_credentials(entry.get("source_url"));
        let policy = entry.get("request");
        let referer = policy.get("referer").string();
        let web = matches!(url.scheme(), "https" | "http");
        let same_origin = web && policy.get("same_origin").0.as_bool() == Some(true)
            && source.as_ref().is_some_and(|source| matches!(source.scheme(), "http" | "https") && source.origin() == url.origin());
        if policy.get("referer").truthy()
            && source.as_ref().and_then(|source| referrer(source, &url)).as_deref() != Some(referer.as_str())
        {
            return Err(error("素材来源无效"));
        }
        if web {
            url.set_fragment(None);
        }
        Ok(Self { url, referer, same_origin })
    }

    async fn fetch(self) -> BResult<J> {
        let has_referer = !self.referer.is_empty();
        let options = obj(&[
            ("method", "GET".into()),
            ("credentials", (if self.same_origin && !has_referer { "include" } else { "omit" }).into()),
            ("redirect", (if has_referer || self.same_origin { "error" } else { "follow" }).into()),
            ("referrerPolicy", "no-referrer".into()),
        ]);
        if has_referer {
            options.set("cache", "no-store");
        }
        let api = chrome().get("declarativeNetRequest");
        let href: J = self.url.as_str().into();
        let can_scope = can_have_referrer_rule(&self.url) && api.get("getSessionRules").0.is_function()
            && api.get("updateSessionRules").0.is_function()
            && global().get("navigator").get("locks").get("request").0.is_function();
        if !can_scope {
            if has_referer {
                return Err(error("浏览器无法为这项素材附带网页来源"));
            }
            return global().call("fetch", &[href, options])?.wait().await;
        }

        // The per-URL lock prevents one extension tab from reusing another tab's source rule.
        let lock_name = format!("picture-downloader:download:{}", self.url.as_str());
        with_lock(&lock_name, move || async move {
            let id = prepare_rule(api.clone(), self.url, self.referer).await?;
            let response = match global().call("fetch", &[href, options]) {
                Ok(promise) => promise.wait().await,
                Err(failure) => Err(failure),
            };
            if let Some(id) = id {
                api.call("updateSessionRules", &[obj(&[("removeRuleIds", list([id.into()]))])])?
                    .wait().await?;
            }
            response
        }).await
    }
}

fn exact_pattern(href: &str) -> String {
    let mut pattern = String::with_capacity(href.len() + 2);
    pattern.push('^');
    for ch in href.chars() {
        if ".*+?^${}()|[]\\".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('$');
    pattern
}

async fn prepare_rule(api: J, url: Url, referer: String) -> BResult<Option<i32>> {
    let regex = exact_pattern(url.as_str());
    let initiator = chrome().get("runtime").get("id").string();
    let tab = if referer.is_empty() { J::default() }
        else { chrome().get("tabs").call("getCurrent", &[])?.wait().await? };
    let chosen = with_lock(RULE_LOCK, move || async move {
        let rules = api.call("getSessionRules", &[])?.wait().await?.items();
        let mut occupied = HashSet::with_capacity(rules.len());
        let mut expired = Vec::new();
        for rule in rules {
            let id = rule.get("id").num() as i32;
            let cond = rule.get("condition");
            if (RULE_START..=RULE_END).contains(&id) && cond.get("regexFilter").string() == regex
                && cond.get("initiatorDomains").at(0).string() == initiator
            {
                expired.push(id.into());
            } else {
                occupied.insert(id);
            }
        }
        if referer.is_empty() {
            if !expired.is_empty() {
                api.call("updateSessionRules", &[obj(&[("removeRuleIds", list(expired))])])?.wait().await?;
            }
            return Ok(J::default());
        }
        let id = (RULE_START..=RULE_END).find(|id| !occupied.contains(id))
            .ok_or_else(|| error("同时准备的素材过多"))?;
        let tab_id = tab.get("id").0.as_f64().filter(|n| n.is_finite() && n.fract() == 0.0)
            .or_else(|| chrome().get("tabs").get("TAB_ID_NONE").0.as_f64()).unwrap_or(-1.0);
        let header = obj(&[("header", "referer".into()), ("operation", "set".into()), ("value", referer.into())]);
        let rule = obj(&[
            ("id", id.into()), ("priority", 1.into()),
            ("action", obj(&[("type", "modifyHeaders".into()), ("requestHeaders", list([header]))])),
            ("condition", obj(&[
                ("regexFilter", regex.into()), ("isUrlFilterCaseSensitive", true.into()),
                ("initiatorDomains", list([initiator.into()])),
                ("requestDomains", list([url.host_str().unwrap_or_default().into()])),
                ("requestMethods", list(["get".into()])),
                ("resourceTypes", list(["xmlhttprequest".into()])),
                ("tabIds", list([tab_id.into()])),
            ])),
        ]);
        api.call("updateSessionRules", &[obj(&[("removeRuleIds", list(expired)), ("addRules", list([rule]))])])?
            .wait().await?;
        Ok(id.into())
    }).await?;
    Ok(chosen.0.as_f64().map(|id| id as i32))
}

pub async fn source_blob(entry: J) -> BResult<J> {
    let request = Request::for_entry(&entry)?;
    let has_referer = !request.referer.is_empty();
    let response = request.fetch().await?;
    if !response.get("ok").truthy() {
        return Err(error(format!("素材请求失败 HTTP {}", response.get("status").num())));
    }
    if has_referer {
        let header = response.get("headers").call("get", &["content-type".into()])?.string();
        let mime = header.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        if matches!(mime.as_str(), "text/html" | "application/xhtml+xml" | "application/json") {
            return Err(error("素材站点返回了网页或接口消息"));
        }
    }
    let original = response.call("blob", &[])?.wait().await?;
    let transform = entry.get("transform");
    if !transform.truthy() {
        return Ok(original);
    }
    let image = global().call("createImageBitmap", &[original])?.wait().await?;
    let outcome = converted_image(&image, transform).await;
    let _ = image.call("close", &[]);
    outcome
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn source_blob_api(entry: JsValue) -> BResult<JsValue> {
    source_blob(J(entry)).await.map(|blob| blob.0)
}

async fn converted_image(image: &J, transform: J) -> BResult<J> {
    let size = core_call(obj(&[("op", "convertedSize".into()), ("source_width", image.get("width")),
        ("source_height", image.get("height")), ("width", transform.get("width")), ("height", transform.get("height"))]))?;
    let width = size.get("width");
    let height = size.get("height");
    let mime = transform.get("mime").string();
    let canvas = construct("OffscreenCanvas", [width.clone(), height.clone()])?;
    let context = canvas.call("getContext", &["2d".into()])?;
    if mime == "image/jpeg" {
        context.set("fillStyle", "#fff");
        context.call("fillRect", &[0.into(), 0.into(), width.clone(), height.clone()])?;
    }
    context.call("drawImage", &[image.clone(), 0.into(), 0.into(), width, height])?;
    let quality = transform.get("quality").0.as_f64().unwrap_or(0.95);
    let blob = encode_canvas(&canvas, &mime, quality)?.wait().await?;
    if blob.get("type").string() != mime {
        return Err(error(format!("此浏览器无法编码 {mime}")));
    }
    Ok(blob)
}

pub(super) fn encode_canvas(canvas: &J, mime: &str, quality: f64) -> BResult<J> {
    canvas.call("convertToBlob", &[obj(&[("type", mime.into()), ("quality", quality.into())])])
}

async fn save(url: J, filename: &str, save_as: bool) -> BResult<J> {
    chrome().get("downloads").call("download", &[obj(&[("url", url), ("filename", filename.into()),
        ("saveAs", save_as.into()), ("conflictAction", "uniquify".into())])])?.wait().await
}

struct BlobUrl(J);

impl Drop for BlobUrl {
    fn drop(&mut self) {
        let _ = global().get("URL").call("revokeObjectURL", &[self.0.clone()]);
    }
}

async fn start_blob(blob: J, filename: &str, save_as: bool) -> BResult<(J, BlobUrl)> {
    let url = BlobUrl(global().get("URL").call("createObjectURL", &[blob])?);
    let id = save(url.0.clone(), filename, save_as).await?;
    Ok((id, url))
}

pub async fn save_blob(blob: J, filename: &str, save_as: bool) -> BResult<J> {
    let (id, url) = start_blob(blob, filename, save_as).await?;
    let pending = id.clone();
    spawn_local(async move {
        let _ = watch_download(pending, 60_000, false).await;
        drop(url);
    });
    Ok(id)
}

fn needs_blob(entry: &J) -> bool {
    entry.get("transform").truthy() || entry.get("request").get("referer").truthy()
}

pub async fn save_entry(entry: J, save_as: bool) -> BResult<J> {
    let name = entry.get("filename").string();
    if needs_blob(&entry) {
        save_blob(source_blob(entry).await?, &name, save_as).await
    } else {
        save(entry.get("url"), &name, save_as).await
    }
}

fn signal() -> (Promise, Function, Function) {
    let (mut ok, mut fail) = (None, None);
    let signal = Promise::new(&mut |resolve, reject| { ok = Some(resolve); fail = Some(reject); });
    (signal, ok.unwrap(), fail.unwrap())
}

async fn watch_download(id: J, timeout: i32, report_search_error: bool) -> BResult<J> {
    let downloads = chrome().get("downloads");
    let events = downloads.get("onChanged");
    let (state, resolve, _) = signal();
    let finish = move |state: J, failure: J| {
        if matches!(state.string().as_str(), "complete" | "interrupted" | "search" | "timeout") {
            let _ = resolve.call1(&JsValue::UNDEFINED, &obj(&[("state", state), ("error", failure)]).0);
        }
    };
    let matches_id = id.clone();
    let on_event = finish.clone();
    let changed = Closure::<dyn FnMut(JsValue)>::new(move |data| {
        let data = J(data);
        if data.get("id").0 == matches_id.0 {
            on_event(data.get("state").get("current"), data.get("error").get("current"));
        }
    });
    let on_timeout = finish.clone();
    let expired = Closure::once(move || on_timeout("timeout".into(), J::default()));
    let handler = J(changed.as_ref().clone());
    events.call("addListener", &[handler.clone()])?;
    let timer = match global().call("setTimeout", &[J(expired.as_ref().clone()), timeout.into()]) {
        Ok(timer) => timer,
        Err(failure) => {
            let _ = events.call("removeListener", &[handler]);
            return Err(failure);
        }
    };
    spawn_local(async move {
        let current = match downloads.call("search", &[obj(&[("id", id)])]) {
            Ok(items) => items.wait().await,
            Err(failure) => Err(failure),
        };
        match current {
            Ok(items) => {
                let item = items.at(0);
                finish(item.get("state"), item.get("error"));
            }
            Err(failure) if report_search_error => finish("search".into(), message(&failure).into()),
            Err(_) => ()
        }
    });
    let outcome = J(state.into()).wait().await;
    let _ = events.call("removeListener", &[handler]);
    let _ = global().call("clearTimeout", &[timer]);
    outcome
}

pub(super) async fn save_editor_blob(blob: J, filename: &str, save_as: bool) -> BResult<()> {
    let (id, _url) = start_blob(blob, filename, save_as).await?;
    let outcome = watch_download(id, 60_000, true).await?;
    match outcome.get("state").string().as_str() {
        "complete" => Ok(()),
        "interrupted" => Err(error("浏览器中断了保存，请重试")),
        "search" => Err(error("无法读取浏览器下载状态")),
        _ => Err(error("请在浏览器的下载记录查看保存状态")),
    }
}

async fn object_url(blob: J) -> BResult<J> {
    let id = global().get("crypto").call("randomUUID", &[])?;
    let channel = construct("BroadcastChannel", [BLOB_CHANNEL.into()])?;
    let root = format!("blob:{}", chrome().get("runtime").call("getURL", &["".into()])?.string());
    let (pending, resolve, reject) = signal();
    let expected = id.clone();
    let handler = Closure::<dyn FnMut(JsValue)>::new(move |event| {
        let data = J(event).get("data");
        let url = data.get("url");
        if data.get("id").0 == expected.0 && url.string().starts_with(&root) {
            let _ = resolve.call1(&JsValue::UNDEFINED, &url.0);
        }
    });
    let expired = Closure::once(move || {
        let _ = reject.call1(&JsValue::UNDEFINED, &error("浏览器未准备好保存素材"));
    });
    channel.set("onmessage", J(handler.as_ref().clone()));
    let timer = global().call("setTimeout", &[J(expired.as_ref().clone()), 4_000.into()])?;
    let result = match channel.call("postMessage", &[obj(&[("id", id), ("blob", blob)])]) {
        Ok(_) => J(pending.into()).wait().await,
        Err(failure) => Err(failure),
    };
    let _ = global().call("clearTimeout", &[timer]);
    let _ = channel.call("close", &[]);
    result
}

pub async fn save_from_worker(entry: J, save_as: bool) -> BResult<J> {
    let name = entry.get("filename").string();
    if !needs_blob(&entry) {
        return save(entry.get("url"), &name, save_as).await;
    }
    let blob = source_blob(entry).await?;
    with_lock("picture-downloader:blob-document", move || async move {
        let page = "blob-download.html";
        let runtime = chrome().get("runtime");
        let offscreen = chrome().get("offscreen");
        let url = runtime.call("getURL", &[page.into()])?;
        let existing = runtime.call("getContexts", &[obj(&[("contextTypes", list(["OFFSCREEN_DOCUMENT".into()])),
            ("documentUrls", list([url]))])])?.wait().await?;
        if existing.get("length").num() == 0.0 {
            offscreen.call("createDocument", &[obj(&[("url", page.into()), ("reasons", list(["BLOBS".into()])),
                ("justification", "保存用户从网页拖拽或选择的素材".into())])])?.wait().await?;
        }
        let result = async {
            let id = save(object_url(blob).await?, &name, save_as).await?;
            let state = watch_download(id.clone(), 45_000, true).await?;
            match state.get("state").string().as_str() {
                "complete" => Ok(id),
                "timeout" => Err(error("等待浏览器保存超时")),
                _ => {
                    let reason = state.get("error").string();
                    Err(error(if reason.is_empty() { "浏览器中止了下载" } else { &reason }))
                }
            }
        }.await;
        if let Ok(closing) = offscreen.call("closeDocument", &[]) {
            let _ = closing.wait().await;
        }
        result
    }).await
}

