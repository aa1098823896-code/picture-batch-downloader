use super::{J, chrome, global};
use regex_lite::Regex;
use std::{cell::RefCell, collections::HashMap, sync::LazyLock};
use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

const ATTRIBUTES: [&str; 5] = ["title", "aria-label", "aria-description", "placeholder", "alt"];
const EXPLICIT: &str = "[data-i18n],[data-i18n-title],[data-i18n-aria-label],[data-i18n-aria-description],[data-i18n-placeholder],[data-i18n-alt]";
const DYNAMIC: [&str; 14] = [
    "版本 v{version}", "已选择 {selected} / 全部 {total}", "已选择 {percent}%",
    "批量下载（{selected}）", "{width} × {height} 像素",
    "有 {invalid} 条未生效。最多使用 20 条有效规则。", "正在准备 {count} 项素材…",
    "已交给浏览器保存 {count} 项。", "素材请求失败 HTTP {status}", "此浏览器无法编码 {mime}",
    "下载参数无效：{error}", "ZIP 中有重名文件：{name}",
    "网站规则 JSON 无效：{error}", "CSS 选择器无效：{error}",
];
static SLOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap());
static PHRASES: LazyLock<Vec<Phrase>> = LazyLock::new(|| DYNAMIC.iter().map(|phrase| Phrase::new(phrase)).collect());
static CATEGORY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(选择|下载|打包)(主图|SKU|详情|视频|其他)$").unwrap());

struct Phrase {
    template: &'static str,
    names: Vec<String>,
    pattern: Regex,
}

impl Phrase {
    fn new(template: &'static str) -> Self {
        let mut pattern = String::from("^");
        let mut names = Vec::new();
        let mut cursor = 0;
        for slot in SLOT.captures_iter(template) {
            let matched = slot.get(0).unwrap();
            pattern.push_str(&regex_lite::escape(&template[cursor..matched.start()]));
            let name = &slot[1];
            pattern.push_str(match name {
                "version" => r"([A-Za-z0-9.\-]+)",
                "error" | "mime" | "name" | "message" => "(.+)",
                _ => r"([0-9]+)",
            });
            names.push(name.to_owned());
            cursor = matched.end();
        }
        pattern.push_str(&regex_lite::escape(&template[cursor..]));
        pattern.push('$');
        Self { template, names, pattern: Regex::new(&pattern).unwrap() }
    }
}

struct Locale {
    language: &'static str,
    keys: J,
    translated: HashMap<String, String>,
}

impl Locale {
    fn new(keys: J) -> Self {
        let tag = chrome().get("i18n").call("getUILanguage", &[]).unwrap_or_default()
            .string().replace('_', "-").to_ascii_lowercase();
        let mut parts = tag.split('-');
        let language = match parts.next().unwrap_or_default() {
            "zh" if parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo")) => "zh-TW",
            "zh" => "zh-CN",
            "ja" => "ja",
            "ko" => "ko",
            "de" => "de",
            "fr" => "fr",
            "es" => "es",
            "pt" => "pt",
            _ => "en",
        };
        Self { language, keys, translated: HashMap::new() }
    }

    fn lookup(&mut self, template: &str) -> String {
        let key = self.keys.get(template).string();
        if self.language == "zh-CN" || key.is_empty() {
            return template.to_owned();
        }
        self.translated.entry(key.clone()).or_insert_with(|| {
            let answer = chrome().get("i18n").call("getMessage", &[key.into()]).unwrap_or_default().string();
            if answer.is_empty() { template.to_owned() } else { answer }
        }).clone()
    }
}

thread_local! {
    static LOCALE: RefCell<Option<Locale>> = const { RefCell::new(None) };
}

#[wasm_bindgen]
pub fn configure_locales(keys: JsValue) {
    LOCALE.with_borrow_mut(|locale| *locale = Some(Locale::new(keys.into())));
}

pub(super) fn ui_language() -> String {
    LOCALE.with_borrow(|locale| locale.as_ref().map_or("en", |locale| locale.language).to_owned())
}

