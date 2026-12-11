use serde::Serialize;
use url::Url;

#[derive(Serialize)]
pub(super) struct RequestPolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    referer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_origin: Option<bool>,
}

fn web_url(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[derive(Clone, Copy)]
enum Host {
    Exact(&'static str),
    Domain(&'static str),
}

impl Host {
    fn includes(self, actual: &str) -> bool {
        match self {
            Self::Exact(host) => actual == host,
            Self::Domain(root) => actual == root || actual.strip_suffix(root).is_some_and(|label| label.ends_with('.')),
        }
    }
}

fn extension(url: &Url) -> String {
    url.path().rsplit('/')
        .next()
        .and_then(|leaf| leaf.rsplit_once('.'))
        .map_or_else(String::new, |(_, extension)| extension.to_ascii_lowercase())
}

fn image(extension: &str) -> bool {
    matches!(extension, "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif"
        | "apng" | "bmp" | "ico" | "svg" | "tif" | "tiff")
}

fn video(extension: &str) -> bool {
    matches!(extension, "mp4" | "m4s" | "m4v" | "webm" | "mov")
}

fn account_or_api(path: &str) -> bool {
    fn reserved(path: &str) -> bool {
        path.split(['/', '\\']).any(|part| {
            ["api", "account", "auth", "graphql", "login", "oauth", "rpc", "twirp"]
                .iter().any(|name| part.eq_ignore_ascii_case(name))
        })
    }
    if !path.contains('%') {
        return reserved(path);
    }
    let mut bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    while let Some((&first, rest)) = bytes.split_first() {
        if let [b'%', hi, lo, tail @ ..] = bytes {
            if let (Some(hi), Some(lo)) = ((*hi as char).to_digit(16), (*lo as char).to_digit(16)) {
                decoded.push((hi * 16 + lo) as u8);
                bytes = tail;
                continue;
            }
        }
        decoded.push(first);
        bytes = rest;
    }
    reserved(&String::from_utf8_lossy(&decoded))
}

enum Medium { Image, Video, Bilibili(Option<u16>), Xiaohongshu, Douyin, Bisi }

impl Medium {
    fn accepts(&self, target: &Url) -> bool {
        let port = match self { Self::Bilibili(port) => *port, _ => None };
        if target.port() != port { return false; }
        let suffix = extension(target);
        match self {
            Self::Image => image(&suffix),
            Self::Video => video(&suffix),
            Self::Bilibili(_) => target.path().starts_with("/upgcxcode/") && video(&suffix),
            Self::Xiaohongshu => image(&suffix) && target.query_pairs().any(|(key, value)| key == "DMxhsP" && value == "DM"),
            Self::Douyin => video(&suffix) || target.path().contains("/video/tos/"),
            Self::Bisi => image(&suffix) && target.path().starts_with("/data/"),
        }
    }
}

use Host::{Domain, Exact};
use Medium::{Bilibili, Bisi, Douyin, Image, Video, Xiaohongshu};

const WEIBO: &[Host] = &[Domain("weibo.com"), Exact("m.weibo.cn")];
const MEDIA_ROUTES: &[(&[Host], Host, Medium)] = &[
    (&[Domain("bilibili.com")], Domain("bilivideo.com"), Bilibili(None)),
    (&[Domain("bilibili.com")], Exact("mcdn.bilivideo.cn"), Bilibili(Some(4483))),
    (&[Domain("pixiv.net")], Exact("i.pximg.net"), Image),
    (&[Domain("toomics.net")], Domain("toomics.net"), Image),
    (&[Domain("xiaohongshu.com")], Domain("xiaohongshu.com"), Xiaohongshu),
    (&[Domain("v2ph.com")], Exact("cdn.v2ph.com"), Image),
    (&[Domain("yandanshe.com")], Exact("i.yandanshe.com"), Image),
    (WEIBO, Exact("f.video.weibocdn.com"), Video),
    (WEIBO, Domain("sinaimg.cn"), Image),
    (&[Domain("douyin.com")], Domain("douyinvod.com"), Douyin),
    (&[Exact("book.pep.com.cn")], Exact("book.pep.com.cn"), Image),
    (&[Exact("bisipic.online")], Exact("bisipic.online"), Bisi),
    (&[Domain("x.yupoo.com")], Exact("photo.yupoo.com"), Image),
];

pub(crate) fn can_have_referrer_rule(target: &Url) -> bool {
    target.scheme() == "https" && target.host_str().is_some_and(|host|
        MEDIA_ROUTES.iter().any(|(_, to, _)| to.includes(host)))
}

fn public_media_pair(source: &Url, target: &Url) -> bool {
    if source.scheme() != "https" || target.scheme() != "https" || source.port().is_some()
        || account_or_api(source.path()) || account_or_api(target.path()) {
        return false;
    }
    let (source_host, target_host) = (source.host_str().unwrap_or_default(), target.host_str().unwrap_or_default());
    source_host != "manga.bilibili.com" && MEDIA_ROUTES.iter().any(|(from, to, medium)|
        to.includes(target_host) && from.iter().any(|host| host.includes(source_host)) && medium.accepts(target))
}

pub(crate) fn referrer(source: &Url, target: &Url) -> Option<String> {
    public_media_pair(source, target).then(|| format!("{}/", source.origin().ascii_serialization()))
}

pub(super) fn for_urls(source: &str, target: &str) -> Option<RequestPolicy> {
    let source = web_url(source)?;
    let target = web_url(target)?;
    if let Some(referer) = referrer(&source, &target) {
        return Some(RequestPolicy { referer: Some(referer), same_origin: None });
    }
    (source.origin() == target.origin() && !account_or_api(target.path()))
        .then_some(RequestPolicy { referer: None, same_origin: Some(true) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn referer(source: &str, target: &str) -> Option<String> {
        for_urls(source, target).and_then(|policy| policy.referer)
    }

    #[test]
    fn public_media_gets_the_actual_origin_without_page_details() {
        for (source, target, expected) in [
            ("https://www.pixiv.net/artworks/12?p=secret#preview", "https://i.pximg.net/img-original/a.jpg",
                "https://www.pixiv.net/"),
            ("https://www.bilibili.com/video/BV1test", "https://up.example.bilivideo.com/upgcxcode/1/2.m4s",
                "https://www.bilibili.com/"),
            ("https://www.bilibili.com/video/BV1test", "https://mcdn.bilivideo.cn:4483/upgcxcode/1/2.m4s",
                "https://www.bilibili.com/"),
            ("https://www.toomics.net/en/episode", "https://img.toomics.net/ep/12.webp",
                "https://www.toomics.net/"),
            ("https://www.xiaohongshu.com/explore/12", "https://img.xiaohongshu.com/notes/12.jpg?DMxhsP=DM",
                "https://www.xiaohongshu.com/"),
            ("https://www.v2ph.com/album/12", "https://cdn.v2ph.com/album/12.JPG", "https://www.v2ph.com/"),
            ("https://yandanshe.com/article/12", "https://i.yandanshe.com/12.png", "https://yandanshe.com/"),
            ("https://m.weibo.cn/detail/12", "https://wx1.sinaimg.cn/large/12.jpg", "https://m.weibo.cn/"),
            ("https://weibo.com/12", "https://f.video.weibocdn.com/12.mp4", "https://weibo.com/"),
            ("https://www.douyin.com/video/12", "https://v3.douyinvod.com/key/video/tos/cn/12",
                "https://www.douyin.com/"),
            ("https://book.pep.com.cn/book/12", "https://book.pep.com.cn/book/12/1.jpg",
                "https://book.pep.com.cn/"),
            ("https://bisipic.online/12", "https://bisipic.online/data/12.jpg", "https://bisipic.online/"),
            ("https://seller.x.yupoo.com/albums/12", "https://photo.yupoo.com/seller/key/medium.jpg",
                "https://seller.x.yupoo.com/"),
        ] {
            let result = for_urls(source, target).unwrap();
            assert_eq!(result.referer.as_deref(), Some(expected), "{source} -> {target}");
            assert_eq!(result.same_origin, None);
        }
    }

    #[test]
    fn spoofed_domains_port_changes_and_nonmedia_routes_get_no_referrer() {
        for (source, target) in [
            ("https://www.pixiv.net.attacker.example/", "https://i.pximg.net/real.jpg"),
            ("https://www.pixiv.net/", "https://i.pximg.net.attacker.example/fake.jpg"),
            ("https://www.pixiv.net/", "https://j.pximg.net/real.jpg"),
            ("https://www.pixiv.net:444/", "https://i.pximg.net/real.jpg"),
            ("https://www.pixiv.net/", "https://i.pximg.net:444/real.jpg"),
            ("http://www.pixiv.net/", "https://i.pximg.net/real.jpg"),
            ("https://www.pixiv.net/", "http://i.pximg.net/real.jpg"),
            ("https://login:password@www.pixiv.net/", "https://i.pximg.net/real.jpg"),
            ("https://www.pixiv.net/", "https://login:password@i.pximg.net/real.jpg"),
            ("https://www.pixiv.net/", "https://i.pximg.net/img/metadata.json"),
            ("https://www.pixiv.net/account/login", "https://i.pximg.net/img/a.jpg"),
            ("https://news.example/", "https://photo.yupoo.com/seller/key/a.jpg"),
            ("https://www.bilibili.com/video/BV1", "https://up.example.bilivideo.com/login/file.m4s"),
            ("https://manga.bilibili.com/detail/12", "https://manga.bilibili.com/twirp/episode"),
            ("https://www.xiaohongshu.com/explore/12", "https://img.xiaohongshu.com/notes/12.jpg?DMxhsP=wrong"),
            ("https://www.xiaohongshu.com/explore/12", "https://img.xiaohongshu.com/api/account/a.jpg?DMxhsP=DM"),
            ("https://www.xiaohongshu.com/explore/12", "https://img.xiaohongshu.com/%61pi%2Fsettings.jpg?DMxhsP=DM"),
            ("https://manhua.dmzj.com/a", "https://images.dmzj.com/chapter/a.jpg"),
            ("https://www.facebook.com/page/12", "https://www.facebook.com/assets/a.jpg"),
        ] {
            assert_eq!(referer(source, target), None, "{source} -> {target}");
        }
    }

    #[test]
    fn regular_files_may_use_browser_credentials_only_for_the_same_origin() {
        let same = for_urls("https://photos.example/albums/1", "https://photos.example/media/a.jpg").unwrap();
        assert_eq!(same.same_origin, Some(true));
        assert_eq!(same.referer, None);
        assert!(for_urls("https://photos.example/", "https://cdn.photos.example/media/a.jpg").is_none());
        assert!(for_urls("https://photos.example/", "https://photos.example:444/media/a.jpg").is_none());
        assert!(for_urls("https://manga.bilibili.com/detail/12", "https://manga.bilibili.com/twirp/episode").is_none());
    }
}
