use crate::model::{Asset, Category, MediaKind, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[path = "download_source.rs"]
pub(super) mod download_source;

const MAX_COMPONENT_UNITS: usize = 255;
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: u16 = u16::MAX - 1;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Files,
    Zip,
    #[serde(alias = "save-as")]
    SaveAs,
}

#[derive(Deserialize)]
struct DownloadRequest {
    assets: Vec<Asset>,
    settings: Settings,
    now_ms: i64,
    #[serde(rename = "mode")]
    _mode: Mode,
    #[serde(default)]
    title: String,
}

#[derive(Serialize)]
struct Entry {
    url: String,
    filename: String,
    source_url: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<download_source::RequestPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transform: Option<Transform>,
}

#[derive(Serialize)]
struct Transform {
    width: u32,
    height: u32,
    mime: &'static str,
}

fn beijing_timestamp(utc_ms: i64) -> Result<String, String> {
    let local_seconds = utc_ms.div_euclid(1_000) + 8 * 3_600;
    let clock = local_seconds.rem_euclid(86_400);
    // Convert days since 1970 to a proleptic Gregorian date in a March-based year.
    let days = local_seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    let year = year_of_era + 400 * era + i64::from(month <= 2);
    if !(0..=9_999).contains(&year) {
        return Err("下载时间超出范围".into());
    }
    let (hour, minute, second) = (clock / 3_600, clock / 60 % 60, clock % 60);
    Ok(format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}"))
}

fn product_id(asset: &Asset) -> Option<&str> {
    asset.product.as_ref().map(|product| product.id.as_str()).filter(|id| {
        if asset.site_filename.is_some() && asset.product.as_ref().is_some_and(|product| product.site.starts_with("local:")) {
            crate::site_rules::valid_product_id(id)
        } else {
            !id.is_empty() && id.len() <= 32 && id.bytes().all(|digit| digit.is_ascii_digit())
        }
    })
}

const MEDIA_TYPES: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"), ("png", "image/png"), ("gif", "image/gif"), ("webp", "image/webp"),
    ("avif", "image/avif"), ("apng", "image/apng"), ("svg", "image/svg+xml"), ("bmp", "image/bmp"),
    ("ico", "image/x-icon"), ("tiff", "image/tiff"), ("heic", "image/heic"), ("heif", "image/heif"),
    ("jxl", "image/jxl"), ("mp4", "video/mp4"), ("webm", "video/webm"), ("mov", "video/quicktime"),
    ("ogv", "video/ogg"),
];

fn mime_for_extension(extension: &str) -> Option<&'static str> {
    let lower = extension.to_ascii_lowercase();
    let extension = match lower.as_str() {
        "jpeg" | "jpe" => "jpg", "tif" => "tiff", "m4v" => "mp4", original => original,
    };
    MEDIA_TYPES.iter().find_map(|&(suffix, mime)| (suffix == extension).then_some(mime))
}

fn extension_for_mime(mime: &str) -> Option<&'static str> {
    let mime = match mime {
        "image/jpg" | "image/pjpeg" => "image/jpeg",
        "image/x-ms-bmp" => "image/bmp",
        "image/vnd.microsoft.icon" => "image/x-icon",
        original => original,
    };
    MEDIA_TYPES.iter().find_map(|&(suffix, kind)| (kind == mime).then_some(suffix))
}

fn known_name_parts(name: &str) -> (&str, Option<&str>) {
    if let Some((stem, extension)) = name.rsplit_once('.') {
        if !stem.is_empty() && mime_for_extension(extension).is_some() {
            return (stem, Some(extension));
        }
    }
    (name, None)
}

fn url_leaf(url: &str) -> &str {
    let Some((_, authority_and_path)) = url.split_once("://") else {
        return "";
    };
    let path = authority_and_path.split(['?', '#']).next().unwrap_or_default();
    path.rsplit_once('/').map_or("", |(_, name)| name)
}

