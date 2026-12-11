mod capture;
mod site_rules;

use super::{BResult, J, SETTINGS, chrome, core_call, error, global, js_fn, list, message, obj, transfer::plan_downloads, translate};
use futures_util::{StreamExt, future::join, stream};
use js_sys::Promise;
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

const MENU_ID: &str = "standalone-extract";

thread_local! {
    static HELPERS: RefCell<J> = RefCell::default();
    static INITIALIZING_SETTINGS: RefCell<Option<Promise>> = const { RefCell::new(None) };
}

#[wasm_bindgen]
pub fn install_worker_helpers(helpers: JsValue) {
    HELPERS.with_borrow_mut(|slot| *slot = J(helpers));
}

fn capture_key(id: &str) -> String { format!("standalone:capture:{id}") }
fn result_tab_key(id: f64) -> String { format!("standalone:result-tab:{id}") }
fn is_integer(value: &J) -> bool { value.0.as_f64().is_some_and(|number| number.fract() == 0.0) }
fn web_url(url: &str) -> bool { url.starts_with("http://") || url.starts_with("https://") }
fn is_web_tab(tab: &J) -> bool { is_integer(&tab.get("id")) && web_url(&tab.get("url").string()) }

fn extension_url(file: &str) -> String {
    chrome().get("runtime").m("getURL", &[file.into()]).string()
}

async fn tab_call(action: &str, arguments: &[J]) -> BResult<J> {
    chrome().get("tabs").call(action, arguments)?.wait().await
}

async fn get_storage(area: &str, keys: J) -> BResult<J> {
    chrome().get("storage").get(area).call("get", &[keys])?.wait().await
}

async fn set_storage(area: &str, key: &str, value: J) -> BResult<()> {
    chrome().get("storage").get(area).call("set", &[obj(&[(key, value)])])?.wait().await?;
    Ok(())
}

async fn remove_session(keys: J) -> BResult<J> {
    chrome().get("storage").get("session").call("remove", &[keys])?.wait().await
}

fn value_or(left: J, right: J) -> J { if left.none() { right } else { left } }

async fn targets(window: bool, sender: &J, request: &J) -> BResult<Vec<J>> {
    let requested = request.get("tab_id");
    if !window && is_integer(&requested) {
        let tab = tab_call("get", &[requested]).await?;
        return Ok(Some(tab).filter(is_web_tab).into_iter().collect());
    }
    let sender_tab = sender.get("tab");
    let window_id = value_or(sender_tab.get("windowId"), request.get("window_id"));
    let query = if is_integer(&window_id) {
        obj(&[("windowId", window_id)])
    } else {
        obj(&[("currentWindow", true.into())])
    };
    let tabs = tab_call("query", &[query]).await?.items();
    if window {
        return Ok(tabs.into_iter().filter(is_web_tab).collect());
    }
    let active = if is_web_tab(&sender_tab) {
        Some(sender_tab)
    } else {
        tabs.into_iter().find(|tab| tab.get("active").truthy())
    };
    Ok(active.filter(is_web_tab).into_iter().collect())
}

async fn scan(window: bool, sender: &J, request: &J) -> BResult<J> {
    let (tabs, rules) = join(targets(window, sender, request), site_rules::load()).await;
    let tabs = tabs?;
    let rules = rules?;
    let window_id = tabs.first().ok_or_else(|| error("没有可提取图片的网页"))?.get("windowId");
    let helpers = HELPERS.with_borrow(Clone::clone);
    let mut captures = Vec::new();
    let mut issues = Vec::new();
    let mut pages = std::pin::pin!(stream::iter(tabs.iter().map(|tab| {
        let helpers = &helpers;
        let rule = site_rules::for_tab(&rules, tab);
        async move { (tab, capture::capture_tab(tab, helpers, rule).await) }
    })).buffered(4));
    while let Some((tab, result)) = pages.next().await {
        match result {
            Ok(capture) => captures.push(capture.result),
            Err(failure) => {
                let title = tab.get("title");
                let reason = J(failure).get("message").string();
                issues.push(obj(&[
                    ("title", if title.truthy() { title } else { tab.get("url") }),
                    ("message", if reason.is_empty() { "无法读取网页".into() } else { reason.into() }),
                ]));
            }
        }
    }
    if captures.is_empty() {
        return Err(error(issues.first().map_or_else(|| "无法读取所选网页".into(),
            |issue| issue.get("message").string())));
    }
    let issues = list(issues);
    let stored = obj(&[("captures", list(captures)), ("issues", issues.clone())]);
    if request.get("open").0.as_bool() == Some(false) {
        return Ok(stored);
    }
    let id = open_job(ResultPage::Gallery, stored, obj(&[
        ("windowId", window_id), ("active", (request.get("background").0.as_bool() != Some(true)).into()),
    ])).await?;
    Ok(obj(&[("id", id.into()), ("issues", issues)]))
}

