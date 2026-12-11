use super::{
    Asset, Frame, MAX_ASSETS_PER_TAB, MediaKind, Observation, Url, Value, is_x,
    make_candidate,
};
use crate::{model::Product, site_rules::SiteRule};
use std::collections::{HashMap, HashSet};

const MAX_RESPONSE_NODES: usize = 80_000;

fn post_id(url: &Url) -> Option<&str> {
    if !is_x(url) {
        return None;
    }
    let mut segments = url.path_segments()?;
    while let Some(segment) = segments.next() {
        if segment == "status" {
            let id = segments.next()?;
            return (!id.is_empty() && id.len() <= 25 && id.bytes().all(|byte| byte.is_ascii_digit()))
                .then_some(id);
        }
    }
    None
}

fn public_url(raw: &str, page: &Url) -> Option<Url> {
    let url = page.join(raw).ok()?;
    (url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none())
        .then_some(url)
}

fn media_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn photo_url(raw: &str, page: &Url) -> Option<Url> {
    let mut url = public_url(raw, page)?;
    if url.host_str() != Some("pbs.twimg.com") {
        return None;
    }
    let name = url.path().strip_prefix("/media/")?.split(':').next()?;
    let (id, default_format) = name.split_once('.').unwrap_or((name, "jpg"));
    if !media_id(id) {
        return None;
    }
    let format = url.query_pairs().find(|(key, _)| key == "format")
        .map_or_else(|| default_format.to_ascii_lowercase(), |(_, value)| value.to_ascii_lowercase());
    if !matches!(format.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif") {
        return None;
    }
    url.set_path(&format!("/media/{id}"));
    url.set_fragment(None);
    url.query_pairs_mut().clear().append_pair("format", &format).append_pair("name", "orig");
    Some(url)
}

fn video_group(url: &Url) -> Option<String> {
    if url.host_str() != Some("video.twimg.com") {
        return None;
    }
    let mut segments = url.path_segments()?;
    let family = segments.next()?;
    let id = match family {
        "tweet_video" => segments.next()?.split('.').next()?,
        "ext_tw_video" | "amplify_video" => segments.next()?,
        _ => return None,
    };
    media_id(id).then(|| format!("{family}/{id}"))
}

fn resolution(url: &Url) -> u64 {
    url.path_segments()
        .into_iter()
        .flatten()
        .find_map(|part| {
            let (width, height) = part.split_once('x')?;
            let width = width.parse::<u64>().ok()?.min(10_000);
            let height = height.parse::<u64>().ok()?.min(10_000);
            Some(width * height)
        })
        .unwrap_or_default()
}

#[derive(Default)]
struct Media<'a> {
    assets: Vec<Asset>,
    photos: HashSet<String>,
    videos: HashMap<String, (usize, (u64, u64))>,
    visible_videos: HashSet<String>,
    site_rule: Option<(&'a SiteRule, Option<&'a Product>)>,
}

