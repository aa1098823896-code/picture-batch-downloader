use crate::model::{Category, Product};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

pub const MAX_RULES: usize = 50;
pub const MAX_RULE_BYTES: usize = 8_192;

const CATEGORIES: [(&str, Category); 3] = [
    ("site_sku", Category::Sku), ("site_detail", Category::Detail), ("site_main", Category::Main),
];
const NAME_FIELDS: &[&str] = &["name", "index", "category", "title", "id", "label", "date", "ext"];

fn root_path() -> String { "/".into() }

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SiteRule {
    pub origin: String,
    #[serde(default = "root_path")]
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub main: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sku: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image_attr: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub filename: String,
}

fn http_origin(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none()
}

fn name_fields(pattern: &str) -> Option<Vec<&str>> {
    let mut remaining = pattern;
    let mut fields = Vec::new();
    while let Some((literal, after)) = remaining.split_once('{') {
        let (key, rest) = after.split_once('}')?;
        if literal.contains('}') || !NAME_FIELDS.contains(&key) {
            return None;
        }
        fields.push(key);
        remaining = rest;
    }
    (!remaining.contains('}')).then_some(fields)
}

pub fn valid_product_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

impl SiteRule {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_RULE_BYTES {
            return Err("网站规则太长".into());
        }
        serde_json::from_str::<Self>(text).map_err(|failure| format!("网站规则 JSON 无效：{failure}"))?.validate()
    }

    pub fn validate(mut self) -> Result<Self, String> {
        let origin = Url::parse(self.origin.trim()).ok().filter(|url| {
            http_origin(url) && !url.host_str().unwrap_or_default().contains('*')
                && url.path() == "/" && url.query().is_none() && url.fragment().is_none()
        }).ok_or_else(|| "origin 须为 HTTP 或 HTTPS 网站地址，可带端口。".to_owned())?;
        self.origin = origin.origin().ascii_serialization();
        self.path = self.path.trim().to_owned();
        if self.path.len() > 512 || !self.path.starts_with('/') || self.path.starts_with("//")
            || self.path.chars().any(|ch| ch.is_control() || matches!(ch, '?' | '#' | '\\'))
        {
            return Err("path 须为以 / 开头的网页路径。".into());
        }
        self.path = origin.join(&self.path).map_err(|_| "网站规则的路径无效")?.path().to_owned();

        for selector in [&mut self.main, &mut self.sku, &mut self.detail] {
            *selector = selector.trim().to_owned();
            if selector.len() > 512 {
                return Err("网站规则的选择器太长".into());
            }
        }
        if self.main.is_empty() && self.sku.is_empty() && self.detail.is_empty() {
            return Err("请让 AI 至少填写一种图片分类。".into());
        }
        self.image_attr = self.image_attr.trim().to_ascii_lowercase();
        if !self.image_attr.is_empty() && !self.image_attr.strip_prefix("data-").is_some_and(valid_product_id) {
            return Err("image_attr 须为存放图片地址的 data- 属性名。".into());
        }
        self.id = self.id.trim().to_owned();
        if !matches!(self.id.as_str(), "" | "path")
            && !self.id.strip_prefix("query:").is_some_and(valid_product_id)
        {
            return Err("id 须为 path 或 query:参数名。".into());
        }
        self.filename = self.filename.trim().to_owned();
        let fields = name_fields(&self.filename).ok_or_else(|| "文件名中有未知或不完整的模板字段。".to_owned())?;
        if self.filename.encode_utf16().count() > 160 || self.filename.chars().any(crate::download::is_forbidden) {
            return Err("filename 仅接受简短的文件名模板。".into());
        }
        if fields.contains(&"id") && self.id.is_empty() {
            return Err("文件名使用了 {id}，请先设置商品编号的来源。".into());
        }
        Ok(self)
    }

    pub fn same_scope(&self, other: &Self) -> bool {
        self.origin == other.origin && self.path == other.path
    }

    pub fn matches(&self, page: &Url) -> bool {
        http_origin(page) && self.origin == page.origin().ascii_serialization()
            && page.path().strip_prefix(&self.path).is_some_and(|after|
                after.is_empty() || self.path.ends_with('/') || after.starts_with('/'))
    }

    pub fn product(&self, page: &Url) -> Option<Product> {
        let id = if self.id == "path" {
            page.path_segments()?.rev().find(|segment| !segment.is_empty())?.to_owned()
        } else {
            let key = self.id.strip_prefix("query:")?;
            let mut ids = page.query_pairs().filter(|(parameter, _)| parameter == key);
            let (_, first) = ids.next()?;
            if ids.any(|(_, next)| next != first) { return None; }
            first.into_owned()
        };
        valid_product_id(&id).then(|| Product { site: format!("local:{}", self.origin), id })
    }

    pub fn selector_plan(&self) -> Value {
        let selectors: Vec<_> = CATEGORIES.iter().zip([&self.sku, &self.detail, &self.main])
            .filter(|(_, selector)| !selector.is_empty())
            .map(|((key, _), selector)| json!({"key": key, "selector": selector})).collect();
        json!({"origin": self.origin, "path": self.path, "selectors": selectors, "image_attr": self.image_attr})
    }
}

pub fn category(matches: &[String]) -> Option<Category> {
    CATEGORIES.into_iter().find_map(|(key, category)| matches.iter().any(|item| item == key).then_some(category))
}

pub fn best_rule<'a>(rules: &'a [SiteRule], page: &Url) -> Option<&'a SiteRule> {
    rules.iter().filter(|rule| rule.matches(page)).max_by_key(|rule| rule.path.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_rules_to_the_exact_origin_and_longest_path() {
        let basic = SiteRule::parse(r#"{"origin":"https://samples.example.test/","main":".cover img"}"#).unwrap();
        let narrow = SiteRule::parse(r#"{"origin":"https://samples.example.test","path":"/product","sku":".sku img","id":"query:code","filename":"{id}_{category}.{ext}"}"#).unwrap();
        let choices = [narrow.clone(), basic];
        let page = Url::parse("https://samples.example.test/product/new?code=AB-12").unwrap();
        assert_eq!(best_rule(&choices, &page), Some(&narrow));
        assert_eq!(narrow.product(&page).unwrap().id, "AB-12");
        for wrong in ["http://samples.example.test/product/new", "https://samples.example.test:8443/product/new", "https://samples.example.test/productive", "https://cdn.samples.example.test/product/new"] {
            assert!(!narrow.matches(&Url::parse(wrong).unwrap()), "{wrong}");
        }
        let duplicate = Url::parse("https://samples.example.test/product?code=one&code=two").unwrap();
        assert!(narrow.product(&duplicate).is_none());
    }

    #[test]
    fn rejects_executable_fields_and_invalid_scope_or_names() {
        for text in [
            r#"{"origin":"https://samples.example.test","script":"some code","main":"img"}"#,
            r#"{"origin":"https://samples.example.test?session=token","main":"img"}"#,
            r#"{"origin":"https://samples.example.test","main":"img","filename":"{unknown}"}"#,
            r#"{"origin":"https://samples.example.test","main":"img","filename":"{id}"}"#,
            r#"{"origin":"https://samples.example.test","main":"img","filename":"../file"}"#,
        ] { assert!(SiteRule::parse(text).is_err(), "{text}"); }
    }
}