enum ResultPage { Gallery, Editor }

async fn open_job(page: ResultPage, stored: J, options: J) -> BResult<String> {
    let id = global().get("crypto").call("randomUUID", &[])?.string();
    let (file, key) = match page {
        ResultPage::Gallery => ("imagePage.html", capture_key(&id)),
        ResultPage::Editor => ("editor.html", format!("standalone:editor:{id}")),
    };
    set_storage("session", &key, stored).await?;
    options.set("url", extension_url(&format!("{file}#{id}")));
    let launch = async {
        let tab = tab_call("create", &[options]).await?;
        let tab_id = tab.get("id");
        if matches!(page, ResultPage::Gallery) && is_integer(&tab_id) {
            set_storage("session", &result_tab_key(tab_id.num()), id.as_str().into()).await?;
        }
        Ok(id)
    }.await;
    if launch.is_err() {
        remove_session(key.into()).await?;
    }
    launch
}

fn page_is(url: &J, file: &str) -> bool {
    let url = url.string();
    url.split(['?', '#']).next().unwrap_or_default() == extension_url(file)
}

fn settings_tab(tab: &J) -> bool {
    let pending = tab.get("pendingUrl");
    page_is(&tab.get("url"), "settings.html") && (!pending.truthy() || page_is(&pending, "settings.html"))
}

fn gallery_tab(tab: &J) -> bool { page_is(&tab.get("url"), "imagePage.html") }

fn plausible_tab(tab: &J) -> bool {
    let address = tab.get("url").string();
    let extensions = ["edge://extensions", "chrome://extensions"].into_iter().any(|prefix| {
        address.strip_prefix(prefix).is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    });
    gallery_tab(tab) || is_web_tab(tab) || extensions
}

async fn return_from_settings(sender: &J) -> BResult<J> {
    let tab = sender.get("tab");
    let id = tab.get("id");
    let window_id = tab.get("windowId");
    let tabs = tab_call("query", &[obj(&[("windowId", window_id.clone())])]).await?.items();
    let current = tabs.iter().find(|item| item.get("id").0 == id.0)
        .filter(|item| settings_tab(item) && item.get("active").truthy())
        .ok_or_else(|| error("当前标签页已切换"))?;
    let candidates: Vec<&J> = tabs.iter().filter(|tab| {
        let other_id = tab.get("id");
        is_integer(&other_id) && other_id.0 != id.0 && !settings_tab(tab)
    }).collect();
    let opener_id = current.get("openerTabId");
    let recent = candidates.iter().copied().filter(|tab| plausible_tab(tab))
        .fold(None, |best: Option<&J>, tab| {
            let timestamp = best.map_or(0.0, |item| item.get("lastAccessed").num());
            if tab.get("lastAccessed").num() > timestamp { Some(tab) } else { best }
        });
    let target = candidates.iter().copied().find(|tab| tab.get("id").0 == opener_id.0)
        .or(recent).or_else(|| candidates.into_iter().find(|tab| gallery_tab(tab)));
    if let Some(target) = target {
        let (live, current) = join(tab_call("get", &[target.get("id")]), tab_call("get", &[id.clone()])).await;
        let (live, current) = (live.unwrap_or_default(), current.unwrap_or_default());
        if !settings_tab(&current) || !current.get("active").truthy() || current.get("windowId").0 != window_id.0 {
            return Ok(obj(&[]));
        }
        if live.get("windowId").0 == window_id.0 && !settings_tab(&live) {
            let options = obj(&[("active", true.into())]);
            let next = tab_call("update", &[live.get("id"), options]).await.unwrap_or_default();
            if next.get("windowId").0 == window_id.0 && next.get("active").truthy() {
                let settings = tab_call("get", &[id.clone()]).await.unwrap_or_default();
                if settings_tab(&settings) && settings.get("windowId").0 == window_id.0 {
                    tab_call("remove", &[id]).await?;
                }
                return Ok(obj(&[]));
            }
        }
    }
    let settings = tab_call("get", &[id.clone()]).await.unwrap_or_default();
    if settings_tab(&settings) && settings.get("windowId").0 == window_id.0 && settings.get("active").truthy() {
        tab_call("update", &[id, obj(&[("url", extension_url("imagePage.html").into())])]).await?;
    }
    Ok(obj(&[]))
}