fn transform_for(asset: &Asset, settings: &Settings, source_ext: &str) -> Option<Transform> {
    if !matches!(asset.kind, MediaKind::Image) {
        return None;
    }
    let output = if settings.output.is_empty() {
        let extension = source_ext.to_ascii_lowercase();
        settings.format_rules.get(&extension)
            .or_else(|| (extension == "jpg").then(|| settings.format_rules.get("jpeg")).flatten())
            .map_or("", String::as_str)
    } else {
        settings.output.trim()
    }.to_ascii_lowercase();
    let chosen_mime = match output.as_str() {
        "png" | "image/png" => Some("image/png"),
        "jpg" | "jpeg" | "image/jpg" | "image/jpeg" => Some("image/jpeg"),
        "webp" | "image/webp" => Some("image/webp"),
        _ => None,
    };
    if chosen_mime.is_none() && settings.target_width == 0 && settings.target_height == 0 {
        return None;
    }
    let fallback_mime = match mime_for_extension(source_ext) {
        Some(mime @ ("image/png" | "image/jpeg" | "image/webp")) => mime,
        _ => "image/png",
    };
    Some(Transform {
        width: settings.target_width,
        height: settings.target_height,
        mime: chosen_mime.unwrap_or(fallback_mime),
    })
}

pub(super) fn is_forbidden(ch: char) -> bool {
    ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

pub(super) fn reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| matches!(
                suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            ))
}

fn trim_component(s: &str) -> &str {
    s.trim().trim_end_matches([' ', '.'])
}

fn safe_stem(name: &str, fallback: &str) -> String {
    let cleaned = name
        .chars()
        .map(|ch| if is_forbidden(ch) { '_' } else { ch })
        .collect::<String>();
    let cleaned = trim_component(&cleaned);
    if cleaned.is_empty() {
        return fallback.to_owned();
    }
    if reserved_device(cleaned) { format!("_{cleaned}") } else { cleaned.to_owned() }
}

fn clip_utf16(value: &str, maximum: usize) -> &str {
    let mut used = 0;
    for (offset, ch) in value.char_indices() {
        used += ch.len_utf16();
        if used > maximum {
            return &value[..offset];
        }
    }
    value
}

fn download_folder(template: &str, title: &str) -> String {
    let title = safe_stem(title, "图片批量下载");
    let mut folder = String::new();
    let mut remaining = 85;
    for part in template.split(['/', '\\']).map(str::trim)
        .filter(|part| !matches!(*part, "" | "." | ".."))
    {
        if remaining < 2 { break; }
        let rendered = part.replace("{title}", &title);
        let segment = safe_stem(clip_utf16(&rendered, remaining - 1), "图片批量下载");
        let units = segment.encode_utf16().count() + 1;
        if units > remaining { break; }
        folder.push_str(&segment);
        folder.push('/');
        remaining -= units;
    }
    folder
}

fn assemble_name(stem: &str, tag: &str, duplicate: &str, extension: &str) -> String {
    let remainder = MAX_COMPONENT_UNITS - tag.len() - duplicate.len() - extension.len() - 1;
    let clipped = trim_component(clip_utf16(stem, remainder));
    let chosen = if clipped.is_empty() { "文件" } else { clipped };
    if reserved_device(chosen) {
        let fits = trim_component(clip_utf16(chosen, remainder - 1));
        format!("_{fits}{tag}{duplicate}.{extension}")
    } else {
        format!("{chosen}{tag}{duplicate}.{extension}")
    }
}

fn asset_base(asset: &Asset, ordinal: usize) -> String {
    if !asset.name.trim().is_empty() {
        return asset.name.trim().to_owned();
    }
    match &asset.category {
        Category::Other => url_leaf(&asset.url).to_owned(),
        Category::Sku if !asset.label.trim().is_empty() => {
            format!("SKU_{ordinal:02}_{}", asset.label.trim())
        }
        category => format!("{}_{ordinal:02}", category.label()),
    }
}

