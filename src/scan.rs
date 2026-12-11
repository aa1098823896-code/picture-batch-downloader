use crate::model::{Asset, Capture, Category, MediaKind, Product};
use crate::site_rules::{self, SiteRule};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use url::Url;

#[path = "x_media.rs"]
mod x_media;

const MAX_ASSETS_PER_TAB: usize = 3000;
const SEARCH_CARDS: &[&str] = &[
    "a[id^='item_id_']",
    "[data-item-id]",
    "[data-itemid]",
    "a[href*='/item.htm?id=']",
    "a[href*='detail.tmall.com/item.htm']",
    "a[href*='item.taobao.com/item.htm']",
    "a[href*='item.jd.com/']",
    "a[href*='detail.1688.com/offer/']",
];
const DETAIL_SECTIONS: &[(&str, &str)] = &[
    ("sku", "[class*='skuItem'],[data-sku],#J_isku .tb-prop,#choose-attrs,.sku-prop"),
    ("detail", ".desc-root,.descV8-container,.descV6-container,[class*='description-content'],[class*='detailDesc'],#J_DivItemDesc,#J_DivItemDescContainer,#J-detail-content,#description,.detail-content,.detail-desc,.product-detail,.detail-content-wrap"),
    ("main", ".picGallery,[class*='picGallery'],#J_ImgBooth,#J_UlThumb,[class*='mainPic'],[class*='main-image'],.preview-wrap,#spec-list,.offer-gallery,.image-list,[class*='gallerySlider']"),
];

const TAOBAO_MAIN_THUMBNAILS: &str =
    "[class*='picGallery'] [class^='thumbnailItem'] img,[class*='picGallery'] img[class^='thumbnailPic']";

fn allowed_page(input: &str) -> Result<Url, String> {
    Url::parse(input)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https" | "file"))
        .ok_or_else(|| "这个页面无法取图。请在网页标签页上使用。".into())
}

pub(super) fn is_shop_search(page: &Url) -> bool {
    matches!(
        (page.host_str().unwrap_or_default(), page.path()),
        ("s.taobao.com" | "search.jd.com", "/search")
            | ("list.tmall.com", "/search_product.htm")
            | ("s.1688.com", "/selloffer/offer_search.htm")
    )
}

fn is_x(page: &Url) -> bool {
    matches!(page.host_str(), Some("x.com" | "www.x.com" | "twitter.com" | "www.twitter.com" | "mobile.twitter.com"))
}

fn identity(site: &str, id: &str) -> Option<Product> {
    let valid = !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| Product { site: site.into(), id: id.into() })
}

fn query_id(url: &Url, site: &str) -> Option<Product> {
    let mut ids = url.query_pairs().filter(|(key, _)| key == "id");
    let (_, value) = ids.next()?;
    if ids.any(|(_, next)| next != value) {
        return None;
    }
    identity(site, &value)
}

fn product_page(url: &Url) -> Option<Product> {
    if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let path = url.path();
    match (url.host_str()?, path) {
        ("item.taobao.com" | "detail.tmall.com" | "detail.tmall.hk", "/item.htm")
        | ("h5.m.taobao.com" | "m.taobao.com", "/awp/core/detail.htm")
        | ("m.intl.taobao.com", "/detail/detail.html") => query_id(url, "taobao"),
        ("detail.1688.com", _) => identity("1688", path.strip_prefix("/offer/")?.strip_suffix(".html")?),
        ("item.jd.com", _) => identity("jd", path.strip_prefix('/')?.strip_suffix(".html")?),
        (host, "/" | "/index.php") => {
            let id = url.query()?.strip_prefix("product-")?.strip_suffix(".html")?;
            let domain = host.strip_prefix("www.").unwrap_or(host);
            identity(&format!("legacy:{domain}"), id)
        }
        _ => None,
    }
}

