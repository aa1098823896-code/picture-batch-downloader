use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Product {
    pub site: String,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Main,
    Sku,
    Detail,
    Video,
    #[default]
    Other,
}

impl Category {
    pub fn key(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Sku => "sku",
            Self::Detail => "detail",
            Self::Video => "video",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Main => "主图",
            Self::Sku => "SKU",
            Self::Detail => "详情",
            Self::Video => "视频",
            Self::Other => "其他",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Image,
    Gif,
    Video,
}

impl MediaKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Gif => "gif",
            Self::Video => "video",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asset {
    pub id: String,
    pub url: String,
    pub source_url: String,
    pub category: Category,
    pub kind: MediaKind,
    pub product: Option<Product>,
    pub name: String,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub preview: Option<String>,
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_title: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    pub tab_id: i64,
    pub window_id: i64,
    pub page_url: String,
    pub title: String,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShortcutCommand {
    ScanPage,
    ScanWindow,
    OpenPanel,
}

impl ShortcutCommand {
    pub const ALL: [Self; 3] = [Self::ScanPage, Self::ScanWindow, Self::OpenPanel];

    fn persisted_key(self) -> &'static str {
        match self {
            Self::ScanPage => "scan_page",
            Self::ScanWindow => "scan_window",
            Self::OpenPanel => "open_panel",
        }
    }

    fn legacy_key(self) -> &'static str {
        match self {
            Self::ScanPage => "nowPage",
            Self::ScanWindow => "allPage",
            Self::OpenPanel => "sidepanel",
        }
    }

    fn default_code(self) -> &'static str {
        match self {
            Self::ScanPage => "KeyZ",
            Self::ScanWindow => "KeyX",
            Self::OpenPanel => "KeyP",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Shortcuts {
    scan_page: Option<String>,
    scan_window: Option<String>,
    open_panel: Option<String>,
}

fn shortcut_code(value: &str) -> Option<String> {
    let value = value.strip_prefix("Key").unwrap_or(value);
    let [letter] = value.as_bytes() else { return None };
    letter.is_ascii_alphabetic().then(|| format!("Key{}", char::from(letter.to_ascii_uppercase())))
}

impl Shortcuts {
    pub fn code(&self, command: ShortcutCommand) -> Option<&str> {
        match command {
            ShortcutCommand::ScanPage => self.scan_page.as_deref(),
            ShortcutCommand::ScanWindow => self.scan_window.as_deref(),
            ShortcutCommand::OpenPanel => self.open_panel.as_deref(),
        }
    }

    fn set(&mut self, command: ShortcutCommand, code: Option<String>) {
        match command {
            ShortcutCommand::ScanPage => self.scan_page = code,
            ShortcutCommand::ScanWindow => self.scan_window = code,
            ShortcutCommand::OpenPanel => self.open_panel = code,
        }
    }

    pub fn available_for(&self, command: ShortcutCommand, code: &str) -> bool {
        ShortcutCommand::ALL.into_iter().all(|other| other == command || self.code(other) != Some(code))
    }

    pub fn change(&mut self, command: ShortcutCommand, value: &str) -> Result<(), &'static str> {
        if value.is_empty() {
            self.set(command, None);
            return Ok(());
        }
        let code = shortcut_code(value).ok_or("快捷键只能使用 A 到 Z 的字母。")?;
        if !self.available_for(command, &code) {
            return Err("这个字母已分配给另一项快捷键。");
        }
        self.set(command, Some(code));
        Ok(())
    }

    fn import(preferences: impl Fn(ShortcutCommand) -> Option<Option<String>>) -> Self {
        let mut shortcuts = Self::default();
        let entries = ShortcutCommand::ALL.map(|command| (command, preferences(command)));
        for (command, code) in &entries {
            if let Some(Some(code)) = code {
                let _ = shortcuts.change(*command, code);
            }
        }
        for (command, code) in &entries {
            if code.is_none() {
                let _ = shortcuts.change(*command, command.default_code());
            }
        }
        shortcuts
    }
}

impl<'de> Deserialize<'de> for Shortcuts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let values = Value::deserialize(deserializer)?;
        Ok(Self::import(|command| {
            values.get(command.persisted_key()).map(|value| value.as_str().and_then(shortcut_code))
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub competitor_naming: bool,
    pub dark: bool,
    pub min_width: u32,
    pub min_height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub auto_select: bool,
    pub rename_template: String,
    pub target_width: u32,
    pub target_height: u32,
    pub output: String,
    pub group: bool,
    pub format_rules: BTreeMap<String, String>,
    pub save_folder: String,
    pub shortcuts_enabled: bool,
    pub shortcuts: Shortcuts,
    pub drag_select: bool,
    pub drag_download: bool,
    pub cross_tab_dedupe: bool,
    pub page_hover_tools: bool,
    pub page_extract_button: bool,
    pub exclude_images: bool,
    pub image_exclusions: String,
    pub preview_size: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            competitor_naming: true,
            dark: false,
            min_width: 0,
            min_height: 0,
            max_width: 0,
            max_height: 0,
            auto_select: true,
            rename_template: String::new(),
            target_width: 0,
            target_height: 0,
            output: String::new(),
            group: true,
            format_rules: BTreeMap::new(),
            save_folder: String::new(),
            shortcuts_enabled: true,
            shortcuts: Shortcuts::import(|_| None),
            drag_select: true,
            drag_download: true,
            cross_tab_dedupe: true,
            page_hover_tools: false,
            page_extract_button: false,
            exclude_images: false,
            image_exclusions: String::new(),
            preview_size: String::new(),
        }
    }
}

fn legacy_boolean(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_str() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    })
}