pub(super) fn translate(source: &str) -> String {
    if source.trim().is_empty() || !source.chars().any(|character| ('\u{3400}'..='\u{9fff}').contains(&character)) {
        return source.to_owned();
    }
    LOCALE.with_borrow_mut(|stored| {
        let Some(locale) = stored.as_mut().filter(|locale| locale.language != "zh-CN") else {
            return source.to_owned();
        };
        let text = source.trim();
        if let Some(category) = CATEGORY.captures(text) {
            let label = locale.lookup(&category[2]);
            let template = locale.lookup(&format!("{}{{label}}", &category[1]));
            return preserve_padding(source, &template.replace("{label}", &label));
        }
        if locale.keys.get(text).none() {
            for phrase in PHRASES.iter() {
                if let Some(found) = phrase.pattern.captures(text) {
                    let localized = locale.lookup(phrase.template);
                    let filled = expand(&localized, |key| {
                        phrase.names.iter().position(|name| name == key).and_then(|index| found.get(index + 1))
                            .map(|part| part.as_str().to_owned())
                    });
                    return preserve_padding(source, &filled);
                }
            }
        }
        preserve_padding(source, &locale.lookup(text))
    })
}

pub(super) fn translate_bindings(source: &str, bindings: &J) -> String {
    let template = LOCALE.with_borrow_mut(|state| state.as_mut()
        .map_or_else(|| source.trim().to_owned(), |locale| locale.lookup(source.trim())));
    preserve_padding(source, &expand(&template, |key| {
        let value = bindings.get(key);
        (!value.none()).then(|| global().m("String", &[value]).string())
    }))
}

fn preserve_padding(source: &str, value: &str) -> String {
    let prefix = source.len() - source.trim_start().len();
    let end = prefix + source.trim().len();
    format!("{}{value}{}", &source[..prefix], &source[end..])
}

fn expand(template: &str, mut get: impl FnMut(&str) -> Option<String>) -> String {
    SLOT.replace_all(template, |part: &regex_lite::Captures<'_>| get(&part[1])
        .unwrap_or_else(|| part[0].to_owned())).into_owned()
}

fn with_attributes(element: &J, source: &str) -> String {
    let localized = LOCALE.with_borrow_mut(|state| state.as_mut()
        .map_or_else(|| source.trim().to_owned(), |locale| locale.lookup(source.trim())));
    preserve_padding(source, &expand(&localized, |key| {
        let name = format!("data-i18n-{}", key.replace('_', "-"));
        element.m("getAttribute", &[name.into()]).0.as_string()
    }))
}

fn localize_element(element: &J) {
    if matches!(element.get("localName").string().as_str(), "script" | "style" | "template" | "textarea") {
        return;
    }
    let raw = element.m("hasAttribute", &["data-source-text".into()]).truthy();
    for attr in ATTRIBUTES {
        let explicit = element.m("getAttribute", &[format!("data-i18n-{attr}").into()]);
        if let Some(template) = explicit.0.as_string() {
            element.m("setAttribute", &[attr.into(), with_attributes(element, &template).into()]);
        } else if !raw && let Some(source) = element.m("getAttribute", &[attr.into()]).0.as_string() {
            let localized = translate(&source);
            if localized != source {
                element.m("setAttribute", &[attr.into(), localized.into()]);
            }
        }
    }
    let explicit = element.m("getAttribute", &["data-i18n".into()]);
    if let Some(template) = explicit.0.as_string() {
        let localized = with_attributes(element, &template);
        let nodes = element.get("childNodes").items();
        if let Some(existing) = nodes.iter().find(|node| node.get("nodeType").num() == 3.0
            && !node.get("data").string().trim().is_empty()) {
            existing.set("data", localized);
        } else {
            let node = element.get("ownerDocument").m("createTextNode", &[localized.into()]);
            element.m("append", &[node]);
        }
    } else if !raw {
        for node in element.get("childNodes").items().iter().filter(|node| node.get("nodeType").num() == 3.0) {
            let source = node.get("data").string();
            let localized = translate(&source);
            if localized != source {
                node.set("data", localized);
            }
        }
    }
}

pub(super) fn localize_tree(root: &J) {
    let language = ui_language();
    let owner = root.get("ownerDocument");
    let document = if owner.none() { root } else { &owner };
    if document.get("location").get("protocol").string() == "chrome-extension:" {
        document.get("documentElement").set("lang", &language);
    }
    let selector: J = if language == "zh-CN" { EXPLICIT } else { "*" }.into();
    if root.get("nodeType").num() == 1.0 && root.m("matches", std::slice::from_ref(&selector)).truthy() {
        localize_element(root);
    }
    for element in root.m("querySelectorAll", &[selector]).items() {
        localize_element(&element);
    }
}