fn combine(parts: impl IntoIterator<Item = J>) -> BResult<J> {
    let object = global().get("Object");
    let mut args = vec![object.call("create", &[JsValue::NULL.into()])?];
    args.extend(parts);
    object.call("assign", &args)
}

fn asset_download(asset: J, options: J, mode: &str, title: J) -> BResult<J> {
    Ok(plan_downloads(list([asset]), options, mode, title)?.get("entries").at(0))
}

async fn open_editor(asset: J, options: J, title: J, window_id: J) -> BResult<J> {
    if asset.get("kind").string() != "image" {
        return Err(error("编辑器支持静态图片"));
    }
    let options = combine([options, obj(&[
        ("output", "original".into()), ("target_width", 0.into()), ("target_height", 0.into()),
    ])])?;
    let entry = asset_download(asset.clone(), options, "files", title)?;
    if !entry.truthy() {
        return Err(error("没有可编辑的图片"));
    }
    let title = asset.get("label");
    let title = if title.truthy() { title } else { asset.get("name") };
    open_job(ResultPage::Editor, obj(&[("entry", entry), ("title", title)]),
        obj(&[("windowId", window_id)])).await?;
    Ok(obj(&[]))
}

async fn page_asset(request: &J, sender: &J) -> BResult<J> {
    let settings = ensure_settings().await?;
    let drag = request.get("type").string() == "standalone:drag-download";
    if !settings.get(if drag { "drag_download" } else { "page_hover_tools" }).truthy() {
        return Err(error("此网页操作已关闭"));
    }
    let helpers = HELPERS.with_borrow(Clone::clone);
    if drag && request.get("tag").string() == "a" {
        let url = capture::capture_link(sender, request, &helpers).await?;
        let download = obj(&[("url", url), ("conflictAction", "uniquify".into())]);
        let id = chrome().get("downloads").call("download", &[download])?.wait().await?;
        return Ok(obj(&[("downloadId", id)]));
    }
    let rules = site_rules::load().await?;
    let captured = capture::capture_page_asset(sender, request, &helpers,
        site_rules::for_tab(&rules, &sender.get("tab"))).await?;
    let asset = captured.get("asset");
    let title = captured.get("title");
    let mode = if drag { "files".into() } else { request.get("mode").string() };
    let window_id = sender.get("tab").get("windowId");
    if mode == "edit" {
        return open_editor(asset, settings, title, window_id).await;
    }
    if mode == "search" {
        let address = asset.get("url").string();
        if !web_url(&address.to_ascii_lowercase()) {
            return Err(error("此图片没有公开地址"));
        }
        let mut search = url::Url::parse("https://image.baidu.com/n/pc_search").expect("valid search URL");
        search.query_pairs_mut().append_pair("queryImageUrl", &address);
        tab_call("create", &[obj(&[("url", search.as_str().into()), ("windowId", window_id)])]).await?;
        return Ok(obj(&[]));
    }
    if !matches!(mode.as_str(), "files" | "save_as") {
        return Err(error("不支持的网页素材操作"));
    }
    let entry = asset_download(asset, settings, &mode, title)?;
    if !entry.truthy() {
        return Err(error("没有可下载的素材"));
    }
    let id = super::transfer::save_from_worker(entry, mode == "save_as").await?;
    Ok(obj(&[("downloadId", id)]))
}