pub fn migrate_settings(request: &Value) -> Settings {
    let old = &request["old"];
    let minimum = |key: &str| old[key].get(0).and_then(Value::as_u64).unwrap_or(0).min(99_998) as u32;
    let maximum = |key: &str| old[key].get(1).and_then(Value::as_u64)
        .filter(|&limit| limit < 99_999).unwrap_or(0) as u32;
    let rename_template = if old["enableRename"].as_bool() == Some(true) {
        old["imgRule"].as_str().unwrap_or_default().chars().take(160).collect()
    } else {
        String::new()
    };
    let format_rules = if old["format_conversion"].as_bool() == Some(true) {
        old["format_conversion_rule"].as_array().into_iter().flatten()
            .filter_map(|row| {
                let from = row["message1"].as_str()?.to_ascii_lowercase();
                let from = if from == "jpeg" { "jpg".to_owned() } else { from };
                let to = row["message2"].as_str()?.to_ascii_lowercase();
                (matches!(to.as_str(), "jpeg" | "jpg" | "png" | "webp") && from != to).then_some((from, to))
            }).collect()
    } else {
        BTreeMap::new()
    };
    let directory = &old["saveDir"];
    let save_folder = match directory["dirType"].as_str() {
        Some("useDocTitle") => "{title}".into(),
        Some("fixedDir" | "useFixedDir" | "useFixedName") => directory["fixedDir"].as_str().unwrap_or_default().chars().take(120).collect(),
        _ => String::new(),
    };
    let shortcuts_enabled = [&old["enableHotKey"], &request["shortcuts_enabled"]]
        .into_iter().find_map(legacy_boolean).unwrap_or(true);
    let hotkeys = old["HotKey"].as_array().or_else(|| request["hotkeys"].as_array());
    let shortcuts = Shortcuts::import(|command| {
        hotkeys?.iter()
            .find(|row| row["id"].as_str() == Some(command.legacy_key()))
            .map(|row| row["imgHotKey"].as_str().and_then(shortcut_code)
                .or_else(|| row["HotKeyName"].as_str().and_then(shortcut_code)))
    });
    let image_exclusions = old["filterPicArray"].as_array().into_iter().flatten().take(7)
        .filter_map(|row| {
            let pattern = row["expression"].as_str()?.trim();
            let site = row["domain"].as_str().filter(|site| !site.trim().is_empty()).unwrap_or("*").trim();
            (!pattern.is_empty()).then(|| format!("{site} {pattern}"))
        }).collect::<Vec<_>>().join("\n");
    Settings {
        dark: request["dark"].as_bool().unwrap_or(false),
        min_width: minimum("picMaxwidth"),
        min_height: minimum("picMaxheight"),
        max_width: maximum("picMaxwidth"),
        max_height: maximum("picMaxheight"),
        rename_template,
        format_rules,
        save_folder,
        shortcuts_enabled,
        shortcuts,
        drag_select: legacy_boolean(&old["dragSelect"]).unwrap_or(true),
        drag_download: legacy_boolean(&old["Dragdownload"]).unwrap_or(true),
        cross_tab_dedupe: legacy_boolean(&old["crossTabDedupe"]).unwrap_or(true),
        page_hover_tools: legacy_boolean(&old["ContentPicEdit"]["checked"]).unwrap_or(false),
        exclude_images: legacy_boolean(&old["filterPic"]).unwrap_or(false),
        image_exclusions,
        preview_size: match old["gridLayout"].as_u64() {
            Some(1..=4) => "large".into(),
            Some(6..=20) => "compact".into(),
            _ => String::new(),
        },
        ..Settings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn imports_existing_theme_and_save_preferences() {
        let settings = migrate_settings(&json!({
            "dark":true,
            "old":{"enableRename":true,"imgRule":"{NAME}.{EXT}",
                   "picMaxwidth":[300,99999],"picMaxheight":[400,99999],
                   "saveDir":{"dirType":"useDocTitle"},
                   "format_conversion":true,"format_conversion_rule":[{"message1":"WEBP","message2":"JPEG"}]}
        }));
        assert!(settings.dark);
        assert_eq!((settings.min_width, settings.min_height), (300,400));
        assert_eq!(settings.rename_template,"{NAME}.{EXT}");
        assert_eq!(settings.format_rules.get("webp").map(String::as_str), Some("jpeg"));
        assert_eq!(settings.save_folder,"{title}");
    }

    #[test]
    fn imports_custom_and_disabled_legacy_shortcuts() {
        let migrated = migrate_settings(&json!({
            "old":{"enableHotKey":false,"dragSelect":false,"HotKey":[
                {"id":"nowPage","imgHotKey":"KeyF","HotKeyName":"G"},
                {"id":"allPage","imgHotKey":"KeyJ"},
                {"id":"sidepanel","HotKeyName":"m"},
                {"id":"unknown","imgHotKey":"KeyZ"}
            ]}
        }));
        assert!(!migrated.shortcuts_enabled);
        assert!(!migrated.drag_select);
        assert_eq!(serde_json::to_value(&migrated.shortcuts).unwrap(),
            json!({"scan_page":"KeyF","scan_window":"KeyJ","open_panel":"KeyM"}));
    }

    #[test]
    fn imports_explicit_keys_before_defaults_and_drops_ambiguous_or_invalid_bindings() {
        let migrated = migrate_settings(&json!({
            "shortcuts_enabled":"false",
            "hotkeys":[{"id":"allPage","imgHotKey":"KeyZ"}]
        }));
        assert!(!migrated.shortcuts_enabled);
        assert_eq!(serde_json::to_value(&migrated.shortcuts).unwrap(),
            json!({"scan_page":null,"scan_window":"KeyZ","open_panel":"KeyP"}));

        let mut loaded: Shortcuts = serde_json::from_value(json!({
            "scan_page":"KeyQ","scan_window":"KeyQ","open_panel":"F12",
        })).unwrap();
        assert_eq!(loaded.code(ShortcutCommand::ScanPage), Some("KeyQ"));
        assert_eq!(loaded.code(ShortcutCommand::ScanWindow), None);
        assert_eq!(loaded.code(ShortcutCommand::OpenPanel), None);
        assert!(loaded.change(ShortcutCommand::OpenPanel, "KeyQ").is_err());
        assert!(loaded.change(ShortcutCommand::OpenPanel, "Digit2").is_err());
        loaded.change(ShortcutCommand::OpenPanel, "n").unwrap();
        assert_eq!(loaded.code(ShortcutCommand::OpenPanel), Some("KeyN"));
    }
}