pub fn scan_plan(address: &str, rule: Option<&SiteRule>) -> Result<Value, String> {
    let page = allowed_page(address)?;
    let cards = if is_shop_search(&page) { SEARCH_CARDS } else { &[] };
    let product = product_page(&page);
    let mut selectors = if product.is_some() {
        DETAIL_SECTIONS.iter().map(|(key, selector)| json!({ "key": key, "selector": selector })).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let taobao = product.is_some_and(|product| product.site == "taobao");
    if taobao {
        selectors.push(json!({ "key": "main_thumbnail", "selector": TAOBAO_MAIN_THUMBNAILS }));
        selectors.push(json!({ "key": "gallery_control", "selector": "[class^='RightSideNav'],[class*=' RightSideNav']" }));
    }
    let preparation = taobao.then(|| json!({
            "section": "[class*='switchTabsItem'],[role='tab']",
            "section_labels": ["商品详情", "宝贝详情", "详情"],
            "reveal": [
                {"anchor": "[class*='skuWrapper'],#J_isku", "ready": "[class*='skuItem'] img,#J_isku img"},
                {"anchor": ".desc-root,#J_DivItemDesc,#J_DivItemDescContainer", "ready": ".desc-root img,.descV8-container img,.descV6-container img,#J_DivItemDesc img"}
            ],
            "wait_ms": 700
        }));
    let card_title = matches!(page.host_str(), Some("s.taobao.com" | "list.tmall.com"))
        .then_some("[data-product-title],[class^='title--'][title],[class*=' title--'][title]");
    let site_rule = rule.filter(|rule| rule.matches(&page)).map(SiteRule::selector_plan);
    Ok(json!({ "cards": cards, "card_title": card_title, "selectors": selectors, "x_media": is_x(&page), "prepare": preparation, "site_rule": site_rule }))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CollectionInput {
    tab_id: i64,
    window_id: i64,
    page_url: String,
    title: String,
    frames: Vec<Frame>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Frame {
    url: String,
    elements: Vec<Observation>,
    resources: Vec<String>,
    structured: Vec<String>,
    x_post_links: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Observation {
    candidates: Vec<String>,
    tag: String,
    width: u32,
    height: u32,
    measured_url: String,
    matches: Vec<String>,
    card: Option<Card>,
    label: String,
    poster: String,
    x_in_article: bool,
}

#[derive(Deserialize)]
struct Card {
    #[serde(default)]
    key: String,
    #[serde(default)]
    href: String,
    index: usize,
    #[serde(default)]
    title: String,
}

fn card_product(card: &Card, page: &Url) -> Option<Product> {
    let site = match page.host_str()? {
        "s.taobao.com" | "list.tmall.com" => "taobao",
        "s.1688.com" => "1688",
        "search.jd.com" => "jd",
        _ => return None,
    };
    let key = card.key.strip_prefix("item_id_").unwrap_or(&card.key);
    let from_card = identity(site, key);
    let from_link = page.join(&card.href).ok().and_then(|url| product_page(&url));
    match (from_card, from_link) {
        (Some(card), Some(link)) if card != link => None,
        (Some(card), _) => Some(card),
        (None, Some(link)) if link.site == site => Some(link),
        _ => None,
    }
}

fn web_resource(raw: &str, page: &Url) -> Option<Url> {
    if raw.is_empty() || raw.len() > 8192 || raw.starts_with('#') {
        return None;
    }
    let mut url = page.join(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn valid_image_data(address: &str) -> bool {
    address.starts_with("data:image/") && address.len() <= 2 * 1024 * 1024 && !address.contains('\0')
}

fn resource_address(raw: &str, page: &Url) -> Option<String> {
    let raw = raw.trim();
    if valid_image_data(raw) { return Some(raw.to_owned()); }
    web_resource(raw, page).map(String::from)
}

fn normalize(raw: &str, page: &Url) -> Option<String> {
    let raw = raw.trim();
    if valid_image_data(raw) { return Some(raw.to_owned()); }
    let mut url = web_resource(raw, page)?;
    if url.host_str().is_some_and(|host| host == "alicdn.com" || host.ends_with(".alicdn.com")) {
        let path = url.path();
        if let Some(end) = [".jpg_", ".jpeg_", ".png_", ".gif_", ".webp_"].into_iter().filter_map(|marker| {
            let (stem, suffix) = path.split_once(marker)?;
            suffix.starts_with(|ch: char| ch.is_ascii_digit() || matches!(ch, 'q' | '.'))
                .then_some(stem.len() + marker.len() - 1)
        }).min() {
            let original = path[..end].to_owned();
            url.set_path(&original);
        }
    } else if url.host_str() == Some("pbs.twimg.com") && url.path().starts_with("/media/") {
        let pairs: Vec<_> = url.query_pairs().into_owned().filter(|(key, _)| key != "name").collect();
        url.query_pairs_mut().clear().extend_pairs(pairs).append_pair("name", "orig");
    } else if let Some(host) = url.host_str() {
        let pdd_image = host == "img.yangkeduo.com"
            || host.starts_with("img") && host.ends_with(".pddpic.com");
        let pdd_review = host == "review.pddpic.com";
        if (pdd_image || pdd_review) && let Some(query) = url.query() {
            let original = query.split('&').filter(|part|
                !(pdd_image && part.starts_with("imageView2/")
                    || pdd_review && part.contains('/') && part.ends_with("/format/webp"))
            ).collect::<Vec<_>>().join("&");
            url.set_query((!original.is_empty()).then_some(original.as_str()));
        }
    }
    Some(url.into())
}

fn kind_info(url: &str, tag: &str) -> (MediaKind, &'static str, &'static str) {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    let x_gif = path.contains("video.twimg.com/tweet_video/");
    if x_gif {
        return (MediaKind::Gif, "video/mp4", "mp4");
    }
    if tag == "video" || path.ends_with(".mp4") || path.ends_with(".webm") || path.ends_with(".m4v") {
        return if path.ends_with(".webm") { (MediaKind::Video, "video/webm", "webm") } else { (MediaKind::Video, "video/mp4", "mp4") };
    }
    let data_type = path.strip_prefix("data:image/").and_then(|value| value.split([';', ',']).next());
    let extension = data_type.or_else(|| path.rsplit('/').next()?.rsplit_once('.').map(|(_, extension)| extension))
        .or_else(|| url.split_once("format=").map(|(_, query)| query.split('&').next().unwrap_or_default()));
    match extension {
        Some("gif") => (MediaKind::Gif, "image/gif", "gif"),
        Some("png") => (MediaKind::Image, "image/png", "png"),
        Some("webp") => (MediaKind::Image, "image/webp", "webp"),
        Some("avif") => (MediaKind::Image, "image/avif", "avif"),
        Some("bmp") => (MediaKind::Image, "image/bmp", "bmp"),
        Some("svg" | "svg+xml") => (MediaKind::Image, "image/svg+xml", "svg"),
        Some("ico" | "x-icon") => (MediaKind::Image, "image/x-icon", "ico"),
        _ => (MediaKind::Image, "image/jpeg", "jpg"),
    }
}

fn detail_category(matches: &[String]) -> Category {
    for (key, category) in [("sku", Category::Sku), ("detail", Category::Detail), ("main", Category::Main)] {
        if matches.iter().any(|value| value == key) {
            return category;
        }
    }
    Category::Other
}

fn original_name(url: &str, extension: &str) -> String {
    if url.starts_with("data:") {
        return format!("图片.{extension}");
    }
    let leaf = url.split(['?', '#']).next().and_then(|part| part.rsplit('/').next()).unwrap_or_default();
    if leaf.is_empty() {
        format!("图片.{extension}")
    } else if leaf.contains('.') {
        leaf.to_owned()
    } else {
        format!("{leaf}.{extension}")
    }
}

struct Candidate {
    asset: Asset,
    search: Option<SearchCover>,
}

struct SearchCover {
    card_index: usize,
    product: Product,
    score: u64,
    title: String,
    thumbnail: Option<String>,
}

fn taobao_thumbnail(observation: &Observation, page: &Url, original: &str) -> Option<String> {
    if !matches!(page.host_str(), Some("s.taobao.com" | "list.tmall.com")) {
        return None;
    }
    observation.candidates.iter().find_map(|raw| {
        let address = web_resource(raw.trim(), page)?;
        let host = address.host_str()?;
        let path = address.path();
        if !host.ends_with(".alicdn.com") ||
            !(path.ends_with("_580x580q90.jpg") || path.ends_with("_580x580q90.jpg_.webp")) ||
            normalize(address.as_str(), page)?.as_str() != original
        {
            return None;
        }
        Some(address.into())
    })
}

fn cover_score(asset: &Asset, width: u32, height: u32) -> Option<u64> {
    if asset.kind != MediaKind::Image || asset.url.starts_with("data:") {
        return None;
    }
    let name_hint = asset.name.contains("-item_pic");
    let has_dimensions = width > 1 && height > 1;
    if has_dimensions && (width.min(height) < 100 || width.max(height) > width.min(height).saturating_mul(4))
        && !name_hint
    {
        return None;
    }
    let area = u64::from(width.min(2000)) * u64::from(height.min(2000));
    Some(if name_hint { 5_000_000 + area } else { area })
}

fn make_candidate(
    observation: Observation, page: &Url, product: Option<&Product>, search: bool,
    local: Option<(&SiteRule, Option<&Product>)>,
) -> Option<Candidate> {
    let mut addresses = observation.candidates.iter().filter_map(|raw| normalize(raw, page))
        .filter(|url| {
            let path = url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
            !path.ends_with(".m3u8") && !path.ends_with(".mpd")
        });
    let first = addresses.next()?;
    let url = if first.starts_with("data:") {
        addresses.find(|address| !address.starts_with("data:")).unwrap_or(first)
    } else {
        first
    };
    let (kind, mime, extension) = kind_info(&url, &observation.tag);
    let selected = local.and_then(|(rule, site_product)| site_rules::category(&observation.matches)
        .map(|category| (rule, site_product, category)));
    let category = match (selected, product, kind) {
        (Some(_), _, MediaKind::Video) | (None, Some(_), MediaKind::Video) => Category::Video,
        (Some((_, _, category)), _, _) => category,
        (None, Some(_), _) => detail_category(&observation.matches),
        (None, None, _) => Category::Other,
    };
    let (width, height) = if resource_address(&observation.measured_url, page).as_deref() == Some(url.as_str()) {
        (observation.width, observation.height)
    } else {
        (0, 0)
    };
    let mut asset = Asset {
        url: url.clone(),
        source_url: page.as_str().into(),
        category,
        kind,
        product: selected.and_then(|(_, site_product, _)| site_product).or(product)
            .filter(|_| category != Category::Other).cloned(),
        name: original_name(&url, extension),
        label: observation.label.trim().chars().take(120).collect(),
        width,
        height,
        preview: normalize(&observation.poster, page),
        mime: mime.into(),
        site_filename: selected.map(|(rule, _, _)| rule.filename.clone()),
        ..Asset::default()
    };
    let owner = if search && selected.is_none() {
        let thumbnail = (mime == "image/jpeg")
            .then(|| taobao_thumbnail(&observation, page, &url)).flatten();
        observation.card.and_then(|card| {
            let product = card_product(&card, page)?;
            let score = cover_score(&asset, observation.width, observation.height)?;
            Some(SearchCover { card_index: card.index, product, score, title: card.title, thumbnail })
        })
    } else {
        None
    };
    if category != Category::Other {
        asset.name.clear();
    }
    Some(Candidate { asset, search: owner })
}

fn promote_covers(candidates: &mut [Candidate]) {
    let mut covers = HashMap::<usize, (usize, u64)>::new();
    for (position, candidate) in candidates.iter().enumerate() {
        if let Some(cover) = &candidate.search {
            let best = covers.entry(cover.card_index).or_insert((position, cover.score));
            if cover.score > best.1 {
                *best = (position, cover.score);
            }
        }
    }
    for (position, _) in covers.into_values() {
        let candidate = &mut candidates[position];
        if let Some(cover) = candidate.search.take() {
            candidate.asset.category = Category::Main;
            candidate.asset.product = Some(cover.product);
            candidate.asset.preview = cover.thumbnail.or(candidate.asset.preview.take());
            candidate.asset.label = cover.title.split_whitespace().collect::<Vec<_>>()
                .join(" ").chars().take(120).collect();
        }
    }
}

fn collect_frame(frame: Frame, page: &Url, page_product: Option<&Product>, search: bool, rule: Option<&SiteRule>) -> Vec<Asset> {
    if is_x(page) {
        return x_media::collect(frame, page, rule);
    }
    let site_product = rule.and_then(|rule| rule.product(page));
    let local = rule.map(|rule| (rule, site_product.as_ref()));
    let has_thumbnails = page_product.is_some_and(|product| product.site == "taobao")
        && frame.elements.iter().any(|item| item.matches.iter().any(|key| key == "main_thumbnail"));
    let mut items = frame.elements.into_iter().take(MAX_ASSETS_PER_TAB)
        .filter_map(|observation| {
            let thumbnail = observation.matches.iter().any(|key| key == "main_thumbnail");
            if observation.matches.iter().any(|key| key == "gallery_control") {
                return None;
            }
            let candidate = make_candidate(observation, page, page_product, search, local)?;
            (!has_thumbnails || thumbnail || candidate.asset.site_filename.is_some()
                || candidate.asset.category != Category::Main).then_some(candidate)
        })
        .collect::<Vec<_>>();
    if search {
        promote_covers(&mut items);
    }
    items.into_iter().map(|candidate| candidate.asset).collect()
}

pub fn collect(input: Value, rule: Option<&SiteRule>) -> Result<Value, String> {
    let input: CollectionInput = serde_json::from_value(input).map_err(|_| "取图结果格式有误".to_owned())?;
    let page = allowed_page(&input.page_url)?;
    let page_product = product_page(&page);
    let rule = rule.filter(|rule| rule.matches(&page));
    let site_title = rule.filter(|rule| rule.filename.contains("{title}"))
        .map(|_| input.title.chars().take(255).collect::<String>());
    let mut candidates = Vec::new();
    for frame in input.frames.into_iter().take(48) {
        let actual = allowed_page(&frame.url).unwrap_or_else(|_| page.clone());
        let same_site = actual.host_str() == page.host_str()
            || actual.host_str().is_some_and(|host| host.ends_with(".taobao.com") || host.ends_with(".tmall.com"))
                && page_product.as_ref().is_some_and(|p| p.site == "taobao");
        let same_product = product_page(&actual).as_ref().is_none_or(|candidate| Some(candidate) == page_product.as_ref());
        let product = if same_site && same_product { page_product.as_ref() } else { None };
        let local = rule.filter(|rule| rule.matches(&actual));
        candidates.extend(collect_frame(frame, &actual, product, is_shop_search(&page) && is_shop_search(&actual), local));
    }
    let assigned = candidates.iter().filter(|asset| asset.category != Category::Other)
        .map(|asset| asset.url.clone()).collect::<HashSet<_>>();
    let recognized_detail = page_product.is_some() && !assigned.is_empty();
    let mut keys = HashMap::<_, usize>::new();
    let mut category_index = HashMap::new();
    let mut assets = Vec::<Asset>::new();
    for mut asset in candidates {
        if asset.site_filename.is_some() {
            asset.site_title = site_title.clone();
        }
        if asset.category == Category::Other && (assigned.contains(&asset.url) || recognized_detail) {
            continue;
        }
        let key = (asset.category, asset.product.clone(), asset.url.clone());
        if let Some(index) = keys.get(&key) {
            let known = &mut assets[*index];
            if known.site_filename.is_none() {
                known.site_filename = asset.site_filename.take();
                known.site_title = asset.site_title.take();
            }
            if known.width == 0 && asset.width > 0 && asset.height > 0 {
                known.width = asset.width;
                known.height = asset.height;
            }
            continue;
        }
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        asset.id = format!("{}-{:016x}", input.tab_id, hasher.finish());
        if asset.name.is_empty() {
            let index = category_index.entry(asset.category).or_insert(0);
            *index += 1;
            let (_, _, extension) = kind_info(&asset.url, if asset.kind == MediaKind::Video { "video" } else { "" });
            let label = if asset.category == Category::Sku && !asset.label.is_empty() { format!("_{}", asset.label) } else { String::new() };
            asset.name = format!("{}_{index:02}{label}.{extension}", asset.category.label());
        }
        keys.insert(key, assets.len());
        assets.push(asset);
        if assets.len() >= MAX_ASSETS_PER_TAB {
            break;
        }
    }
    serde_json::to_value(Capture {
        tab_id: input.tab_id, window_id: input.window_id, page_url: input.page_url, title: input.title, assets,
    }).map_err(|_| "无法显示取图结果".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_legacy_product_pages_by_url_shape() {
        let plan = |page: &str| scan_plan(page, None).unwrap();
        let product = |page: &str| product_page(&Url::parse(page).unwrap());
        let first = "https://shop.example.test/?product-12345.html";
        let alias = "https://www.shop.example.test/index.php?product-12345.html";
        let second = "https://catalog.example.test/index.php?product-12345.html";
        let first_product = product(first).unwrap();
        assert_eq!(first_product.id, "12345");
        assert_eq!(first_product.site, product(alias).unwrap().site);
        assert_ne!(first_product.site, product(second).unwrap().site);
        assert_eq!(plan(first)["selectors"], plan(alias)["selectors"]);
        assert_eq!(plan(first)["selectors"].as_array().unwrap().len(), 3);
        assert!(plan(first)["prepare"].is_null());

        for ordinary_page in [
            "https://shop.example.test/other.php?product-12345.html",
            "https://shop.example.test/?product-a12345.html",
            "https://shop.example.test/?x=product-12345.html",
            "https://shop.example.test/?product-12345.html&x=1",
            "https://user@shop.example.test/index.php?product-12345.html",
        ] {
            assert!(product(ordinary_page).is_none(), "{ordinary_page}");
        }
    }

    #[test]
    fn keeps_two_owners_for_the_same_cover_and_ignores_decorations() {
        let image = "https://example.test/cover.jpg";
        let page = "https://s.taobao.com/search?id=500";
        let data = collect(json!({"page_url":page,"tab_id":12,"frames":[{"url":page,"elements":[
            {"tag":"img","width":800,"height":800,"candidates":[image],"card":{"key":"item_id_101","href":"https://click.simba.taobao.com/cc_im?id=101","index":1}},
            {"tag":"img","width":800,"height":800,"candidates":[image],"card":{"key":"item_id_202","href":"https://detail.tmall.com/item.htm?id=202","index":2}},
            {"tag":"img","width":42,"height":27,"candidates":["https://example.test/ad.png"],"card":{"key":"item_id_101","index":1}},
            {"tag":"img","width":800,"height":800,"candidates":["https://example.test/wrong.jpg"],"card":{"key":"item_id_303","href":"https://detail.tmall.com/item.htm?id=404","index":3}}
        ]}]}), None).unwrap();
        let assets = data["assets"].as_array().unwrap();
        assert_eq!(assets.len(), 4);
        assert_eq!(assets[0]["category"], "main");
        assert_eq!(assets[0]["product"]["id"], "101");
        assert_eq!(assets[1]["product"]["id"], "202");
        assert_ne!(assets[0]["id"], assets[1]["id"]);
        assert_eq!(assets[2]["category"], "other");
        assert!(assets[3]["product"].is_null());
    }

    #[test]
    fn normalizes_product_thumbnails_and_keeps_stable_detail_names() {
        let page = "https://detail.tmall.com/item.htm?id=105";
        let data = collect(json!({"page_url":page,"frames":[{"url":page,"elements":[
            {"tag":"img","matches":["main"],"candidates":["https://img.alicdn.com/cover.jpg_400x400.jpg_.webp"]},
            {"tag":"img","matches":["main"],"candidates":["https://img.alicdn.com/cover.jpg"]},
            {"tag":"img","matches":["sku"],"label":"琉璃蓝","candidates":["https://img.alicdn.com/sku.jpg"]},
            {"tag":"img","matches":["detail"],"candidates":["https://img.alicdn.com/desc.png"]},
            {"tag":"img","candidates":["https://img.alicdn.com/decoration.png"]}
        ]}]}), None).unwrap();
        let assets = data["assets"].as_array().unwrap();
        assert_eq!(assets.len(), 3);
        assert_eq!(assets[0]["name"], "主图_01.jpg");
        assert_eq!(assets[1]["name"], "SKU_01_琉璃蓝.jpg");
        assert_eq!(assets[2]["category"], "detail");
    }

    #[test]
    fn only_dimensions_of_the_download_address_are_used() {
        let page = "https://s.taobao.com/search";
        let original = "https://img.alicdn.com/widget-item_pic.jpg";
        let thumbnail = "https://img.alicdn.com/widget-item_pic.jpg_580x580q90.jpg_.webp";
        let assets = collect(json!({"page_url":page,"frames":[{"url":page,"elements":[
            {"tag":"img","width":580,"height":580,"candidates":[thumbnail],"measured_url":thumbnail,
                "card":{"key":"item_id_101","href":"https://detail.tmall.com/item.htm?id=101","index":1}},
            {"tag":"img","width":1440,"height":1200,"candidates":["https://example.test/larger.png"],
                "measured_url":"https://example.test/larger.png"}
        ]}]}), None).unwrap();
        assert_eq!(assets["assets"][0]["url"], original);
        assert_eq!(assets["assets"][0]["width"], 0);
        assert_eq!(assets["assets"][0]["height"], 0);
        assert_eq!(assets["assets"][1]["width"], 1440);
        assert_eq!(assets["assets"][1]["height"], 1200);
    }

    #[test]
    fn dimensions_belong_to_the_download_address_without_changing_cover_identity() {
        let page = "https://s.taobao.com/search";
        for id in 100..120 {
            for extension in ["jpg", "jpeg", "png", "gif", "webp"] {
                let path = format!("img.alicdn.com/item_{id}-item_pic.{extension}");
                let original = format!("https://{path}");
                let thumbnail = format!("{original}_580x580q90.jpg_.webp");
                let alias = format!("//{path}#visible");
                let other = format!("{original}?rendition=small");
                let mut identity = None;
                for (measured, exact) in [
                    (original.as_str(), true), (&alias, true), (&thumbnail, false), (&other, false), ("", false),
                ] {
                    let result = collect(json!({"page_url":page,"tab_id":5,"frames":[{"url":page,"elements":[
                        {"tag":"img","width":580,"height":420,"candidates":[thumbnail,original],"measured_url":measured,
                            "card":{"key":format!("item_id_{id}"),"index":1,"title":"同张商品图"}}
                    ]}]}), None).unwrap();
                    let asset = &result["assets"][0];
                    assert_eq!(asset["url"], original);
                    assert_eq!((asset["width"].as_u64(), asset["height"].as_u64()),
                        if exact { (Some(580), Some(420)) } else { (Some(0), Some(0)) });
                    let same_fields = (&asset["id"], &asset["category"], &asset["product"], &asset["preview"]);
                    assert_eq!(*identity.get_or_insert_with(|| json!(same_fields)), json!(same_fields));
                    if matches!(extension, "jpg" | "jpeg") {
                        assert_eq!(asset["category"], "main");
                        assert_eq!(asset["product"]["id"], id.to_string());
                        assert_eq!(asset["preview"], thumbnail);
                    }
                }
            }
        }
    }

    #[test]
    fn removes_only_pinduoduo_image_processing_from_cdn_urls() {
        let page = Url::parse("https://mobile.yangkeduo.com/goods.html?goods_id=129").unwrap();
        for (thumbnail, original) in [
            ("https://img.pddpic.com/a.jpg?imageView2/2/w/580&key=keep", "https://img.pddpic.com/a.jpg?key=keep"),
            ("https://review.pddpic.com/a.jpg?imageMogr2/format/webp", "https://review.pddpic.com/a.jpg"),
            ("https://example.test/a.jpg?imageView2/2/w/580", "https://example.test/a.jpg?imageView2/2/w/580"),
        ] {
            assert_eq!(normalize(thumbnail, &page).as_deref(), Some(original));
        }
    }

    #[test]
    fn taobao_thumbnails_keep_toolbar_and_sku_out_of_main_and_name_product_video() {
        let page = "https://detail.tmall.com/item.htm?id=105";
        let data = collect(json!({"page_url":page,"frames":[{"url":page,"elements":[
            {"tag":"img","matches":["main","main_thumbnail"],"candidates":["https://img.alicdn.com/cover.jpg"]},
            {"tag":"img","matches":["main","gallery_control"],"candidates":["https://img.alicdn.com/action.gif"]},
            {"tag":"img","matches":["main"],"candidates":["https://img.alicdn.com/sku.jpg"]},
            {"tag":"img","matches":["sku"],"label":"蓝色","candidates":["https://img.alicdn.com/sku.jpg"]},
            {"tag":"video","matches":["main"],"candidates":["https://video-sh.cloudvideocdn.taobao.com/product.mp4"]},
            {"tag":"video","matches":["main"],"candidates":["https://video-sh.cloudvideocdn.taobao.com/product.m3u8"]}
        ]}]}), None).unwrap();
        let assets = data["assets"].as_array().unwrap();
        assert_eq!(assets.len(), 3);
        assert_eq!(assets[0]["name"], "主图_01.jpg");
        assert_eq!(assets[1]["name"], "SKU_01_蓝色.jpg");
        assert_eq!(assets[2]["name"], "视频_01.mp4");
        assert_eq!(assets[2]["product"]["id"], "105");
    }
}
