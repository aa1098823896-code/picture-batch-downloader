use std::{collections::{BTreeSet, HashMap}, fmt::Write};

use serde::Deserialize;
use serde_json::{Value, json};
use regex_lite::Regex;

use crate::model::{Asset, Capture, Category, MediaKind, Settings, ShortcutCommand};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    surface: String,
    settings: Settings,
    action: Option<Action>,
    version: String,
    dialog_only: bool,
    embedded_settings: bool,
    cached_cards: BTreeSet<String>,
    inspector_open: Option<bool>,
    force_render: bool,
    allow_same_results: bool,
    size_updates: Vec<SizeUpdate>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Captures {
    captures: Vec<Capture>,
}

#[derive(Deserialize)]
struct SizeUpdate {
    key: String,
    width: u32,
    height: u32,
}

#[derive(Clone, Default, PartialEq)]
struct State {
    known: BTreeSet<String>,
    selected: BTreeSet<String>,
    tab: Option<i64>,
    closed: BTreeSet<i64>,
    categories: BTreeSet<String>,
    kind: String,
    format: String,
    query: String,
    source_query: String,
    sort: String,
    preview: Option<String>,
    resize_open: bool,
    inspector_open: Option<bool>,
    shortcut_error: String,
    restore_settings: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Action {
    name: String,
    value: String,
    checked: Option<bool>,
}

struct Row<'a> {
    key: &'a str,
    asset: &'a Asset,
    source: &'a Capture,
}

const CATEGORIES: [Category; 5] = [Category::Main, Category::Sku, Category::Detail, Category::Video, Category::Other];
const RULE_FORMATS: [(&str, &str); 8] = [
    ("jpg", "JPEG"), ("png", "PNG"), ("webp", "WebP"), ("avif", "AVIF"),
    ("svg", "SVG"), ("bmp", "BMP"), ("tiff", "TIFF"), ("ico", "ICO"),
];
const SHORTCUT_FIELDS: [(ShortcutCommand, &str, &str); 3] = [
    (ShortcutCommand::OpenPanel, "shortcut-open-panel", "打开侧边栏"),
    (ShortcutCommand::ScanPage, "shortcut-scan-page", "提取当前页面"),
    (ShortcutCommand::ScanWindow, "shortcut-scan-window", "提取当前窗口"),
];

#[derive(Default)]
pub struct View {
    captures: Vec<Capture>,
    keys: Vec<Vec<String>>,
    locations: HashMap<String, (usize, usize)>,
    captures_dirty: bool,
    state: State,
    selection: Selection,
}

impl View {
    pub fn set_captures(&mut self, input: Value) -> Result<Value, String> {
        let Captures { captures } = serde_json::from_value(input).map_err(|error| error.to_string())?;
        self.locations.clear();
        self.keys = captures.iter().enumerate().map(|(tab, capture)| {
            capture.assets.iter().enumerate().map(|(position, asset)| {
                let key = format!("{}:{}", capture.tab_id, asset.id);
                self.locations.insert(key.clone(), (tab, position));
                key
            }).collect()
        }).collect();
        self.captures = captures;
        self.captures_dirty = true;
        Ok(json!({}))
    }

