use super::super::{BResult, J, chrome, core_call, error, list, obj};
use super::web_url;

async fn execute(target: J, function: J, arguments: J, world: Option<&str>) -> BResult<J> {
    let options = obj(&[("target", target), ("func", function), ("args", arguments)]);
    if let Some(world) = world {
        options.set("world", world);
    }
    chrome().get("scripting").call("executeScript", &[options])?.wait().await
}

fn collect(tab: &J, page_url: J, title: J, frames: J) -> BResult<J> {
    core_call(obj(&[
        ("op", "collect".into()), ("tab_id", tab.get("id")), ("window_id", tab.get("windowId")),
        ("title", title), ("page_url", page_url), ("frames", frames),
    ]))
}

fn plan(tab: &J) -> BResult<J> {
    core_call(obj(&[("op", "scanPlan".into()), ("page_url", tab.get("url"))]))
}

fn document_target(sender: &J) -> J {
    let target = obj(&[("tabId", sender.get("tab").get("id"))]);
    let document_id = sender.get("documentId");
    if document_id.truthy() {
        target.set("documentIds", list([document_id]));
    } else {
        let frame = sender.get("frameId");
        target.set("frameIds", list([if frame.none() { 0.into() } else { frame }]));
    }
    target
}

pub(super) async fn capture_tab(tab: &J, helpers: &J) -> BResult<J> {
    let plan = plan(tab)?;
    let target = obj(&[("tabId", tab.get("id"))]);
    let prepare = plan.get("prepare");
    if prepare.truthy() {
        execute(target.clone(), helpers.get("prepareDocument"), list([prepare]), None).await?;
    }
    let observe = helpers.get("observeDocument");
    let all = obj(&[("tabId", tab.get("id")), ("allFrames", true.into())]);
    let arguments = list([plan.clone()]);
    let captured = match execute(all, observe.clone(), arguments.clone(), None).await {
        Ok(result) => result,
        Err(_) => execute(target.clone(), observe, arguments, None).await?,
    };
    let results = captured.items();
    let root = results.iter().find(|frame| frame.get("frameId").num() == 0.0)
        .map(|frame| frame.get("result")).filter(J::truthy)
        .ok_or_else(|| error("无法读取当前网页"))?;
    if plan.get("x_media").truthy() {
        let evidence = execute(target, helpers.get("readXEvidence"), list([]), Some("MAIN")).await?
            .at(0).get("result");
        if js_sys::Array::is_array(&evidence.0) {
            let entries = evidence.items();
            root.get("structured").call("push", &entries[entries.len().saturating_sub(6)..])?;
        }
    }
    let title = root.get("title");
    let title = if title.truthy() { title } else { tab.get("title") };
    collect(tab, root.get("url"), title.string().into(),
        list(results.iter().map(|frame| frame.get("result")).filter(J::truthy)))
}

pub(super) async fn capture_page_asset(sender: &J, selection: &J, helpers: &J) -> BResult<J> {
    let tab = sender.get("tab");
    let url = selection.get("url").string();
    let tag = selection.get("tag").string();
    let lower = url.to_ascii_lowercase();
    if url.encode_utf16().count() > 128_000
        || !(web_url(&lower) || lower.starts_with("data:image/"))
        || !matches!(tag.as_str(), "img" | "video")
    {
        return Err(error("找不到网页上的素材"));
    }
    let card = selection.get("card_key").string();
    let card = if card.strip_prefix("item_id_")
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit()))
    { card } else { String::new() };
    let observed = execute(document_target(sender), helpers.get("observeDocument"), list([
        plan(&tab)?, obj(&[("url", url.into()), ("tag", tag.into()), ("card_key", card.into())]),
    ]), None).await?;
    let frame = observed.at(0).get("result");
    if !frame.get("elements").get("length").truthy() {
        return Err(error("网页素材已经变化，请再试一次"));
    }
    let title = tab.get("title");
    let title = if title.truthy() { title } else { frame.get("title") };
    let result = collect(&tab, tab.get("url"), title, list([frame]))?;
    let asset = result.get("assets").at(0);
    if !asset.truthy() {
        return Err(error("没有找到可保存的素材地址"));
    }
    Ok(obj(&[("asset", asset), ("title", result.get("title"))]))
}

pub(super) async fn capture_link(sender: &J, selection: &J, helpers: &J) -> BResult<J> {
    let url = selection.get("url");
    let address = url.string();
    if address.encode_utf16().count() > 128_000 {
        return Err(error("找不到网页上的素材"));
    }
    let valid = url::Url::parse(&address).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none()
    });
    if !valid {
        return Err(error("找不到网页上的素材"));
    }
    let result = execute(document_target(sender), helpers.get("matchDraggedLink"), list([url]), None).await?;
    let observed = result.at(0).get("result");
    if !observed.truthy() {
        return Err(error("网页素材已经变化，请再试一次"));
    }
    Ok(observed)
}
