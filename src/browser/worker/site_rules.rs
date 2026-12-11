use super::{BResult, HELPERS, J, capture, ensure_settings, error, get_storage, is_web_tab, list, obj,
    plan_downloads, set_storage, tab_call};
use crate::browser::{from_json, to_json, transfer::with_lock};
use crate::site_rules::{MAX_RULES, SiteRule, best_rule};
use serde_json::json;
use url::Url;

const STORAGE: &str = "standaloneSiteRulesV1";
const LOCK: &str = "picture-downloader:site-rules";

pub(super) async fn load() -> BResult<Vec<SiteRule>> {
    let stored = get_storage("local", STORAGE.into()).await?.get(STORAGE);
    if stored.none() { return Ok(Vec::new()); }
    let values = to_json(&stored)?;
    Ok(values.as_array().into_iter().flatten().take(MAX_RULES)
        .filter_map(|value| serde_json::from_value::<SiteRule>(value.clone()).ok()?.validate().ok()).collect())
}

pub(super) fn for_tab<'a>(rules: &'a [SiteRule], tab: &J) -> Option<&'a SiteRule> {
    if rules.is_empty() { return None; }
    best_rule(rules, &Url::parse(&tab.get("url").string()).ok()?)
}

async fn write(rule: SiteRule, enabled: bool) -> BResult<J> {
    with_lock(LOCK, move || async move {
        let mut rules = load().await?;
        rules.retain(|saved| !saved.same_scope(&rule));
        if enabled {
            if rules.len() >= MAX_RULES {
                return Err(error("网站规则已达到数量上限。"));
            }
            rules.push(rule);
        }
        let value = from_json(&json!(rules))?;
        set_storage("local", STORAGE, value.clone()).await?;
        Ok(obj(&[("rules", value)]))
    }).await
}

async fn preview(rule: &SiteRule, tab: &J) -> BResult<J> {
    let address = Url::parse(&tab.get("url").string()).ok().filter(|url| rule.matches(url))
        .ok_or_else(|| error("规则的地址与所选网页不匹配。"))?;
    if best_rule(&load().await?, &address).is_some_and(|saved| saved.path.len() > rule.path.len()) {
        return Err(error("这页已有更具体的规则。请选择其他试跑网页或编辑现有规则。"));
    }
    let helpers = HELPERS.with_borrow(Clone::clone);
    let captured = capture::capture_tab(tab, &helpers, Some(rule)).await?;
    if captured.result.get("page_url").string() != address.as_str() {
        return Err(error("试跑页面已经切换，请重新选择。"));
    }
    if let Some(key) = captured.rule_errors.items().first() {
        let field = key.string();
        return Err(error(format!("CSS 选择器无效：{}", field.trim_start_matches("site_"))));
    }
    if !rule.id.is_empty() && rule.product(&address).is_none() {
        return Err(error("这个页面没有找到规则要求的商品编号。"));
    }
    let settings = ensure_settings().await?;
    let title = captured.result.get("title");
    let assets: Vec<_> = captured.result.get("assets").items().into_iter()
        .filter(|asset| !asset.get("site_filename").none()).collect();
    if assets.is_empty() {
        return Err(error("规则没有匹配到素材。请让 AI 检查选择器。"));
    }
    let counts = ["main", "sku", "detail", "video"].map(|key| {
        assets.iter().filter(|asset| asset.get("category").string() == key).count()
    });
    let sample = ["main", "sku", "detail", "video"].into_iter()
        .filter_map(|key| assets.iter().find(|asset| asset.get("category").string() == key).cloned());
    let output = plan_downloads(list(sample), settings, "files", title)?;
    from_json(&json!({"counts": counts, "filenames": output.get("entries").items().iter()
        .map(|item| item.get("filename").string()).collect::<Vec<_>>() }))
}

pub(super) async fn answer(request: &J) -> BResult<J> {
    let operation = request.get("operation").string();
    if operation == "list" {
        return from_json(&json!({"rules": load().await?}));
    }
    let rule = SiteRule::parse(&request.get("draft").string()).map_err(error)?;
    if operation == "remove" {
        return write(rule, false).await;
    }
    let id = request.get("tab_id");
    if !id.num().is_finite() || id.num().fract() != 0.0 {
        return Err(error("请先选择试跑页面。"));
    }
    let tab = tab_call("get", &[id]).await?;
    if !is_web_tab(&tab) {
        return Err(error("请先选择试跑页面。"));
    }
    match operation.as_str() {
        "preview" => Ok(obj(&[("preview", preview(&rule, &tab).await?)])),
        "enable" => {
            let result = preview(&rule, &tab).await?;
            let written = write(rule, true).await?;
            written.set("preview", result);
            Ok(written)
        }
        _ => Err(error("不支持的网站规则操作")),
    }
}