    pub fn render(&mut self, input: Value) -> Result<Value, String> {
        let Input { surface, mut settings, action, version, dialog_only, embedded_settings, cached_cards,
            inspector_open, force_render, allow_same_results, size_updates } =
            serde_json::from_value(input).map_err(|error| error.to_string())?;
        let dimensions_changed = !size_updates.is_empty();
        for patch in size_updates {
            if let Some(&(tab, position)) = self.locations.get(&patch.key) {
                let asset = &mut self.captures[tab].assets[position];
                (asset.width, asset.height) = (patch.width, patch.height);
            }
        }
        let rows: Vec<_> = self.captures.iter().zip(&self.keys).flat_map(|(capture, keys)| {
            capture.assets.iter().zip(keys).map(|(asset, key)| Row { key, asset, source: capture })
        }).collect();
        let state = &mut self.state;
        state.inspector_open = state.inspector_open.or(inspector_open);
        let sync = std::mem::take(&mut self.captures_dirty);
        if sync {
            state.sync(&rows, &self.captures, settings.auto_select);
        }
        let searching = action.as_ref().is_some_and(|action|
            matches!(action.name.as_str(), "filter-query" | "filter-source"));
        let previous = action.as_ref().filter(|_| !searching && !force_render && !sync)
            .map(|_| (state.clone(), settings.clone()));
        let mut focus = None;
        let effect = action.as_ref().and_then(|action| {
            apply(&rows, &self.captures, &mut settings, state, action, &mut focus)
        });
        if effect.is_some() && focus.is_none() &&
            previous.is_some_and(|(before, options)| before == *state && options == settings)
        {
            return Ok(json!({ "settings": settings, "effect": effect }));
        }
        let dialog_only = dialog_only && matches!(surface.as_str(), "gallery" | "panel") &&
            action.as_ref().is_some_and(|action| matches!(action.name.as_str(),
                "focus-preview" | "close-preview" | "open-resize" | "close-resize"));
        let watch_sizes = surface != "settings" && (matches!(state.sort.as_str(), "size" | "size-ascending") ||
            [settings.min_width, settings.min_height, settings.max_width, settings.max_height].into_iter().any(|limit| limit > 0));
        let html = match surface.as_str() {
            "settings" => options(&settings, state, &version, embedded_settings),
            "gallery" | "panel" => {
                let visible = state.visible(&rows, &settings);
                if dialog_only {
                    let mut html = String::new();
                    gallery_dialogs(&mut html, &visible, state);
                    html
                } else {
                    if allow_same_results && searching && !force_render && !sync && !watch_sizes &&
                        !dimensions_changed && self.selection.matches(&visible)
                    {
                        return Ok(json!({ "settings": settings }));
                    }
                    self.selection.reset(&visible, &state.selected, settings.drag_select);
                    gallery(&surface, &rows, &visible, &self.captures, &settings, state, &cached_cards)
                }
            }
            _ => return Err("未知扩展页面".into()),
        };
        let size_probes = if surface != "settings" {
            state.in_scope(&rows, &settings).filter(|row| row.asset.width == 0 || row.asset.height == 0)
                .filter(|row| !plays_video(row.asset) && safe_media_url(&row.asset.url))
                .filter(|row| watch_sizes || grid_thumbnail(row.asset))
                .map(|row| row.key).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        Ok(json!({ "html": html, "settings": settings, "effect": effect, "focus": focus,
            "size_probes": size_probes, "watch_sizes": watch_sizes, "dialog_only": dialog_only }))
    }

    pub fn select(&mut self, command: SelectionCommand, checked: Option<bool>) -> SelectionUpdate {
        let selected = &mut self.state.selected;
        let visible = &mut self.selection;
        let mut changes = Vec::new();
        match command {
            SelectionCommand::Asset(Some(index)) => visible.check(selected, index, checked, &mut changes),
            SelectionCommand::Category(Some(slot)) => {
                for index in 0..visible.rows.len() {
                    if visible.rows[index].slot == slot {
                        visible.check(selected, index, checked, &mut changes);
                    }
                }
            }
            SelectionCommand::All | SelectionCommand::Invert => {
                let checked = match command { SelectionCommand::All => Some(checked.unwrap_or(true)), _ => None };
                for index in 0..visible.rows.len() {
                    visible.check(selected, index, checked, &mut changes);
                }
            }
            SelectionCommand::Box(indices) if visible.box_enabled => {
                for index in indices {
                    visible.check(selected, index, None, &mut changes);
                }
            }
            _ => {}
        }
        let total = visible.rows.len();
        let count = visible.count;
        SelectionUpdate {
            count: count as u32,
            resizable: visible.resizable > 0,
            all: count > 0 && count == total,
            percent: (count * 100 / total.max(1)) as u32,
            groups: visible.groups.map(|[count, total]| total > 0 && count == total),
            changes,
        }
    }
}

pub enum SelectionCommand {
    Asset(Option<usize>),
    Category(Option<usize>),
    All,
    Invert,
    Box(BTreeSet<usize>),
}

pub struct SelectionUpdate {
    pub count: u32,
    pub resizable: bool,
    pub all: bool,
    pub percent: u32,
    pub groups: [bool; CATEGORIES.len()],
    pub changes: Vec<(usize, bool)>,
}

#[derive(Default)]
struct Selection {
    rows: Vec<SelectionRow>,
    count: usize,
    resizable: usize,
    groups: [[usize; 2]; CATEGORIES.len()],
    box_enabled: bool,
}

struct SelectionRow {
    key: String,
    slot: usize,
    resizable: bool,
}

impl Selection {
    fn matches(&self, visible: &[&Row<'_>]) -> bool {
        self.rows.len() == visible.len() && CATEGORIES.into_iter()
            .flat_map(|category| visible.iter().filter(move |row| row.asset.category == category))
            .map(|row| row.key).eq(self.rows.iter().map(|row| row.key.as_str()))
    }

    fn reset(&mut self, visible: &[&Row<'_>], selected: &BTreeSet<String>, box_enabled: bool) {
        self.box_enabled = box_enabled;
        self.rows.clear();
        self.count = 0;
        self.resizable = 0;
        self.groups = Default::default();
        for (slot, category) in CATEGORIES.into_iter().enumerate() {
            for row in visible.iter().filter(|row| row.asset.category == category) {
                let resizable = row.asset.kind == MediaKind::Image;
                self.groups[slot][1] += 1;
                if selected.contains(row.key) {
                    self.count += 1;
                    self.groups[slot][0] += 1;
                    self.resizable += usize::from(resizable);
                }
                self.rows.push(SelectionRow { key: row.key.to_owned(), slot, resizable });
            }
        }
    }

    fn check(&mut self, selected: &mut BTreeSet<String>, index: usize, checked: Option<bool>, changes: &mut Vec<(usize, bool)>) {
        let Some(row) = self.rows.get(index) else { return };
        let checked = checked.unwrap_or_else(|| !selected.contains(&row.key));
        if checked {
            if selected.contains(&row.key) { return; }
            selected.insert(row.key.clone());
            self.count += 1;
            self.groups[row.slot][0] += 1;
            self.resizable += usize::from(row.resizable);
        } else {
            if !selected.remove(&row.key) { return; }
            self.count -= 1;
            self.groups[row.slot][0] -= 1;
            self.resizable -= usize::from(row.resizable);
        }
        changes.push((index, checked));
    }
}

impl State {
    fn sync(&mut self, rows: &[Row<'_>], captures: &[Capture], auto_select: bool) {
        let current: BTreeSet<_> = rows.iter().map(|row| row.key.to_owned()).collect();
        self.selected.retain(|key| current.contains(key));
        if auto_select {
            let detail_tabs: BTreeSet<_> = captures.iter()
                .filter(|capture| product_detail(&capture.page_url))
                .map(|capture| capture.tab_id)
                .collect();
            let known = &self.known;
            self.selected.extend(rows.iter().filter(|row| {
                !known.contains(row.key)
                    && row.asset.category != Category::Other
                    && (row.asset.site_filename.is_some()
                        || (detail_tabs.contains(&row.source.tab_id) && row.asset.product.is_some()))
            }).map(|row| row.key.to_owned()));
        }
        self.known = current;
        self.closed.retain(|tab| captures.iter().any(|capture| capture.tab_id == *tab));
        if self.tab.is_some_and(|tab| self.closed.contains(&tab) || !captures.iter().any(|capture| capture.tab_id == tab)) {
            self.tab = None;
        }
        if self.preview.as_ref().is_some_and(|key| !self.known.contains(key)) {
            self.preview = None;
        }
    }

    fn in_scope<'a, 's>(&'s self, rows: &'a [Row<'a>], settings: &'s Settings) -> impl Iterator<Item = &'a Row<'a>> + use<'a, 's> {
        let query = self.query.trim().to_lowercase();
        let source_query = self.source_query.trim().to_lowercase();
        let exclusions = if settings.exclude_images { image_rules(&settings.image_exclusions) } else { Vec::new() };
        rows.iter().filter(move |row| {
            let asset = row.asset;
            !self.closed.contains(&row.source.tab_id)
                && self.tab.is_none_or(|tab| row.source.tab_id == tab)
                && (self.categories.is_empty() || self.categories.contains(asset.category.key()))
                && (self.kind.is_empty() || self.kind == asset.kind.key())
                && (self.format.is_empty() || self.format == asset.mime)
                && (source_query.is_empty() || row.source.page_url.to_lowercase().contains(&source_query))
                && !excluded(row, &exclusions)
                && (query.is_empty()
                    || [asset.url.as_str(), asset.name.as_str(), asset.label.as_str()]
                        .iter().any(|value| value.to_lowercase().contains(&query))
                    || asset.product.as_ref().is_some_and(|product| product.id.contains(&query)))
        })
    }

    fn visible<'a>(&self, rows: &'a [Row<'a>], settings: &Settings) -> Vec<&'a Row<'a>> {
        let mut visible: Vec<_> = self.in_scope(rows, settings).filter(|row| {
            let asset = row.asset;
            let in_range = |size, min, max| (min == 0 || size >= min) && (max == 0 || (size > 0 && size <= max));
            plays_video(asset) || (in_range(asset.width, settings.min_width, settings.max_width)
                && in_range(asset.height, settings.min_height, settings.max_height))
        }).collect();
        if settings.cross_tab_dedupe && self.tab.is_none() {
            let mut seen = HashMap::new();
            visible.retain(|row| *seen.entry((row.asset.category, row.asset.product.as_ref(), &row.asset.url))
                .or_insert(row.source.tab_id) == row.source.tab_id);
        }
        match self.sort.as_str() {
            "size" => visible.sort_by_key(|row| std::cmp::Reverse(u64::from(row.asset.width) * u64::from(row.asset.height))),
            "size-ascending" => visible.sort_by_key(|row| {
                let area = u64::from(row.asset.width) * u64::from(row.asset.height);
                if area == 0 { u64::MAX } else { area }
            }),
            "name" => visible.sort_by(|left, right| left.asset.name.cmp(&right.asset.name)),
            _ => {}
        }
        visible
    }

}

fn image_rules(text: &str) -> Vec<(&str, Regex)> {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).take(20).filter_map(|line| {
        let (domain, expression) = line.split_once(char::is_whitespace)?;
        let domain = domain.strip_prefix("*.").unwrap_or(domain);
        let expression = expression.trim();
        if expression.is_empty() || expression.len() > 512 { return None; }
        Regex::new(expression).ok().map(|regex| (domain, regex))
    }).collect()
}

fn excluded(row: &Row<'_>, rules: &[(&str, Regex)]) -> bool {
    if rules.is_empty() || row.asset.kind == MediaKind::Video { return false; }
    let page = url::Url::parse(&row.source.page_url).ok();
    let host = page.as_ref().and_then(url::Url::host_str).unwrap_or_default();
    rules.iter().any(|(domain, regex)| (*domain == "*" || host.eq_ignore_ascii_case(domain)
        || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))) && regex.is_match(&row.asset.url))
}

fn apply(
    rows: &[Row<'_>],
    captures: &[Capture],
    settings: &mut Settings,
    state: &mut State,
    action: &Action,
    focus: &mut Option<&'static str>,
) -> Option<Value> {
    let value = action.value.as_str();
    state.shortcut_error.clear();
    if let Some((command, _, _)) = SHORTCUT_FIELDS.iter().find(|(_, field, _)| *field == action.name) {
        if let Err(message) = settings.shortcuts.change(*command, value) {
            state.shortcut_error = message.to_owned();
        }
        return None;
    }
    match action.name.as_str() {
        "scan-page" | "scan-window" => {
            state.closed.clear();
            let scope = if action.name == "scan-page" { "page" } else { "window" };
            return Some(json!({"type": "scan", "scope": scope, "tab_id": value.parse::<i64>().ok()}));
        }
        "side-panel" => return Some(json!({"type": "side_panel"})),
        "open-settings" => return Some(if value == "rename" {
            json!({"type": "options", "section": "rename"})
        } else {
            json!({"type": "options"})
        }),
        "return-from-settings" => return Some(json!({"type": "return_from_settings"})),
        "open-gallery" => return Some(json!({"type": "gallery", "tab_id": captures.first().map(|capture| capture.tab_id)})),
        "show-downloads" => return Some(json!({"type": "show_downloads"})),
        "toggle-theme" => settings.dark = action.checked.unwrap_or(!settings.dark),
        "ask-restore-settings" => state.restore_settings = true,
        "cancel-restore-settings" => state.restore_settings = false,
        "restore-settings" if state.restore_settings => {
            *settings = Settings::default();
            state.restore_settings = false;
        }
        "enable-shortcuts" => settings.shortcuts_enabled = action.checked.unwrap_or(!settings.shortcuts_enabled),
        "drag-select" => settings.drag_select = action.checked.unwrap_or(!settings.drag_select),
        "drag-download" => settings.drag_download = action.checked.unwrap_or(!settings.drag_download),
        "cross-tab-dedupe" => settings.cross_tab_dedupe = action.checked.unwrap_or(!settings.cross_tab_dedupe),
        "page-hover-tools" => settings.page_hover_tools = action.checked.unwrap_or(!settings.page_hover_tools),
        "page-extract-button" => settings.page_extract_button = action.checked.unwrap_or(!settings.page_extract_button),
        "exclude-images" => settings.exclude_images = action.checked.unwrap_or(!settings.exclude_images),
        "image-exclusions" => settings.image_exclusions = value.chars().take(4_096).collect(),
        "preview-size" => {
            settings.preview_size = if matches!(value, "compact" | "large") { value.to_owned() } else { String::new() };
        }
        "competitor-naming" => settings.competitor_naming = action.checked.unwrap_or(!settings.competitor_naming),
        "auto-select" => settings.auto_select = action.checked.unwrap_or(!settings.auto_select),
        "group-assets" => settings.group = action.checked.unwrap_or(!settings.group),
        "minimum-width" => settings.min_width = image_limit(value),
        "minimum-height" => settings.min_height = image_limit(value),
        "maximum-width" => settings.max_width = image_limit(value),
        "maximum-height" => settings.max_height = image_limit(value),
        "target-width" => settings.target_width = dimension(value),
        "target-height" => settings.target_height = dimension(value),
        "output-format" => {
            settings.output = if matches!(value, "jpg" | "png" | "webp" | "original") { value.to_owned() } else { String::new() };
        }
        "rename-template" => settings.rename_template = value.chars().take(160).collect(),
        "save-folder" => settings.save_folder = value.chars().take(120).collect(),
        "filter-source" => state.source_query = value.chars().take(2_048).collect(),
        "filter-kind" => state.kind = value.to_owned(),
        "filter-format" => state.format = value.to_owned(),
        "filter-query" => {
            state.query = value.chars().take(2048).collect();
            *focus = Some("asset-query");
        }
        "filter-category" => {
            state.categories.clear();
            if CATEGORIES.iter().any(|category| category.key() == value) {
                state.categories.insert(value.to_owned());
            }
        }
        "filter-category-toggle" if CATEGORIES.iter().any(|category| category.key() == value) => {
            if action.checked.unwrap_or(!state.categories.contains(value)) {
                state.categories.insert(value.to_owned());
            } else {
                state.categories.remove(value);
            }
        }
        "toggle-inspector" => state.inspector_open = Some(!state.inspector_open.unwrap_or(true)),
        "open-resize" => {
            state.preview = None;
            state.resize_open = true;
            *focus = Some("resize-width");
        }
        "close-resize" => state.resize_open = false,
        "filters-clear" => {
            state.categories.clear();
            state.kind.clear();
            state.format.clear();
            state.query.clear();
            state.source_query.clear();
            state.sort.clear();
            settings.min_width = 0;
            settings.min_height = 0;
            settings.max_width = 0;
            settings.max_height = 0;
        }
        "sort" => state.sort = value.to_owned(),
        "activate-tab" => {
            state.tab = value.parse::<i64>().ok().filter(|tab| {
                !state.closed.contains(tab) && captures.iter().any(|capture| capture.tab_id == *tab)
            });
        }
        "close-tab" => {
            if let Ok(tab_id) = value.parse::<i64>() {
                state.closed.insert(tab_id);
                if state.tab == Some(tab_id) {
                    state.tab = None;
                }
                for row in rows.iter().filter(|row| row.source.tab_id == tab_id) {
                    state.selected.remove(row.key);
                }
            }
            state.preview = None;
        }
        "focus-preview" => {
            state.preview = state.visible(rows, settings).iter()
                .find(|row| row.key == value).map(|row| row.key.to_owned());
            if state.preview.is_some() {
                state.resize_open = false;
                *focus = Some("preview-close");
            }
        }
        "close-preview" => state.preview = None,
        "download-selected" | "zip-selected" | "download-category" | "zip-category"
        | "download-asset" | "save-asset-as" | "export-links" | "copy-links" | "search-baidu" | "edit-asset" | "apply-resize" => {
            let visible = state.visible(rows, settings);
            let category_has_selection = visible.iter().any(|row| {
                row.asset.category.key() == value && state.selected.contains(row.key)
            });
            let chosen: Vec<_> = visible.into_iter().filter(|row| match action.name.as_str() {
                "download-category" | "zip-category" => row.asset.category.key() == value
                    && (!category_has_selection || state.selected.contains(row.key)),
                "download-asset" | "save-asset-as" | "search-baidu" | "edit-asset" => row.key == value,
                "apply-resize" => row.asset.kind == MediaKind::Image && state.selected.contains(row.key),
                _ => state.selected.contains(row.key),
            }).collect();
            let first = chosen.first()?;
            let title = if chosen.iter().all(|row| row.source.tab_id == first.source.tab_id) {
                first.source.title.as_str()
            } else {
                "图片批量下载"
            };
            return Some(match action.name.as_str() {
                "export-links" | "copy-links" => {
                    let text = chosen.iter().map(|row| row.asset.url.as_str()).collect::<Vec<_>>().join("\r\n");
                    if action.name == "export-links" {
                        json!({"type": "file", "filename": "图片链接.txt", "text": text})
                    } else {
                        json!({"type": "clipboard", "text": text})
                    }
                }
                "search-baidu" => json!({"type": "search_baidu", "url": first.asset.url}),
                "edit-asset" if first.asset.kind == MediaKind::Image =>
                    json!({"type": "editor", "asset": first.asset, "title": title}),
                "edit-asset" => return None,
                "apply-resize" => {
                    let width = dimension(value);
                    if width == 0 {
                        return None;
                    }
                    state.resize_open = false;
                    let assets = chosen.iter().map(|row| row.asset).collect::<Vec<_>>();
                    json!({"type": "download", "assets": assets, "mode": "files", "title": title, "resize_width": width})
                }
                _ => {
                    let assets = chosen.iter().map(|row| row.asset).collect::<Vec<_>>();
                    let mode = match action.name.as_str() {
                        "zip-selected" | "zip-category" => "zip",
                        "save-asset-as" => "save_as",
                        _ => "files",
                    };
                    json!({"type": "download", "assets": assets, "mode": mode, "title": title})
                }
            });
        }
        action if action.starts_with("format-rule-") => {
            let source = &action["format-rule-".len()..];
            if RULE_FORMATS.iter().any(|(key, _)| *key == source) {
                if matches!(value, "jpg" | "png" | "webp") && value != source {
                    settings.format_rules.insert(source.to_owned(), value.to_owned());
                    settings.output.clear();
                } else {
                    settings.format_rules.remove(source);
                }
            }
        }
        _ => {}
    }
    None
}

fn product_detail(address: &str) -> bool {
    let Ok(url) = url::Url::parse(address) else { return false; };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match (url.host_str(), url.path()) {
        (Some("item.taobao.com" | "detail.tmall.com" | "detail.tmall.hk"), "/item.htm")
        | (Some("h5.m.taobao.com"), "/awp/core/detail.htm") => true,
        (Some("detail.1688.com"), path) => path.starts_with("/offer/") && path.ends_with(".html"),
        (Some("item.jd.com"), path) => path.ends_with(".html"),
        _ => false,
    }
}

fn dimension(value: &str) -> u32 {
    value.parse::<u32>().ok().filter(|value| *value <= 12_000).unwrap_or(0)
}

fn image_limit(value: &str) -> u32 {
    value.parse::<u32>().ok().filter(|number| *number <= 99_998).unwrap_or(0)
}

fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            _ => output.push(ch),
        }
    }
    output
}