async fn answer(request: &J, sender: &J) -> BResult<Option<J>> {
    let tab = sender.get("tab");
    let result = match request.get("type").string().as_str() {
        "openimagePage" => scan(false, sender, request).await?,
        "openAllimagePage" => scan(true, sender, request).await?,
        "standalone:scan" => scan(request.get("scope").string() == "window", sender, request).await?,
        "standalone:settings" => obj(&[("settings", ensure_settings().await?)]),
        "standalone:site-rules" if page_is(&sender.get("url"), "settings.html") => {
            site_rules::answer(request).await?
        }
        "standalone:return-from-settings"
            if sender.get("frameId").num() == 0.0 && is_integer(&tab.get("id")) &&
                page_is(&sender.get("url"), "settings.html") =>
        {
            return_from_settings(sender).await?
        }
        "standalone:editor"
            if sender.get("url").string().starts_with(&extension_url("")) && request.get("asset").truthy() =>
        {
            let window_id = value_or(tab.get("windowId"), request.get("window_id"));
            open_editor(request.get("asset"), ensure_settings().await?, request.get("title"), window_id).await?
        }
        "standalone:drag-download" | "standalone:page-asset"
            if is_web_tab(&tab) && web_url(&sender.get("url").string()) =>
        {
            page_asset(request, sender).await?
        }
        "standalone:page-extract" if is_web_tab(&tab) => {
            if ensure_settings().await?.get("page_extract_button").truthy() {
                scan(false, sender, &obj(&[])).await?
            } else { obj(&[]) }
        }
        "standalone:shortcut" if is_web_tab(&tab) => match request.get("command").string().as_str() {
            "scan-page" => scan(false, sender, &obj(&[])).await?,
            "scan-window" => scan(true, sender, &obj(&[])).await?,
            _ => return Ok(None),
        },
        "standalone:read" => {
            let id = request.get("id").string();
            if id.len() != 36 || !id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-') {
                return Err(error("提取结果地址无效"));
            }
            let key = capture_key(&id);
            let session = get_storage("session", key.clone().into()).await?.get(&key);
            if !session.truthy() {
                return Err(error("提取结果已失效，请重新提取"));
            }
            session
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[wasm_bindgen]
pub async fn worker_message(request: JsValue, sender: JsValue) -> JsValue {
    match answer(&J(request), &J(sender)).await {
        Ok(Some(result)) => combine([obj(&[("ok", true.into())]), result])
            .map(|reply| reply.0).unwrap_or_else(worker_error),
        Ok(None) => JsValue::UNDEFINED,
        Err(failure) => worker_error(failure),
    }
}

#[wasm_bindgen]
pub fn worker_error(failure: JsValue) -> JsValue {
    obj(&[("ok", false.into()), ("error", translate(&message(&failure)).into())]).0
}

async fn initialize_settings() -> BResult<J> {
    let stored = get_storage("local", list([
        SETTINGS.into(), "STORAGE_APP_CONFIG".into(), "lumenActionDark".into(),
        "HotKey".into(), "Dragdownload".into(), "ContentPicEdit".into(),
    ])).await?;
    let current = stored.get(SETTINGS);
    if !current.get("drag_download").0.is_undefined() {
        return Ok(current);
    }
    let old = combine([stored.get("STORAGE_APP_CONFIG")])?;
    for key in ["Dragdownload", "ContentPicEdit"] {
        if old.get(key).0.is_undefined() {
            old.set(key, stored.get(key));
        }
    }
    let migrated = core_call(obj(&[
        ("op", "migrateSettings".into()), ("old", old),
        ("dark", stored.get("lumenActionDark")), ("hotkeys", stored.get("HotKey")),
    ]))?;
    let settings = combine([migrated, current])?;
    set_storage("local", SETTINGS, settings.clone()).await?;
    Ok(settings)
}

async fn ensure_settings() -> BResult<J> {
    let pending = INITIALIZING_SETTINGS.with_borrow_mut(|slot| {
        slot.get_or_insert_with(|| future_to_promise(async {
            let result = initialize_settings().await.map(|settings| settings.0);
            INITIALIZING_SETTINGS.with_borrow_mut(|slot| *slot = None);
            result
        })).clone()
    });
    J(pending.into()).wait().await
}

async fn action_icon(settings: &J) -> BResult<J> {
    let prefix = if settings.get("dark").truthy() { "icon-night-" } else { "icon-" };
    let path = obj(&[
        ("16", format!("{prefix}16.png").into()), ("32", format!("{prefix}32.png").into()),
    ]);
    chrome().get("action").call("setIcon", &[obj(&[("path", path)])])?.wait().await
}

async fn install_webpage_tools() -> BResult<()> {
    let tabs = tab_call("query", &[obj(&[("discarded", false.into())])]).await?.items();
    stream::iter(tabs.into_iter().filter(is_web_tab)).for_each_concurrent(4, |tab| async move {
        let scripts = ["drag-download.js", "page-tools.js"];
        let files = list(scripts.into_iter().map(J::from));
        let scripting = chrome().get("scripting");
        let inject = |all_frames| scripting.call("executeScript", &[obj(&[
            ("target", obj(&[("tabId", tab.get("id")), ("allFrames", J::from(all_frames))])),
            ("files", files.clone()),
        ])]);
        if let Ok(result) = inject(true) && result.wait().await.is_ok() {
            return;
        }
        if let Ok(result) = inject(false) {
            let _ = result.wait().await;
        }
    }).await;
    Ok(())
}

fn log_error(error: J) {
    global().get("console").m("error", &[error]);
}

fn register_extract_menu() -> BResult<()> {
    let title = J::from(translate("提取当前页面的图片"));
    let settings = obj(&[("title", title.clone())]);
    let update = js_fn(move |_| {
        if chrome().get("runtime").get("lastError").truthy() {
            let create = js_fn(|_| {
                let last_error = chrome().get("runtime").get("lastError");
                if last_error.truthy() {
                    log_error(last_error.get("message"));
                }
                J::default()
            });
            let options = obj(&[
                ("id", MENU_ID.into()), ("title", title.clone()), ("contexts", list(["all".into()])),
                ("documentUrlPatterns", list(["http://*/*".into(), "https://*/*".into()])),
            ]);
            if let Err(failure) = chrome().get("contextMenus").call("create", &[options, create]) {
                log_error(J(failure));
            }
        }
        J::default()
    });
    chrome().get("contextMenus").call("update", &[MENU_ID.into(), settings, update])?;
    Ok(())
}

#[wasm_bindgen]
pub async fn worker_event(event: String, payload: JsValue) -> BResult<()> {
    let payload = J(payload);
    match event.as_str() {
        "installed" | "startup" => {
            register_extract_menu()?;
            let (icon, tools) = join(async { action_icon(&ensure_settings().await?).await }, async {
                if event == "installed" { install_webpage_tools().await } else { Ok(()) }
            }).await;
            for failure in [icon.map(|_| ()), tools].into_iter().filter_map(Result::err) {
                log_error(J(failure));
            }
        }
        "menu" => {
            let tab = payload.at(1);
            if payload.at(0).get("menuItemId").string() == MENU_ID && is_web_tab(&tab) {
                scan(false, &obj(&[("tab", tab)]), &obj(&[])).await?;
            }
        }
        "storage" => {
            let settings = payload.at(0).get(SETTINGS).get("newValue");
            if payload.at(1).string() == "local" && settings.truthy() {
                action_icon(&settings).await?;
            }
        }
        "tab-removed" => {
            let key = result_tab_key(payload.num());
            let id = get_storage("session", key.clone().into()).await?.get(&key).string();
            if !id.is_empty() {
                remove_session(list([key.into(), capture_key(&id).into()])).await?;
            }
        }
        _ => {}
    }
    Ok(())
}