impl Media<'_> {
    fn add_photo(&mut self, mut observation: Observation, url: Url, page: &Url) {
        if self.assets.len() >= MAX_ASSETS_PER_TAB || !self.photos.insert(url.path().to_owned()) {
            return;
        }
        observation.tag = "img".into();
        observation.candidates = vec![url.into()];
        if let Some(candidate) = make_candidate(observation, page, None, false, self.site_rule) {
            self.assets.push(candidate.asset);
        }
    }

    fn add_video(&mut self, mut observation: Observation, mut url: Url, flag_gif: bool, bitrate: u64, page: &Url) {
        let Some(group) = video_group(&url) else { return };
        self.visible_videos.insert(group.clone());
        if !url.path().ends_with(".mp4") {
            return;
        }
        let rank = (bitrate, resolution(&url));
        let previous = self.videos.get(&group).copied();
        let animated = flag_gif || group.starts_with("tweet_video/");
        url.set_fragment(None);
        observation.tag = "video".into();
        observation.candidates = vec![url.into()];
        if let Some((position, old_rank)) = previous {
            let old = &mut self.assets[position];
            if old_rank >= rank {
                if animated {
                    old.kind = MediaKind::Gif;
                }
                if old.preview.is_none() {
                    old.preview = public_url(&observation.poster, page)
                        .filter(|url| url.host_str() == Some("pbs.twimg.com"))
                        .map(String::from);
                }
                return;
            }
        } else if self.assets.len() >= MAX_ASSETS_PER_TAB {
            return;
        }
        if let Some(mut item) = make_candidate(observation, page, None, false, None).map(|candidate| candidate.asset) {
            if animated {
                item.kind = MediaKind::Gif;
            }
            if let Some((position, _)) = previous {
                let old = &mut self.assets[position];
                if old.kind == MediaKind::Gif {
                    item.kind = MediaKind::Gif;
                }
                if item.preview.is_none() {
                    item.preview = old.preview.take();
                }
                self.assets[position] = item;
                self.videos.insert(group, (position, rank));
            } else {
                self.videos.insert(group, (self.assets.len(), rank));
                self.assets.push(item);
            }
        }
    }

    fn add_post_entry(&mut self, node: &Value, page: &Url) {
        let photo = node.get("media_url_https").or_else(|| node.get("media_url")).and_then(Value::as_str);
        match node.get("type").and_then(Value::as_str) {
            Some("photo") => {
                if let Some(url) = photo.and_then(|raw| photo_url(raw, page)) {
                    let width = node.pointer("/original_info/width").and_then(Value::as_u64).unwrap_or(0).min(65_535) as u32;
                    let height = node.pointer("/original_info/height").and_then(Value::as_u64).unwrap_or(0).min(65_535) as u32;
                    let measured_url = super::normalize(url.as_str(), page).unwrap_or_default();
                    self.add_photo(Observation { width, height, measured_url, ..Observation::default() }, url, page);
                }
            }
            Some(kind @ ("video" | "animated_gif")) => {
                let variants = node.pointer("/video_info/variants").or_else(|| node.get("variants"))
                    .and_then(Value::as_array).into_iter().flatten();
                for variant in variants {
                    if variant.get("content_type").and_then(Value::as_str).is_some_and(|kind| kind != "video/mp4") {
                        continue;
                    }
                    if let Some(url) = variant.get("url").and_then(Value::as_str).and_then(|raw| public_url(raw, page)) {
                        let poster = photo.and_then(|raw| public_url(raw, page))
                            .filter(|url| url.host_str() == Some("pbs.twimg.com")).map(String::from).unwrap_or_default();
                        let bitrate = variant.get("bitrate").or_else(|| variant.get("bit_rate"))
                            .and_then(Value::as_u64).unwrap_or_default();
                        self.add_video(Observation { poster, ..Observation::default() }, url, kind == "animated_gif", bitrate, page);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_posts(value: &Value, media: &mut Media<'_>, visible: &HashSet<String>, page: &Url) {
    let mut nodes = vec![value];
    for _ in 0..MAX_RESPONSE_NODES {
        let Some(node) = nodes.pop() else { break };
        let entry = node.get("legacy").unwrap_or(node);
        let id = node.get("rest_id").or_else(|| entry.get("id_str")).and_then(Value::as_str);
        if id.is_some_and(|id| visible.contains(id)) {
            let assets = entry.pointer("/extended_entities/media").or_else(|| entry.pointer("/entities/media"))
                .and_then(Value::as_array).into_iter().flatten();
            for asset in assets {
                media.add_post_entry(asset, page);
            }
        }
        if let Some(children) = node.as_array() {
            nodes.extend(children.iter().rev().filter(|node| node.is_object() || node.is_array()));
        } else if let Some(children) = node.as_object() {
            nodes.extend(children.values().rev().filter(|node| node.is_object() || node.is_array()));
        }
    }
}

pub(super) fn collect(frame: Frame, page: &Url, rule: Option<&SiteRule>) -> Vec<Asset> {
    let mut visible: HashSet<_> = frame.x_post_links.iter().take(2_500).filter_map(|raw| {
        let url = public_url(raw, page)?;
        post_id(&url).map(str::to_owned)
    }).collect();
    visible.extend(post_id(page).map(str::to_owned));

    let product = rule.and_then(|rule| rule.product(page));
    let mut media = Media { site_rule: rule.map(|rule| (rule, product.as_ref())), ..Media::default() };
    for observed in frame.elements.into_iter().filter(|item| item.x_in_article) {
        let video = observed.candidates.iter().filter_map(|raw| public_url(raw, page))
            .filter(|url| (url.path().ends_with(".mp4") || url.path().ends_with(".m3u8")) && video_group(url).is_some())
            .max_by_key(|url| (url.path().ends_with(".mp4"), resolution(url)));
        if let Some(url) = video {
            media.add_video(observed, url, false, 0, page);
        } else if let Some(url) = observed.candidates.iter().find_map(|raw| photo_url(raw, page)) {
            media.add_photo(observed, url, page);
        }
    }
    if !visible.is_empty() {
        for data in frame.structured.iter().take(32) {
            if let Ok(value) = serde_json::from_str(data) {
                collect_posts(&value, &mut media, &visible, page);
            }
        }
    }
    for raw in frame.resources.iter().take(2_500) {
        if let Some(url) = public_url(raw, page) {
            if video_group(&url).is_some_and(|group| media.visible_videos.contains(&group)) {
                media.add_video(Observation::default(), url, false, 0, page);
            }
        }
    }
    media.assets
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_visible_posts_and_ignores_unrelated_images_and_cached_posts() {
        let page = Url::parse("https://x.com/alice/status/10").unwrap();
        let tweet = |id, url| json!({"rest_id": id, "legacy": {"extended_entities": {
            "media": [{"type":"photo", "media_url_https":url}]
        }}});
        let state = json!([
            tweet("10", "https://pbs.twimg.com/media/visible"),
            tweet("20", "https://pbs.twimg.com/media/hidden.jpg"),
            tweet("30", "https://pbs.twimg.com/media/also-visible.png:small"),
        ]);
        let frame: Frame = serde_json::from_value(json!({
            "x_post_links": ["https://x.com/claire/status/30", "https://example.test/status/20"],
            "elements": [{"x_in_article":true,"candidates":["https://pbs.twimg.com/profile_images/1/avatar.jpg"]},
                {"candidates":["https://pbs.twimg.com/media/not-in-an-article.jpg"]}],
            "structured": [state.to_string()],
        })).unwrap();
        let found: HashSet<_> = collect(frame, &page, None).into_iter().map(|asset| asset.url).collect();
        assert_eq!(found, HashSet::from([
            "https://pbs.twimg.com/media/visible?format=jpg&name=orig".to_owned(),
            "https://pbs.twimg.com/media/also-visible?format=png&name=orig".to_owned(),
        ]));
    }

    #[test]
    fn uses_only_direct_mp4_for_rendered_media_and_selects_the_best_variant() {
        let page = Url::parse("https://x.com/alice/status/10").unwrap();
        let video = |url, bitrate| json!({"url":url,"bitrate":bitrate,"content_type":"video/mp4"});
        let state = json!({"rest_id":"10", "legacy":{"extended_entities":{"media":[
            {"type":"animated_gif","video_info":{"variants":[video("https://video.twimg.com/tweet_video/a.mp4", 0)]}},
            {"type":"video","video_info":{"variants":[
                video("https://video.twimg.com/amplify_video/20/vid/320x180/low.mp4", 10),
                video("https://video.twimg.com/amplify_video/20/vid/1280x720/high.mp4", 20),
            ]}}
        ]}}});
        let frame: Frame = serde_json::from_value(json!({
            "elements":[{"x_in_article":true,"candidates":["https://video.twimg.com/ext_tw_video/10/playlist.m3u8"]}],
            "resources": [
                "https://video.twimg.com/ext_tw_video/10/vid/320x180/low.mp4",
                "https://video.twimg.com/ext_tw_video/10/vid/1280x720/high.mp4",
                "https://video.twimg.com/ext_tw_video/30/vid/1280x720/unrelated.mp4",
            ],
            "structured":[state.to_string()],
        })).unwrap();
        let found = collect(frame, &page, None);
        assert_eq!(found.len(), 3);
        assert_eq!(found.iter().filter(|asset| asset.kind == MediaKind::Gif).count(), 1);
        assert_eq!(found.iter().filter(|asset| asset.url.contains("1280x720")).count(), 2);
        assert!(found.iter().all(|asset| asset.url.ends_with(".mp4")));
    }

    #[test]
    fn retains_photo_normalization_when_a_visible_photo_matches_a_local_rule() {
        let page = Url::parse("https://x.com/demo/status/10").unwrap();
        let rule = SiteRule::parse(r#"{"origin":"https://x.com","main":"article img","id":"path","filename":"{id}.{ext}"}"#).unwrap();
        let frame: Frame = serde_json::from_value(json!({"elements":[{
            "x_in_article":true, "candidates":["https://pbs.twimg.com/media/demo.jpg:small"], "matches":["site_main"]
        }]})).unwrap();
        let found = collect(frame, &page, Some(&rule));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://pbs.twimg.com/media/demo?format=jpg&name=orig");
        assert_eq!(found[0].category, crate::model::Category::Main);
        assert_eq!(found[0].site_filename.as_deref(), Some("{id}.{ext}"));
    }
}