fn begin(surface: &str, settings: &Settings) -> String {
    format!("<main class=\"surface surface-{surface} theme-{}\" data-preview-size=\"{}\">",
        if settings.dark { "dark" } else { "light" }, escape(&settings.preview_size))
}

fn heading(html: &mut String, title: &str, settings: &Settings) {
    let icon = if settings.dark { "icon-night-48.png" } else { "icon-48.png" };
    write!(html, r#"<header class="topbar"><button type="button" class="theme-button" data-action="toggle-theme" aria-label="切换浅色或深色主题"><img src="{icon}" alt="" width="28" height="28"></button><h1>{}</h1></header>"#, escape(title)).unwrap();
}

fn button(html: &mut String, action: &str, value: &str, label: &str, disabled: bool) {
    let glyph = match action {
        "download-selected" => "download",
        "zip-selected" => "archive",
        "export-links" | "copy-links" => "link",
        _ => "",
    };
    write!(html, r#"<button type="button" data-action="{}" data-value="{}"{}>"#,
        escape(action), escape(value), if disabled { " disabled" } else { "" }).unwrap();
    if !glyph.is_empty() {
        icon(html, glyph);
    }
    html.push_str(&escape(label));
    html.push_str("</button>");
}

fn icon(html: &mut String, glyph: &str) {
    write!(html, r#"<span class="glyph glyph-{glyph}" aria-hidden="true"></span>"#).unwrap();
}

fn icon_button(html: &mut String, action: &str, value: &str, label: &str, glyph: &str) {
    let label = escape(label);
    write!(html, r#"<button type="button" class="icon-button" data-action="{action}" data-value="{}" aria-label="{label}" title="{label}">"#, escape(value)).unwrap();
    icon(html, glyph);
    html.push_str("</button>");
}

fn check(html: &mut String, action: &str, value: &str, label: &str, checked: bool) {
    write!(html, r#"<label class="check"><input type="checkbox" data-action="{}" data-value="{}"{}><span>{}</span></label>"#,
        escape(action), escape(value), if checked { " checked" } else { "" }, escape(label)).unwrap();
}

fn select(html: &mut String, action: &str, label: &str, value: &str, options: &[(&str, &str)]) {
    write!(html, r#"<label class="field">{}<select data-action="{}">"#, escape(label), escape(action)).unwrap();
    for &(key, name) in options {
        write!(html, r#"<option value="{}"{}>{}</option>"#, escape(key),
            if key == value { " selected" } else { "" }, escape(name)).unwrap();
    }
    html.push_str("</select></label>");
}

fn number(html: &mut String, action: &str, label: &str, number: u32) {
    let value = if number == 0 { String::new() } else { number.to_string() };
    let max = if action.starts_with("minimum-") || action.starts_with("maximum-") { 99_998 } else { 12_000 };
    write!(html, r#"<label class="field">{}<input type="number" min="0" max="{max}" data-action="{}" value="{value}" placeholder="不限"></label>"#,
        escape(label), escape(action)).unwrap();
}

fn options(settings: &Settings, state: &State, version: &str, embedded: bool) -> String {
    let mut html = begin("settings", settings);
    let logo = if settings.dark { "icon-night-48.png" } else { "icon-48.png" };
    write!(html, r#"<aside class="settings-nav"><header class="settings-brand"><button type="button" class="theme-button" data-action="toggle-theme" aria-label="切换浅色或深色主题"><img src="{logo}" alt="" width="40" height="40"></button><strong>图片批量下载</strong></header><nav aria-label="设置导航">"#).unwrap();
    for (anchor, title, glyph) in [
        ("general", "提取与选择", "filter"),
        ("site-rules", "网站专用规则", "filter"),
        ("rename", "下载与命名", "download"),
        ("conversion", "格式转换", "image"),
        ("shortcuts", "快捷键", "keyboard"),
        ("about", "使用说明", "info"),
    ] {
        write!(html, r##"<a href="#{anchor}">"##).unwrap();
        icon(&mut html, glyph);
        write!(html, "<span>{title}</span></a>").unwrap();
    }
    html.push_str(r#"</nav></aside><div class="settings-content"><header class="settings-heading"><div class="settings-heading-main">"#);
    button(&mut html, "return-from-settings", "", if embedded { "关闭" } else { "返回" }, false);
    html.push_str(r#"<div><h1>图片批量下载设置</h1><p>修改后自动保存</p></div></div><div class="settings-head-actions">"#);
    if state.restore_settings {
        button(&mut html, "cancel-restore-settings", "", "取消", false);
        button(&mut html, "restore-settings", "", "确认恢复默认", false);
    } else {
        button(&mut html, "ask-restore-settings", "", "恢复默认", false);
    }
    html.push_str(r#"</div></header><div class="settings-scroll">"#);

    settings_section(&mut html, "general", "提取与选择", "filter", "按素材类型和原图尺寸提取所需内容");
    html.push_str(r#"<div class="settings-controls settings-extraction"><div class="settings-toggles">"#);
    check(&mut html, "toggle-theme", "", "深色主题", settings.dark);
    check(&mut html, "auto-select", "", "自动选择新提取的素材", settings.auto_select);
    check(&mut html, "drag-select", "", "拖动鼠标框选", settings.drag_select);
    check(&mut html, "drag-download", "", "在网页拖拽图片下载", settings.drag_download);
    check(&mut html, "cross-tab-dedupe", "", "全窗口提取时合并重复素材", settings.cross_tab_dedupe);
    check(&mut html, "page-hover-tools", "", "网页图片悬停工具", settings.page_hover_tools);
    check(&mut html, "page-extract-button", "", "在网页显示提取按钮", settings.page_extract_button);
    html.push_str(r#"</div><div class="settings-fields settings-dimensions">"#);
    number(&mut html, "minimum-width", "最小宽度", settings.min_width);
    number(&mut html, "maximum-width", "最大宽度", settings.max_width);
    number(&mut html, "minimum-height", "最小高度", settings.min_height);
    number(&mut html, "maximum-height", "最大高度", settings.max_height);
    html.push_str(r#"<p class="settings-field-note">按原图像素筛选，留空表示不限。</p>"#);
    preview_size(&mut html, settings);
    html.push_str(r#"</div></div><details id="image-exclusions" class="settings-controls settings-extra"><summary>图片排除规则</summary>"#);
    check(&mut html, "exclude-images", "", "开启图片过滤", settings.exclude_images);
    write!(html, r#"<label for="excluded-images" class="settings-field-note">每行一个域名和正则表达式，中间用空格隔开。域名用 * 表示所有网页。</label><textarea id="excluded-images" rows="3" maxlength="4096" data-action="image-exclusions" placeholder="example.com /thumb/">{}</textarea>"#, escape(&settings.image_exclusions)).unwrap();
    let invalid = settings.image_exclusions.lines().filter(|line| !line.trim().is_empty()).count()
        .saturating_sub(image_rules(&settings.image_exclusions).len());
    if invalid > 0 {
        write!(html, r#"<p class="settings-field-note" role="status">有 {invalid} 条未生效。最多使用 20 条有效规则。</p>"#).unwrap();
    }
    html.push_str("</details></section>");

    settings_section(&mut html, "site-rules", "网站专用规则", "filter", "描述你的需求，让 AI 适配当前网站");
    html.push_str(r#"<div id="site-rules-panel" class="settings-controls site-rule-controls">
      <label class="field" for="site-rule-tab">试跑网页<select id="site-rule-tab"></select></label>
      <label class="field" for="site-rule-need">用一句话描述你的需求<textarea id="site-rule-need" rows="2" maxlength="1200"></textarea></label>
      <div class="site-rule-actions"><button class="button primary" type="button" data-site-rule="handoff">复制给 AI 的指令</button>
      <button class="button" type="button" data-site-rule="refresh">刷新网页列表</button></div>
      <p class="settings-field-note">把指令交给能操作浏览器的 AI，由它检查网页、试跑并启用规则。</p>
      <textarea id="site-rule-prompt" rows="5" readonly hidden aria-label="给 AI 的指令"></textarea>
      <details id="site-rule-import"><summary>试跑和启用 AI 规则</summary>
        <label class="field" for="site-rule-draft">AI 生成的规则<textarea id="site-rule-draft" rows="6" maxlength="8192" spellcheck="false"></textarea></label>
        <div class="site-rule-actions"><button class="button" type="button" data-site-rule="preview">试跑规则</button>
        <button class="button primary" type="button" data-site-rule="enable" disabled>启用规则</button></div>
        <div id="site-rule-preview" role="region" aria-label="试跑结果"></div>
      </details>
      <output id="site-rule-status" class="settings-field-note" aria-live="polite"></output>
      <details id="site-rule-saved"><summary>已启用的网站规则</summary><ul id="site-rule-list" class="site-rule-list"></ul></details>
    </div></section>"#);

    settings_section(&mut html, "rename", "下载与命名", "download", "设置保存目录和文件名");
    html.push_str(r#"<div class="settings-controls settings-naming"><div class="settings-toggles">"#);
    check(&mut html, "competitor-naming", "", "竞品命名", settings.competitor_naming);
    check(&mut html, "group-assets", "", "按分类保存到子文件夹", settings.group);
    html.push_str("</div>");
    write!(html, r#"<label class="field settings-text-field"><span>保存文件夹</span><input type="text" maxlength="120" data-action="save-folder" value="{}" placeholder="留空时保存到浏览器下载目录" aria-describedby="save-folder-help"><small id="save-folder-help">使用 {{title}} 按页面标题建立子文件夹。</small></label>"#, escape(&settings.save_folder)).unwrap();
    write!(html, r#"<label class="field settings-text-field"><span>自定义文件名</span><input type="text" maxlength="160" data-action="rename-template" value="{}" placeholder="留空时按素材命名" aria-describedby="rename-template-help"><small id="rename-template-help">可用 <code>{{name}}</code> 原名称、<code>{{index}}</code> 序号、<code>{{category}}</code> 分类、<code>{{id}}</code> 商品 ID、<code>{{title}}</code> 页面标题、<code>{{date}}</code> 时间和 <code>{{ext}}</code> 格式。</small></label>"#, escape(&settings.rename_template)).unwrap();
    html.push_str("</div></section>");

    settings_section(&mut html, "conversion", "格式转换", "image", "设置下载图片的格式与输出尺寸");
    html.push_str(r#"<div class="settings-controls settings-fields settings-conversion">"#);
    conversions(&mut html, settings);
    html.push_str(r#"</div><details id="format-rules" class="settings-controls settings-extra"><summary>按来源格式转换</summary><div class="settings-fields">"#);
    for (source, label) in RULE_FORMATS {
        let chosen = settings.format_rules.get(source).map(String::as_str).unwrap_or_default();
        let chosen = if chosen == "jpeg" { "jpg" } else { chosen };
        let outputs = [("", "保持原格式"), ("jpg", "JPEG"), ("png", "PNG"), ("webp", "WebP")];
        let outputs: Vec<_> = outputs.into_iter().filter(|(key, _)| *key != source).collect();
        select(&mut html, &format!("format-rule-{source}"), label, chosen, &outputs);
    }
    html.push_str("</div></details></section>");

    settings_section(&mut html, "shortcuts", "快捷键", "keyboard", "在浏览网页时快速提取图片或打开侧边栏");
    html.push_str(r#"<div class="settings-controls settings-fields settings-shortcuts">"#);
    check(&mut html, "enable-shortcuts", "", "启用快捷键", settings.shortcuts_enabled);
    for (command, field, label) in SHORTCUT_FIELDS {
        let active = settings.shortcuts.code(command).unwrap_or_default();
        write!(html, r#"<label class="field">{label}<select data-action="{field}"><option value=""{}>未设置</option>"#,
            if active.is_empty() { " selected" } else { "" }).unwrap();
        for letter in 'A'..='Z' {
            let code = format!("Key{letter}");
            let already_used = !settings.shortcuts.available_for(command, &code);
            write!(html, r#"<option value="{code}"{}>Alt + {letter}</option>"#,
                if code == active { " selected" } else if already_used { " disabled" } else { "" }).unwrap();
        }
        html.push_str("</select></label>");
    }
    if !state.shortcut_error.is_empty() {
        write!(html, r#"<p class="settings-field-note" role="status">{}</p>"#, escape(&state.shortcut_error)).unwrap();
    }
    html.push_str("</div></section>");

    settings_section(&mut html, "about", "使用说明", "info", "");
    html.push_str(r#"<ul class="settings-controls settings-guide"><li>通过工具栏提取当前页面或整个窗口。选择素材后可以逐张、按分类、批量下载，或打包为 ZIP。</li><li>开启竞品命名后，识别到商品 ID 的素材会加上商品 ID 和北京时间。淘宝搜索页的商品主图还会保留商品标题。</li>"#);
    if !version.is_empty() {
        write!(html, "<li>版本 v{}</li>", escape(version)).unwrap();
    }
    html.push_str("</ul></section></div></div></main>");
    html
}

fn settings_section(html: &mut String, id: &str, title: &str, glyph: &str, description: &str) {
    write!(html, r#"<section class="settings-block" id="{id}" aria-labelledby="{id}-title"><header class="settings-section-heading"><span class="settings-section-icon">"#).unwrap();
    icon(html, glyph);
    write!(html, r#"</span><div><h2 id="{id}-title">{title}</h2>"#).unwrap();
    if !description.is_empty() {
        write!(html, "<p>{description}</p>").unwrap();
    }
    html.push_str("</div></header>");
}

fn conversions(html: &mut String, settings: &Settings) {
    let automatic = if settings.format_rules.is_empty() { "原格式" } else { "按已有格式规则" };
    select(html, "output-format", "保存格式", &settings.output, &[("", automatic), ("original", "保持原格式"), ("jpg", "JPG"), ("png", "PNG"), ("webp", "WEBP")]);
    number(html, "target-width", "目标宽度", settings.target_width);
    number(html, "target-height", "目标高度", settings.target_height);
}

fn preview_size(html: &mut String, settings: &Settings) {
    select(html, "preview-size", "缩略图大小", &settings.preview_size, &[("", "标准"), ("compact", "紧凑"), ("large", "大图")]);
}

fn gallery(surface: &str, rows: &[Row<'_>], visible: &[&Row<'_>], captures: &[Capture], settings: &Settings, state: &State, cached_cards: &BTreeSet<String>) -> String {
    let mut html = begin(surface, settings);
    let fullscreen = surface == "gallery";
    let panel_open = fullscreen && state.inspector_open.unwrap_or(true);
    let refresh_tab = if fullscreen {
        state.tab.or_else(|| captures.iter().find(|capture| !state.closed.contains(&capture.tab_id)).map(|capture| capture.tab_id))
    } else {
        None
    };
    let refresh_value = refresh_tab.map_or_else(String::new, |tab| tab.to_string());
    if fullscreen {
        let logo = if settings.dark { "icon-night-48.png" } else { "icon-48.png" };
        write!(html, r#"<nav class="workbench-rail" aria-label="图库导航"><button type="button" class="theme-button" data-action="toggle-theme" aria-label="切换浅色或深色主题" title="切换主题"><img src="{logo}" alt="" width="34" height="34"></button><div class="rail-tools">"#).unwrap();
        icon_button(&mut html, "scan-page", &refresh_value, "重新提取当前页面", "window");
        icon_button(&mut html, "scan-window", "", "提取当前窗口", "windows");
        html.push_str(r#"</div><div class="rail-footer">"#);
        icon_button(&mut html, "show-downloads", "", "查看下载", "download");
        icon_button(&mut html, "open-settings", "", "设置", "settings");
        html.push_str("</div></nav>");
    }
    html.push_str(r#"<div class="workbench"><div class="workbench-head">"#);
    if fullscreen {
        write!(html, r#"<header class="topbar"><h1>图片批量下载</h1><button type="button" id="inspector-toggle" class="panel-toggle" data-action="toggle-inspector" aria-expanded="{panel_open}" aria-controls="asset-inspector">"#).unwrap();
        icon(&mut html, "panel");
        html.push_str("资产面板</button></header>");
    } else {
        heading(&mut html, "图片批量下载侧栏", settings);
    }
    let selected = visible.iter().filter(|row| state.selected.contains(row.key)).count();
    html.push_str(r#"<section class="controls" aria-label="素材工具"><div class="toolbar">"#);
    check(&mut html, "select-all", "", "全选", selected > 0 && selected == visible.len());
    button(&mut html, "inverse-selection", "", "反选", visible.is_empty());
    button(&mut html, "export-links", "", "导出链接", selected == 0);
    button(&mut html, "download-selected", "", "批量下载", selected == 0);
    button(&mut html, "zip-selected", "", "下载为压缩包", selected == 0);
    check(&mut html, "competitor-naming", "", "竞品命名", settings.competitor_naming);
    write!(html, "<output class=\"selection-count\" aria-live=\"polite\">已选择 {selected} / 全部 {}</output>", visible.len()).unwrap();
    html.push_str("</div>");
    filters(&mut html, rows, settings, state);
    html.push_str("</section>");
    tabs(&mut html, captures, state);
    html.push_str("</div>");
    write!(html, r#"<div class="gallery-results"{}>"#,
        if surface == "gallery" && settings.drag_select { " data-box-select" } else { "" }).unwrap();
    if visible.is_empty() {
        html.push_str(if rows.is_empty() { "<p class=\"empty\">暂无素材，请先提取页面。</p>" } else { "<p class=\"empty\">当前筛选下没有素材。</p>" });
    } else if visible.iter().any(|row| row.asset.category != Category::Other) {
        for (slot, category) in CATEGORIES.into_iter().enumerate() {
            let group: Vec<_> = visible.iter().copied().filter(|row| row.asset.category == category).collect();
            if !group.is_empty() {
                asset_section(&mut html, &group, state, Some((slot, category)), cached_cards);
            }
        }
    } else {
        asset_section(&mut html, visible, state, None, cached_cards);
    }
    html.push_str("</div>");
    if surface == "panel" {
        html.push_str(r#"<footer class="bottom-bar">"#);
        icon_button(&mut html, "open-settings", "", "设置", "settings");
        button(&mut html, "scan-page", "", "刷新当前页", false);
        button(&mut html, "open-gallery", "", "在独立标签页查看", false);
        icon_button(&mut html, "show-downloads", "", "查看下载", "download");
        html.push_str("</footer>");
    }
    html.push_str("</div>");
    if panel_open {
        inspector(&mut html, rows, visible, selected, settings, state);
    }
    gallery_dialogs(&mut html, visible, state);
    html.push_str("</main>");
    html
}

fn gallery_dialogs(html: &mut String, visible: &[&Row<'_>], state: &State) {
    preview(html, visible, state);
    if state.resize_open {
        html.push_str(r#"<dialog id="resize-dialog" class="preview-dialog resize-dialog" data-modal="resize" aria-labelledby="resize-title"><form data-resize-form><h2 id="resize-title">一键规范尺寸</h2><label class="field">宽度（像素）<input name="width" id="resize-width" data-action="resize-width" type="number" min="1" max="12000" step="1" value="1200" required></label><div class="preview-actions"><button type="button" data-action="close-resize">取消</button><button type="submit">应用并下载</button></div></form></dialog>"#);
    }
}

fn filters(html: &mut String, rows: &[Row<'_>], settings: &Settings, state: &State) {
    html.push_str(r#"<div class="filterbar" aria-label="筛选素材">"#);
    let mut categories = vec![("", "全部分类")];
    categories.extend(CATEGORIES.iter().filter(|category| rows.iter().any(|row| row.asset.category.key() == category.key()))
        .map(|category| (category.key(), category.label())));
    let category = if state.categories.len() == 1 { state.categories.iter().next().map_or("", String::as_str) } else { "" };
    select(html, "filter-category", "分类", category, &categories);
    select(html, "filter-kind", "类型", &state.kind, &[("", "全部类型"), ("image", "图片"), ("gif", "动图"), ("video", "视频")]);
    let mimes: BTreeSet<_> = rows.iter().map(|row| row.asset.mime.as_str()).filter(|mime| !mime.is_empty()).collect();
    let names: Vec<_> = mimes.iter().map(|mime| format_name(mime)).collect();
    let mut formats = vec![("", "全部格式")];
    formats.extend(mimes.into_iter().zip(names.iter().map(String::as_str)));
    select(html, "filter-format", "格式", &state.format, &formats);
    select(html, "sort", "排序", &state.sort, &[("", "自动排序"), ("size", "尺寸从大到小"), ("size-ascending", "尺寸从小到大"), ("name", "按文件名")]);
    write!(html, r#"<label class="field">搜索<input id="asset-query" type="search" data-action="filter-query" value="{}" placeholder="链接、文件名或商品 ID"></label>"#, escape(&state.query)).unwrap();
    html.push_str(r#"<details id="filter-dimensions" class="size-filter"><summary>尺寸</summary><div class="size-options">"#);
    number(html, "minimum-width", "最小宽度", settings.min_width);
    number(html, "minimum-height", "最小高度", settings.min_height);
    number(html, "maximum-width", "最大宽度", settings.max_width);
    number(html, "maximum-height", "最大高度", settings.max_height);
    html.push_str("</div></details>");
    button(html, "filters-clear", "", "清除筛选", false);
    html.push_str("</div>");
}

fn tabs(html: &mut String, captures: &[Capture], state: &State) {
    if captures.is_empty() {
        return;
    }
    html.push_str(r#"<nav class="collection-tabs" aria-label="来源标签页">"#);
    if captures.len() > 1 {
        write!(html, r#"<button type="button" data-action="activate-tab" data-value="" aria-pressed="{}">全部页面</button>"#, state.tab.is_none()).unwrap();
    }
    for capture in captures.iter().filter(|capture| !state.closed.contains(&capture.tab_id)) {
        let title = if capture.title.is_empty() { &capture.page_url } else { &capture.title };
        let title = escape(title);
        write!(html, r#"<span class="collection-tab"><button type="button" data-action="activate-tab" data-value="{}" aria-pressed="{}" title="{title}" data-source-text>{title}</button><button type="button" data-action="close-tab" data-value="{}" aria-label="移除来源 {title}" data-i18n-aria-label="移除来源 {{title}}" data-i18n-title="{title}">×</button></span>"#,
            capture.tab_id, state.tab == Some(capture.tab_id) || captures.len() == 1, capture.tab_id).unwrap();
    }
    html.push_str("</nav>");
}

fn asset_section(html: &mut String, rows: &[&Row<'_>], state: &State, category: Option<(usize, Category)>, cached_cards: &BTreeSet<String>) {
    html.push_str(r#"<section class="asset-section">"#);
    if let Some((slot, category)) = category {
        let count = rows.iter().filter(|row| state.selected.contains(row.key)).count();
        write!(html, "<header class=\"section-heading\"><h2>{} <small>{}</small></h2>", category.label(), rows.len()).unwrap();
        let label = category.label();
        write!(html, r#"<div class="section-actions"><label class="check icon-check" title="选择{label}"><input type="checkbox" data-action="select-category" data-value="{}" data-selection-group="{slot}" aria-label="选择{label}"{}></label>"#,
            category.key(), if count == rows.len() { " checked" } else { "" }).unwrap();
        icon_button(html, "download-category", category.key(), &format!("下载{label}"), "download");
        icon_button(html, "zip-category", category.key(), &format!("打包{label}"), "archive");
        html.push_str("</div>");
        html.push_str("</header>");
    }
    html.push_str(r#"<div class="asset-grid picContainer">"#);
    for row in rows {
        let selected = state.selected.contains(row.key);
        if cached_cards.contains(row.key) {
            write!(html, r#"<template data-card-key="{}" data-size="{}" data-selected="{selected}"></template>"#,
                escape(row.key), size_text(row.asset)).unwrap();
        } else {
            asset_card(html, row, selected);
        }
    }
    html.push_str("</div></section>");
}

fn label(asset: &Asset) -> &str {
    if asset.label.trim().is_empty() { &asset.name } else { &asset.label }
}

fn safe_media_url(url: &str) -> bool {
    ["https://", "http://", "blob:", "data:image/", "data:video/"].iter().any(|prefix| url.starts_with(prefix))
}

fn plays_video(asset: &Asset) -> bool {
    asset.kind == MediaKind::Video || asset.mime.starts_with("video/")
}

fn format_name(mime: &str) -> String {
    let name = mime.rsplit('/').next().unwrap_or("").split(';').next().unwrap_or("");
    if name == "jpeg" { "JPG".to_owned() } else { name.to_ascii_uppercase() }
}

fn size_text(asset: &Asset) -> String {
    if asset.width == 0 || asset.height == 0 { "尺寸未知".to_owned() }
    else { format!("{}×{}", asset.width, asset.height) }
}

fn grid_thumbnail(asset: &Asset) -> bool {
    asset.mime == "image/jpeg" && asset.category == Category::Main
        && asset.product.as_ref().is_some_and(|product| product.site == "taobao")
        && asset.preview.as_deref().is_some_and(|preview| preview != asset.url && safe_media_url(preview))
}

fn asset_card(html: &mut String, row: &Row<'_>, selected: bool) {
    let asset = row.asset;
    let key = escape(row.key);
    let title = escape(label(asset));
    let url = asset.preview.as_deref().filter(|url| safe_media_url(url));
    let url = url.or_else(|| (!plays_video(asset) && safe_media_url(&asset.url)).then_some(asset.url.as_str()));
    write!(html, r#"<article class="asset-card{}" data-asset-id="{key}" title="{title}" data-source-text><label class="asset-preview">"#,
        if selected { " is-selected" } else { "" }).unwrap();
    if let Some(url) = url {
        html.push_str("<img");
        if url == asset.url {
            html.push_str(" data-measure-original");
        } else if grid_thumbnail(asset) {
            write!(html, r#" data-thumbnail-original="{}""#, escape(&asset.url)).unwrap();
        }
        write!(html, r#" loading="lazy" decoding="async" src="{}" alt="" draggable="false">"#, escape(url)).unwrap();
    } else {
        html.push_str(match asset.kind { MediaKind::Video => "视频", MediaKind::Gif => "动图", MediaKind::Image => "预览" });
    }
    write!(html, r#"<input class="card-check" type="checkbox" data-action="select-asset" data-value="{key}" aria-label="选择 {title}" data-i18n-aria-label="选择 {{name}}" data-i18n-name="{title}"{}></label><div class="asset-caption"><div class="asset-meta"><span data-original-size="{key}">{}</span><span>{}</span></div><div class="asset-actions">"#,
        if selected { " checked" } else { "" },
        size_text(asset),
        escape(&format_name(&asset.mime))).unwrap();
    if asset.kind == MediaKind::Image {
        icon_button(html, "edit-asset", row.key, "编辑图片", "image");
    }
    for (action, command, glyph) in [("download-asset", "下载", "download"), ("focus-preview", "预览", "expand")] {
        write!(html, r#"<button type="button" class="icon-button" data-action="{action}" data-value="{key}" aria-label="{command} {title}" data-i18n-aria-label="{command} {{name}}" data-i18n-name="{title}" title="{command}">"#).unwrap();
        icon(html, glyph);
        html.push_str("</button>");
    }
    if asset.url.starts_with("https://") || asset.url.starts_with("http://") {
        write!(html, r#"<a class="asset-original" href="{}" target="_blank" rel="noopener noreferrer" title="打开原图" aria-label="打开原图">"#,
            escape(&asset.url)).unwrap();
        icon(html, "external");
        html.push_str("</a>");
    }
    html.push_str("</div></div></article>");
}

fn inspector(html: &mut String, rows: &[Row<'_>], visible: &[&Row<'_>], selected: usize, settings: &Settings, state: &State) {
    let total = visible.len();
    let percent = selected * 100 / total.max(1);
    html.push_str(r#"<aside id="asset-inspector" class="asset-inspector" aria-label="资产面板"><section class="inspector-card">"#);
    html.push_str(r#"<h2><span class="glyph glyph-chart" aria-hidden="true"></span>资产概览</h2>"#);
    write!(html, r#"<div class="asset-summary"><div><strong>{selected}</strong> / {total}<small>已选择 / 全部</small></div><div class="selection-ring" style="--percent:{percent}%" aria-label="已选择 {percent}%"><span>{percent}%</span></div></div><ul class="asset-meters">"#).unwrap();
    for (kind, title, glyph) in [(MediaKind::Image, "图片", "image"), (MediaKind::Video, "视频", "play"), (MediaKind::Gif, "动图", "film")] {
        let count = visible.iter().filter(|row| row.asset.kind == kind).count();
        let meter = count * 100 / total.max(1);
        write!(html, r#"<li><span class="glyph glyph-{glyph}" aria-hidden="true"></span>{title}<output>{count}</output><span class="asset-meter" style="--percent:{meter}%" aria-hidden="true"></span></li>"#).unwrap();
    }
    html.push_str(r#"</ul></section><section class="inspector-card inspector-actions"><h2><span class="glyph glyph-bolt" aria-hidden="true"></span>快捷操作</h2>"#);
    button(html, "download-selected", "", &format!("批量下载（{selected}）"), selected == 0);
    button(html, "zip-selected", "", "下载为压缩包", selected == 0);
    button(html, "export-links", "", "导出链接", selected == 0);
    button(html, "open-settings", "rename", "批量重命名", false);
    button(html, "open-resize", "", "一键规范尺寸", !visible.iter().any(|row| row.asset.kind == MediaKind::Image && state.selected.contains(row.key)));
    html.push_str("</section>");
    html.push_str(r#"<section class="inspector-card"><header class="inspector-heading"><h2><span class="glyph glyph-tag" aria-hidden="true"></span>分类筛选</h2>"#);
    button(html, "filter-category", "", "全部", state.categories.is_empty());
    html.push_str(r#"</header><div class="inspector-categories">"#);
    for category in CATEGORIES {
        let count = rows.iter().filter(|row| {
            row.asset.category == category && !state.closed.contains(&row.source.tab_id) &&
                state.tab.is_none_or(|tab| tab == row.source.tab_id)
        }).count();
        if count != 0 {
            let key = category.key();
            write!(html, r#"<label class="check"><input type="checkbox" data-action="filter-category-toggle" data-value="{key}"{}><span>{}</span><small>{count}</small></label>"#,
                if state.categories.contains(key) { " checked" } else { "" }, category.label()).unwrap();
        }
    }
    html.push_str(r#"</div></section><details id="conversion-controls" class="inspector-card conversion"><summary><span class="glyph glyph-filter" aria-hidden="true"></span>高级筛选</summary><div class="inspector-details">"#);
    write!(html, r#"<label class="field">来源网页<input type="search" data-action="filter-source" value="{}" placeholder="页网址"></label>"#, escape(&state.source_query)).unwrap();
    number(html, "minimum-width", "最小宽度", settings.min_width);
    number(html, "minimum-height", "最小高度", settings.min_height);
    number(html, "maximum-width", "最大宽度", settings.max_width);
    number(html, "maximum-height", "最大高度", settings.max_height);
    button(html, "copy-links", "", "复制已选链接", selected == 0);
    html.push_str(r#"</div></details><details id="preset-controls" class="inspector-card conversion"><summary><span class="glyph glyph-window" aria-hidden="true"></span>预设设置</summary><div class="inspector-details">"#);
    conversions(html, settings);
    preview_size(html, settings);
    html.push_str("</div></details></aside>");
}

fn preview(html: &mut String, rows: &[&Row<'_>], state: &State) {
    let Some(row) = state.preview.as_deref().and_then(|key| rows.iter().find(|row| row.key == key)) else {
        return;
    };
    let asset = row.asset;
    let title = escape(label(asset));
    let key = escape(row.key);
    write!(html, r#"<dialog id="preview-dialog" class="preview-dialog" data-modal="preview" data-preview-asset="{key}" aria-labelledby="preview-title"><header><h2 id="preview-title" data-source-text>{title}</h2><button type="button" id="preview-close" data-action="close-preview">关闭</button></header>"#).unwrap();
    if safe_media_url(&asset.url) {
        if plays_video(asset) {
            write!(html, r#"<video data-measure-original src="{}" preload="metadata" controls></video>"#, escape(&asset.url)).unwrap();
        } else {
            write!(html, r#"<img data-measure-original src="{}" alt="">"#, escape(&asset.url)).unwrap();
        }
    }
    write!(html, r#"<p><span data-original-size="{key}">{}</span> · {}</p><div class="preview-actions">"#,
        size_text(asset), escape(&format_name(&asset.mime))).unwrap();
    button(html, "download-asset", row.key, "下载这张", false);
    button(html, "save-asset-as", row.key, "另存为", false);
    if asset.kind == MediaKind::Image {
        button(html, "edit-asset", row.key, "编辑图片", false);
    }
    if !plays_video(asset) && (asset.url.starts_with("http://") || asset.url.starts_with("https://")) {
        button(html, "search-baidu", row.key, "百度搜图", false);
    }
    html.push_str("</div></dialog>");
}

#[cfg(test)]
mod tests {
    use super::{SelectionCommand, View};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    fn listing() -> Value {
        json!({
            "tab_id": 5, "title": "淘宝搜索", "page_url": "https://s.taobao.com/search?id=999",
            "assets": [
                {"id": "hero", "url": "https://img.alicdn.com/a.jpg", "category": "main",
                 "name": "主图_a.jpg", "product": {"site": "taobao", "id": "100"}},
                {"id": "hero-two", "url": "https://img.alicdn.com/b.jpg", "category": "main",
                 "name": "主图_b.jpg", "product": {"site": "taobao", "id": "200"}},
                {"id": "logo", "url": "https://img.alicdn.com/logo.png", "name": "logo.png"}
            ]
        })
    }

    #[test]
    fn individual_and_category_downloads_keep_each_search_cards_product_identity() {
        let mut view = View::default();
        view.set_captures(json!({"captures": [listing()]})).unwrap();
        let initial = view.render(json!({"surface": "gallery"})).unwrap();
        assert!(view.state.selected.is_empty());
        assert!(initial["html"].as_str().unwrap().contains("下载主图"));
        let single = view.render(json!({"surface":"gallery","action":{"name":"download-asset","value":"5:hero-two"}})).unwrap();
        assert!(single.get("html").is_none());
        assert_eq!(single["effect"]["assets"].as_array().unwrap().len(), 1);
        assert_eq!(single["effect"]["assets"][0]["product"]["id"], "200");
        let category = view.render(json!({"surface":"gallery","action":{"name":"zip-category","value":"main"}})).unwrap();
        assert_eq!(category["effect"]["mode"], "zip");
        assert_eq!(category["effect"]["assets"].as_array().unwrap().len(), 2);
        assert_eq!(category["effect"]["assets"][0]["product"]["id"], "100");
        assert_eq!(category["effect"]["assets"][1]["product"]["id"], "200");
    }

    #[test]
    fn selecting_and_switching_tabs_keeps_distinct_asset_ids() {
        let mut detail = listing();
        detail["tab_id"] = json!(8);
        detail["page_url"] = json!("https://item.taobao.com/item.htm?id=100");
        detail["assets"].as_array_mut().unwrap().truncate(1);
        let mut view = View::default();
        view.set_captures(json!({"captures":[listing(), detail]})).unwrap();
        view.render(json!({"surface":"gallery"})).unwrap();
        assert_eq!(view.state.selected.iter().collect::<Vec<_>>(), ["8:hero"]);
        let update = view.select(SelectionCommand::Asset(Some(0)), Some(true));
        assert_eq!(update.changes, [(0, true)]);
        assert_eq!((update.count, update.percent), (1, 33));
        assert!(update.resizable && !update.all && !update.groups.into_iter().any(|selected| selected));
        view.render(json!({"surface":"gallery","action":{"name":"activate-tab","value":"5"}})).unwrap();
        let batch = view.render(json!({"surface":"gallery","action":{"name":"download-selected"}})).unwrap();
        assert_eq!(view.state.selected.iter().collect::<Vec<_>>(), ["5:hero", "8:hero"]);
        assert_eq!(batch["effect"]["assets"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn shortcut_changes_are_unique_and_can_be_disabled() {
        let mut view = View::default();
        let changed = view.render(json!({
            "surface":"settings",
            "action":{"name":"shortcut-scan-page","value":"KeyF"}
        })).unwrap();
        assert_eq!(changed["settings"]["shortcuts"]["scan_page"], "KeyF");
        let rejected = view.render(json!({
            "surface":"settings", "settings":changed["settings"],
            "action":{"name":"shortcut-scan-window","value":"KeyF"}
        })).unwrap();
        assert_eq!(rejected["settings"]["shortcuts"]["scan_window"], "KeyX");
        assert!(rejected["html"].as_str().unwrap().contains("已分配给另一项快捷键"));
        let disabled = view.render(json!({
            "surface":"settings","settings":changed["settings"],
            "action":{"name":"enable-shortcuts","checked":false}
        })).unwrap();
        assert_eq!(disabled["settings"]["shortcuts_enabled"], false);
    }

    #[test]
    fn a_drag_toggles_each_visible_asset_once_and_respects_the_setting() {
        let mut view = View::default();
        view.set_captures(json!({"captures":[listing()]})).unwrap();
        let filtered = view.render(json!({"surface":"gallery","action":{"name":"filter-category","value":"main"}})).unwrap();
        assert!(filtered["html"].as_str().unwrap().contains("data-box-select"));
        let toggle = || SelectionCommand::Box([0, 0, 2, usize::MAX].into());
        let update = view.select(toggle(), None);
        assert_eq!(view.state.selected.iter().collect::<Vec<_>>(), ["5:hero"]);
        assert_eq!(update.changes, [(0, true)]);
        assert_eq!((update.count, update.percent), (1, 50));
        assert!(update.resizable && !update.all && !update.groups.into_iter().any(|selected| selected));
        view.select(toggle(), None);
        assert!(view.state.selected.is_empty());
        let disabled = view.render(json!({"surface":"gallery","settings":{"drag_select":false}})).unwrap();
        view.select(toggle(), None);
        assert!(view.state.selected.is_empty());
        assert!(!disabled["html"].as_str().unwrap().contains("data-box-select"));
    }

    #[test]
    fn every_small_selection_state_agrees_with_set_membership() {
        let keys = ["5:hero", "5:hero-two", "5:logo"];
        for initial in 0u32..8 {
            for (command, checked, expected) in [
                (SelectionCommand::Asset(Some(1)), None, initial ^ 2),
                (SelectionCommand::Asset(None), Some(true), initial),
                (SelectionCommand::Category(Some(0)), Some(true), initial | 3),
                (SelectionCommand::All, Some(false), 0),
                (SelectionCommand::All, None, 7),
                (SelectionCommand::Invert, None, initial ^ 7),
                (SelectionCommand::Box([1, 1, 2, 99].into()), None, initial ^ 6),
            ] {
                let members = |bits| keys.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0)
                    .map(|(_, &key)| key.to_owned()).collect::<BTreeSet<_>>();
                let mut view = View::default();
                view.set_captures(json!({"captures":[listing()]})).unwrap();
                view.state.selected = members(initial);
                view.render(json!({"surface":"gallery"})).unwrap();
                let update = view.select(command, checked);
                assert_eq!(view.state.selected, members(expected), "from {initial:03b}");
                let mut from_changes = initial;
                for (index, on) in update.changes {
                    let bit = 1 << index;
                    assert_ne!(from_changes & bit != 0, on);
                    from_changes ^= bit;
                }
                assert_eq!(from_changes, expected);
                assert_eq!(update.all, expected == 7);
                assert_eq!(update.count, expected.count_ones());
                assert_eq!(update.percent, expected.count_ones() * 100 / 3);
            }
        }
    }

    #[test]
    fn measured_original_dimensions_are_used_for_filtering_and_downloads() {
        let mut view = View::default();
        view.set_captures(json!({"captures":[listing()]})).unwrap();
        let filtered = view.render(json!({
            "surface":"gallery", "settings":{"min_width":800},
            "size_updates":[{"key":"5:hero","width":1440,"height":1440}]
        })).unwrap();
        assert_eq!(filtered["size_probes"], json!(["5:hero-two", "5:logo"]));
        assert!(filtered["html"].as_str().unwrap().contains("1440×1440"));
        let download = view.render(json!({
            "surface":"gallery", "settings":{"min_width":800},
            "action":{"name":"download-asset","value":"5:hero"}
        })).unwrap();
        assert_eq!(download["effect"]["assets"][0]["width"], 1440);
    }

    #[test]
    fn successive_search_terms_can_keep_the_mounted_results() {
        let mut view = View::default();
        view.set_captures(json!({"captures":[listing()]})).unwrap();
        view.render(json!({"surface":"gallery"})).unwrap();
        let mut search = json!({"surface":"gallery","allow_same_results":true,
            "action":{"name":"filter-query","value":"10"}});
        let first = view.render(search.clone()).unwrap();
        assert!(first["html"].as_str().unwrap().contains("data-asset-id=\"5:hero\""));
        search["action"]["value"] = json!("100");
        let unchanged = view.render(search.clone()).unwrap();
        assert!(unchanged.get("html").is_none());
        assert_eq!(view.state.query, "100");
        search["action"]["value"] = json!("200");
        let changed = view.render(search).unwrap();
        assert!(changed["html"].as_str().unwrap().contains("data-asset-id=\"5:hero-two\""));
    }
}