fn rename(template: &str, values: &[(&str, &str)], index: usize) -> String {
    let mut rendered = String::new();
    let mut remaining = template;
    while let Some(open) = remaining.find('{') {
        let after = &remaining[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        rendered.push_str(&remaining[..open]);
        let raw_key = &after[..close];
        let key = match raw_key {
            "PAGETITLE" => "title".to_owned(),
            "NO" => "index".to_owned(),
            _ => raw_key.to_ascii_lowercase(),
        };
        if let Some((_, value)) = values.iter().find(|(candidate, _)| *candidate == key) {
            rendered.push_str(value);
        } else if let Some(pattern) = raw_key.strip_prefix("NO")
            && !pattern.is_empty() && pattern.len() <= 8 && pattern.bytes().all(|byte| byte.is_ascii_digit())
        {
            rendered.push_str(&format!("{index:0width$}", width = pattern.len()));
        } else {
            rendered.push_str(&remaining[open..open + close + 2]);
        }
        remaining = &after[close + 1..];
    }
    rendered.push_str(remaining);
    rendered
}

pub fn plan(input: Value) -> Result<Value, String> {
    let request: DownloadRequest = serde_json::from_value(input)
        .map_err(|error| format!("下载参数无效：{error}"))?;
    let timestamp = beijing_timestamp(request.now_ms)?;
    let folder = download_folder(&request.settings.save_folder, &request.title);
    let mut entries = Vec::with_capacity(request.assets.len());
    let mut sequence = HashMap::new();
    let mut used_names = HashSet::new();
    let mut duplicate_indices = HashMap::new();
    for (index, asset) in request.assets.into_iter().enumerate() {
        let group = asset.category.label();
        let ordinal = sequence.entry((asset.source_url.clone(), group)).or_insert(0usize);
        *ordinal += 1;
        let base = asset_base(&asset, *ordinal);
        let (original_stem, original_ext) = known_name_parts(&base);
        let (_, url_ext) = known_name_parts(url_leaf(&asset.url));
        let mime = asset.mime.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let mime_ext = extension_for_mime(&mime);
        let source_ext = original_ext
            .filter(|extension| {
                mime_ext.is_none() || mime_for_extension(extension) == mime_ext.and_then(mime_for_extension)
            })
            .or(mime_ext)
            .or(url_ext)
            .unwrap_or(match asset.kind {
                MediaKind::Image => "jpg",
                MediaKind::Gif => "gif",
                MediaKind::Video => "mp4",
            });
        let transform = transform_for(&asset, &request.settings, source_ext);
        let extension = transform.as_ref().and_then(|target| extension_for_mime(target.mime))
            .unwrap_or(source_ext);
        let id = product_id(&asset).unwrap_or_default();
        let site_template = asset.site_filename.as_deref().filter(|pattern| !pattern.is_empty());
        let should_tag = site_template.is_none() && request.settings.competitor_naming
            && !id.is_empty()
            && !matches!(asset.kind, MediaKind::Video);
        let search_main = asset.category == Category::Main
            && url::Url::parse(&asset.source_url).is_ok_and(|page| crate::scan::is_shop_search(&page));
        let index_value = format!("{:02}", index + 1);
        let template = site_template.unwrap_or_else(|| request.settings.rename_template.trim());
        let stem = if template.is_empty() && should_tag && search_main {
            let title = asset.label.trim();
            if title.is_empty() {
                format!("主图_{ordinal:02}")
            } else {
                safe_stem(&format!("主图_{title}"), group)
            }
        } else if template.is_empty() {
            safe_stem(original_stem, group)
        } else {
            let title = asset.site_title.as_deref().unwrap_or(&request.title);
            let rendered = rename(template, &[
                ("name", original_stem), ("index", &index_value), ("category", group),
                ("title", title), ("id", id), ("ext", extension), ("date", &timestamp), ("label", &asset.label),
            ], index + 1);
            let without_extension = rendered
                .rsplit_once('.')
                .filter(|(_, ext)| ext.eq_ignore_ascii_case(extension))
                .map_or(rendered.as_str(), |(stem, _)| stem);
            safe_stem(without_extension, group)
        };
        let tag = if should_tag {
            format!("_{id}_{timestamp}")
        } else {
            String::new()
        };
        let path = |duplicate: &str| {
            let leaf = assemble_name(&stem, &tag, duplicate, extension);
            if request.settings.group { format!("{folder}{group}/{leaf}") }
            else { format!("{folder}{leaf}") }
        };
        let preferred = path("");
        let key = preferred.to_lowercase();
        let filename = if used_names.insert(key.clone()) {
            preferred
        } else {
            let next = duplicate_indices.entry(key).or_insert(2usize);
            loop {
                let candidate = path(&format!("_{next:02}"));
                *next += 1;
                if used_names.insert(candidate.to_lowercase()) {
                    break candidate;
                }
            }
        };
        let kind = asset.kind.key();
        let request = download_source::for_urls(&asset.source_url, &asset.url);
        entries.push(Entry {
            url: asset.url, filename, source_url: asset.source_url, kind, request, transform,
        });
    }
    let archive_name = assemble_name(&safe_stem(&request.title, "图片批量下载"), "", "", "zip");
    Ok(serde_json::json!({ "entries": entries, "archive_name": archive_name }))
}

pub struct Archive {
    offset: usize,
    central_directory: Vec<u8>,
    entries: u16,
    names: HashSet<String>,
}

const ZIP_UTF8: u16 = 0x0800;
const ZIP_DATE: u16 = 0x0021; // 1980-01-01 is the first DOS date in ZIP.

fn zip_words(destination: &mut Vec<u8>, values: impl IntoIterator<Item = u16>) {
    destination.extend(values.into_iter().flat_map(u16::to_le_bytes));
}

fn zip_dwords(destination: &mut Vec<u8>, values: impl IntoIterator<Item = u32>) {
    destination.extend(values.into_iter().flat_map(u32::to_le_bytes));
}

fn zip_member_fields(destination: &mut Vec<u8>, crc: u32, size: u32) {
    zip_words(destination, [20, ZIP_UTF8, 0, 0, ZIP_DATE]);
    zip_dwords(destination, [crc, size, size]);
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

pub struct Crc32(u32);

impl Crc32 {
    pub fn new() -> Self { Self(!0) }

    pub fn update(&mut self, data: &[u8]) {
        const TABLE: [u32; 256] = crc_table();
        self.0 = data.iter().fold(self.0, |crc, byte| TABLE[(crc as u8 ^ byte) as usize] ^ (crc >> 8));
    }

    pub fn finish(self) -> u32 { !self.0 }
}

fn valid_zip_path(name: &str) -> bool {
    name.split('/').all(|part| {
        !part.is_empty()
            && part == trim_component(part)
            && part.encode_utf16().count() <= MAX_COMPONENT_UNITS
            && !part.chars().any(is_forbidden)
            && !reserved_device(part)
    })
}

impl Archive {
    pub fn new() -> Self {
        Self { offset: 0, central_directory: Vec::new(), entries: 0, names: HashSet::new() }
    }

    pub fn member_header(&mut self, name: &str, length: usize, crc: u32) -> Result<Vec<u8>, String> {
        let name_len = u16::try_from(name.len()).map_err(|_| "ZIP 文件名过长".to_owned())?;
        if !valid_zip_path(name) {
            return Err("ZIP 文件名无效".into());
        }
        if self.entries == MAX_ARCHIVE_ENTRIES {
            return Err("ZIP 文件数量超过上限".into());
        }
        let key = name.to_lowercase();
        if self.names.contains(&key) {
            return Err(format!("ZIP 中有重名文件：{name}"));
        }
        let directory_growth = 46 + usize::from(name_len);
        let header_size = 30 + usize::from(name_len);
        let file_growth = header_size.checked_add(length).ok_or("ZIP 大小超过上限")?;
        let overhead = self.offset + self.central_directory.len() + directory_growth + 22;
        if file_growth > MAX_ARCHIVE_BYTES.saturating_sub(overhead) {
            return Err("ZIP 文件超过 256 MiB，请分批下载".into());
        }
        self.central_directory.try_reserve(directory_growth)
            .map_err(|_| "ZIP 内存不足".to_owned())?;
        let size = length as u32;

        let mut header = Vec::with_capacity(header_size);
        zip_dwords(&mut header, [0x0403_4b50]);
        zip_member_fields(&mut header, crc, size);
        zip_words(&mut header, [name_len, 0]);
        header.extend(name.as_bytes());

        zip_dwords(&mut self.central_directory, [0x0201_4b50]);
        zip_words(&mut self.central_directory, [20]);
        zip_member_fields(&mut self.central_directory, crc, size);
        zip_words(&mut self.central_directory, [name_len, 0, 0, 0, 0]);
        zip_dwords(&mut self.central_directory, [0, self.offset as u32]);
        self.central_directory.extend(name.as_bytes());
        self.offset += file_growth;
        self.entries += 1;
        self.names.insert(key);
        Ok(header)
    }

    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        let directory = &mut self.central_directory;
        let size = directory.len() as u32;
        directory.try_reserve(22).map_err(|_| "ZIP 内存不足".to_owned())?;
        zip_dwords(directory, [0x0605_4b50]);
        zip_words(directory, [0, 0, self.entries, self.entries]);
        zip_dwords(directory, [size, self.offset as u32]);
        zip_words(directory, [0]);
        Ok(self.central_directory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asset(id: &str, name: &str) -> Value {
        let product = if id.is_empty() { Value::Null } else { json!({"site": "taobao", "id": id}) };
        json!({
            "id": format!("card-{id}"), "url": "https://img.example/item.jpg",
            "source_url": "https://s.taobao.com/search?id=789", "category": "main",
            "kind": "image", "product": product, "name": name, "label": "",
            "width": 100, "height": 100, "preview": null, "mime": "image/jpeg"
        })
    }

    #[test]
    fn local_filenames_use_each_source_title_in_a_multi_page_download() {
        let mut first = asset("", "cover.jpg");
        first["site_filename"] = json!("{title}_{id}.{ext}");
        first["site_title"] = json!("First catalog");
        first["product"] = json!({"site":"local:https://catalog.example.test", "id":"AB-12"});
        let mut second = first.clone();
        second["site_title"] = json!("Second catalog");
        let output = plan(request("zip", vec![first, second], true)).unwrap();
        assert_eq!(output["entries"][0]["filename"], "First catalog_AB-12.jpg");
        assert_eq!(output["entries"][1]["filename"], "Second catalog_AB-12.jpg");
    }

    fn request(mode: &str, assets: Vec<Value>, competitor_naming: bool) -> Value {
        json!({
            "assets":assets, "settings":{
                "competitor_naming":competitor_naming, "dark":false, "min_width":0, "min_height":0,
                "auto_select":true, "rename_template":"", "target_width":0, "target_height":0,
                "output":"original", "group":false
            },
            "now_ms":57_600_000, "mode":mode, "title":"搜索结果"
        })
    }

    #[test]
    fn expands_title_inside_a_relative_download_folder() {
        let mut input = request("files", vec![asset("", "封面.jpg")], false);
        input["settings"]["save_folder"] = json!("竞品收集/{title}/../CON");
        input["title"] = json!("A/B");
        let output = plan(input).unwrap();
        assert_eq!(output["entries"][0]["filename"], "竞品收集/A_B/_CON/封面.jpg");
    }

    #[test]
    fn distinct_card_products_get_their_own_ids_in_every_download_mode() {
        let mut first = asset("12345", "CDN编码.jpg");
        first["label"] = json!("官方首发 A/B");
        let second = asset("98765", "另一张CDN编码.jpg");
        let assets = vec![first, second, asset("", "角标.jpg")];
        for mode in ["files", "zip", "save_as"] {
            let entry_plan = plan(request(mode, assets.clone(), true)).unwrap();
            let names = entry_plan["entries"].as_array().unwrap().iter()
                .map(|entry| entry["filename"].as_str().unwrap()).collect::<Vec<_>>();
            assert_eq!(names, ["主图_官方首发 A_B_12345_19700102-000000.jpg", "主图_02_98765_19700102-000000.jpg", "角标.jpg"]);
        }
    }

    #[test]
    fn original_names_stay_when_competitor_tagging_is_off() {
        let assets = vec![asset("123", "Some.jpg"), asset("456", "some.JPG"), asset("", "CON.jpg")];
        let result = plan(request("files", assets, false)).unwrap();
        let names = result["entries"].as_array().unwrap();
        assert_eq!(names[0]["filename"], "Some.jpg");
        assert_eq!(names[1]["filename"], "some_02.JPG");
        assert_eq!(names[2]["filename"], "_CON.jpg");
    }

    #[test]
    fn target_format_and_size_agree_with_filename_and_keep_product_suffix() {
        let mut input = request("files", vec![asset("123", "图.jpg")], true);
        input["settings"]["output"] = json!("png");
        input["settings"]["target_width"] = json!(320);
        input["settings"]["group"] = json!(true);
        let result = plan(input).unwrap();
        let entry = &result["entries"][0];
        assert_eq!(entry["filename"], "主图/主图_01_123_19700102-000000.png");
        assert_eq!(entry["transform"], json!({"width": 320, "height": 0, "mime": "image/png"}));
    }

    #[test]
    fn sku_labels_with_slashes_preserve_the_prefix_and_cannot_make_directories() {
        let mut sku = asset("123", "SKU_03_蓝/白.jpg");
        sku["category"] = json!("sku");
        let mut input = request("zip", vec![sku], true);
        input["settings"]["group"] = json!(true);
        let result = plan(input).unwrap();
        assert_eq!(result["entries"][0]["filename"], "SKU/SKU_03_蓝_白_123_19700102-000000.jpg");
    }

    #[test]
    fn source_policy_is_independent_per_file_and_serialized_in_all_modes() {
        let mut supported = asset("", "图.jpg");
        supported["url"] = json!("https://i.pximg.net/img-original/example.jpg");
        supported["source_url"] = json!("https://www.pixiv.net/artworks/123?account=secret");
        let mut foreign = supported.clone();
        foreign["source_url"] = json!("https://example.test/articles/1");
        for mode in ["files", "zip", "save_as"] {
            let result = plan(request(mode, vec![supported.clone(), foreign.clone()], true)).unwrap();
            assert_eq!(result["entries"][0]["request"], json!({"referer": "https://www.pixiv.net/"}));
            assert!(result["entries"][1].get("request").is_none());
        }
    }

    #[test]
    fn archive_writes_utf8_and_standard_crc_and_rejects_unsafe_paths() {
        let mut archive = Archive::new();
        let mut checksum = Crc32::new();
        checksum.update(b"123");
        checksum.update(b"456789");
        for name in ["../evil.jpg", "C:/evil.jpg", "SKU/.."] {
            assert!(archive.member_header(name, 1, 0).is_err());
        }
        let mut bytes = archive.member_header("主图/蓝色.JPG", 9, checksum.finish()).unwrap();
        bytes.extend(b"123456789");
        assert!(archive.member_header("主图/蓝色.jpg", 1, 0).is_err());
        bytes.extend(archive.member_header("详情/产品图.png", 3, 0x3524_41c2).unwrap());
        bytes.extend(b"abc");
        bytes.extend(archive.finish().unwrap());
        let end = bytes.len() - 22;
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert_eq!(&bytes[6..8], &ZIP_UTF8.to_le_bytes());
        assert_eq!(&bytes[14..18], &0xcbf4_3926u32.to_le_bytes());
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        assert_eq!(&bytes[end + 8..end + 12], &[2, 0, 2, 0]);
        let directory = u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap()) as usize;
        assert_eq!(&bytes[directory..directory + 4], b"PK\x01\x02");
        assert!(bytes[directory..end].windows("主图/蓝色.JPG".len()).any(|chunk| chunk == "主图/蓝色.JPG".as_bytes()));
    }

    #[test]
    fn beijing_clock_handles_date_boundaries() {
        assert_eq!(beijing_timestamp(-28_800_001).unwrap(), "19691231-235959");
        assert_eq!(beijing_timestamp(57_599_999).unwrap(), "19700101-235959");
        assert_eq!(beijing_timestamp(951_753_600_000).unwrap(), "20000229-000000");
    }
}
