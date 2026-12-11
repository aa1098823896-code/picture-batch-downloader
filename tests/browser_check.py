"""Load the packaged extension in an isolated Chromium-family profile."""
import argparse
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from threading import Thread
from urllib.parse import urlsplit
from zipfile import ZipFile

from PIL import Image, ImageDraw
from playwright.sync_api import expect, sync_playwright


DIRECT_ID = "100000000001"
AD_ID = "100000000002"
SEARCH_MAIN = ("fixture-a-0-item_pic", "fixture-b-0-item_pic")
SEARCH_DISPLAY = ("主图_商品 A", "主图_商品 B")
BEIJING = timezone(timedelta(hours=8))


def picture(dimensions, color, label, kind):
    image = Image.new("RGB", dimensions, color)
    ImageDraw.Draw(image).text((12, 12), label, fill="white")
    buffer = io.BytesIO()
    image.save(buffer, kind)
    return buffer.getvalue()


IMAGES = {
    "/fixture-a-0-item_pic.jpg": picture((1440, 1440), "#613f89", "A", "JPEG"),
    "/fixture-a-0-item_pic.jpg_580x580q90.jpg_.webp": picture((580, 580), "#613f89", "A", "WEBP"),
    "/fixture-b-0-item_pic.jpg": picture((800, 800), "#2e7786", "B", "JPEG"),
    "/logo.png": picture((96, 36), "#d96230", "SITE", "PNG"),
    "/ad.png": picture((42, 27), "#666666", "AD", "PNG"),
    "/sku.jpg": picture((600, 600), "#764586", "SKU", "JPEG"),
    "/description.png": picture((400, 800), "#36865a", "DETAIL", "PNG"),
    "/ordinary.png": picture((190, 160), "#6786ab", "ORDINARY", "PNG"),
}
VIDEO = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom"


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        request = urlsplit(self.path)
        if request.path in IMAGES:
            contents = IMAGES[request.path]
            mime = {"png": "image/png", "webp": "image/webp"}.get(request.path.rsplit(".", 1)[-1], "image/jpeg")
        elif request.path == "/product.mp4":
            contents, mime = VIDEO, "video/mp4"
        else:
            page = request.path
            root = f"http://127.0.0.1:{self.server.server_port}"
            if page == "/search":
                content = f"""
                <h1>淘宝搜索取图回归</h1><img alt="站标" src="{root}/logo.png">
                <a id="item_id_{DIRECT_ID}" href="https://detail.tmall.com/item.htm?id={DIRECT_ID}">
                  <img alt="商品 A" width="180" height="180" src="http://img.alicdn.com:{self.server.server_port}/{SEARCH_MAIN[0]}.jpg_580x580q90.jpg_.webp">
                  <span class="title--fixture" title="商品 A">商品 A</span></a>
                <a id="item_id_{AD_ID}" href="https://click.simba.taobao.com/cc_im?id={AD_ID}">
                  <img alt="广告标识" width="42" height="27" src="{root}/ad.png">
                  <img alt="商品 B" width="180" height="180" src="{root}/{SEARCH_MAIN[1]}.jpg">
                  <span class="title--fixture" title="商品 B">商品 B</span></a>
                <button id="site-operation" onclick="this.textContent='网页按钮仍可操作'">测试网页按钮</button>"""
            elif page == "/item.htm":
                content = f"""
                <h1>详情页取图回归</h1><img src="{root}/logo.png">
                <div class="picGallery">
                  <div class="thumbnailItem"><img src="http://img.alicdn.com:{self.server.server_port}/{SEARCH_MAIN[0]}.jpg"></div>
                  <img src="{root}/sku.jpg"><aside class="RightSideNav"><img src="{root}/logo.png"></aside>
                  <video src="{root}/product.mp4" preload="none"></video>
                </div>
                <div class="skuItem"><img src="{root}/sku.jpg"><span>蓝白</span></div>
                <div style="height:1800px"></div><div class="desc-root" style="height:600px"></div>
                <script>
                const entry = document.querySelector(".desc-root");
                document.addEventListener("scroll", () => {{
                    if (entry.getBoundingClientRect().top >= innerHeight || entry.firstElementChild) return;
                    const image = document.createElement("img");
                    image.src = "{root}/description.png";
                    entry.append(image);
                }});
                </script>"""
            elif page == "/ordinary":
                content = f'<h1>普通网页</h1><input aria-label="填写"><div style="width:190px;height:160px;background-image:url({root}/ordinary.png)"></div>'
            else:
                self.send_error(404)
                return
            contents = ('<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>取图回归</title>' + content).encode()
            mime = "text/html; charset=utf-8"
        prefix = re.fullmatch(r"bytes=0-(\d+)", self.headers.get("Range", ""))
        if prefix and request.path in IMAGES:
            last = min(int(prefix[1]), len(contents) - 1)
            self.send_response(206)
            self.send_header("Content-Range", f"bytes 0-{last}/{len(contents)}")
            contents = contents[:last + 1]
        else:
            self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Content-Length", str(len(contents)))
        self.end_headers()
        self.wfile.write(contents)


def gallery_from(context, origin, source, scope):
    popup = context.new_page()
    popup.goto(origin + "/popup.html")
    button = popup.get_by_role("button", name=scope, exact=True)
    expect(button).to_be_visible()
    source.bring_to_front()
    with context.expect_page() as opened:
        button.evaluate("(button) => button.click()")
    gallery = opened.value
    expect(gallery.locator(".gallery-results")).to_be_visible()
    return gallery


def download(gallery, selector, expected, root):
    older = gallery.evaluate("async () => (await chrome.downloads.search({})).map(item => item.id)")
    control = gallery.locator(selector)
    card = control.locator("xpath=ancestor::article[contains(@class,'asset-card')]")
    if card.count():
        card.hover()
    control.click()
    items = gallery.evaluate(
        """async ([older, expected]) => {
            const end = Date.now() + 10000;
            do {
                const items = (await chrome.downloads.search({state: 'complete'}))
                    .filter(item => !older.includes(item.id));
                if (items.length >= expected) return items;
                await new Promise(resolve => setTimeout(resolve, 50));
            } while (Date.now() < end);
            throw new Error(document.getElementById('status')?.textContent || 'Download did not complete');
        }""",
        [older, expected],
    )
    files = [Path(item["filename"]) for item in items]
    assert len(files) == expected and all(f.is_file() and f.is_relative_to(root) for f in files), files
    return files


def timestamp_range(before, after):
    while before <= after:
        yield before.strftime("%Y%m%d-%H%M%S")
        before += timedelta(seconds=1)


def source_name(leaf, stem, product_id, before, after):
    match = re.fullmatch(rf"{re.escape(stem)}_{product_id}_(\d{{8}}-\d{{6}})(?: \(\d+\))?\.jpg", leaf)
    assert match and match.group(1) in timestamp_range(before, after), leaf
    return match.group(1)


def now():
    return datetime.now(BEIJING).replace(microsecond=0)


def x_media_check(context, origin):
    endpoint = "https://x.com/i/api/graphql/test/TweetDetail"
    timeline = {
        "items": [{"rest_id": "1", "legacy": {"extended_entities": {"media": [
            {"type": "photo", "media_url_https": "https://pbs.twimg.com/media/example?format=jpg&name=small"},
            {"type": "animated_gif", "media_url_https": "https://pbs.twimg.com/media/gifPreview", "video_info": {"variants": [
                {"url": "https://video.twimg.com/tweet_video/fixture.mp4"},
            ]}},
            {"type": "video", "media_url_https": "https://pbs.twimg.com/media/videoPreview", "video_info": {"variants": [
                {"bitrate": 1000, "url": "https://video.twimg.com/ext_tw_video/1/vid/320x180/fixture.mp4"},
                {"bitrate": 4000, "url": "https://video.twimg.com/ext_tw_video/1/vid/1280x720/fixture.mp4"},
            ]}},
        ]}}}, {"rest_id": "2", "legacy": {"extended_entities": {"media": [
            {"type": "photo", "media_url_https": "https://pbs.twimg.com/media/unseen"},
        ]}}}]
    }
    html = f"""<!doctype html><title>X 视频夹具</title>
        <article>
          <a href="/fixture/status/1"><time>测试</time></a>
          <img src="https://pbs.twimg.com/profile_images/1/avatar.jpg">
          <video src="https://video.twimg.com/playlist.m3u8" preload="none"></video>
        </article>
        <script>fetch({json.dumps(endpoint)}).then(async response => {{
            await response.json(); document.body.dataset.timeline = "loaded";
        }})</script>"""
    page = context.new_page()
    address = "https://x.com/fixture/status/1"
    context.route(endpoint, lambda route: route.fulfill(json=timeline))
    page.route(address, lambda route: route.fulfill(body=html, content_type="text/html; charset=utf-8"))
    page.goto(address)
    expect(page.locator("body")).to_have_attribute("data-timeline", "loaded")
    page.wait_for_function("globalThis.__pictureDownloaderXEvidence?.().length === 1")
    gallery = gallery_from(context, origin, page, "提取当前页面")
    expect(gallery.locator(".asset-card")).to_have_count(3)
    expect(gallery.locator(".asset-card img").first).to_have_attribute("src", re.compile("name=orig"))
    inspector = gallery.get_by_role("complementary", name="资产面板")
    for kind in ("图片", "动图", "视频"):
        expect(inspector.get_by_role("listitem").filter(has_text=kind)).to_contain_text("1")
    gallery.close()
    page.close()
    context.unroute(endpoint)


def caller_check(context, worker, origin, detail, output, verifier):
    worker.evaluate(
        """async url => {
            const exact = (await chrome.tabs.query({})).find(tab => tab.url === url);
            if (!exact) throw new Error('Fixture source tab missing');
            await chrome.storage.local.set({Imagepage:{image:[exact],active:exact.id}});
        }""",
        detail.url,
    )
    legacy_gallery = context.new_page()
    legacy_gallery.goto(origin + "/imagePage.html")
    expect(legacy_gallery.locator(".asset-card")).to_have_count(4)
    expect(legacy_gallery.locator(".selection-count")).to_contain_text("已选择 4")
    archive_path = download(legacy_gallery, '.toolbar [data-action=zip-selected]', 1, output)[0]
    with ZipFile(archive_path) as archive:
        assert len(archive.namelist()) == 4
        assert all(f"_{DIRECT_ID}_" in name for name in archive.namelist() if not name.endswith(".mp4"))
        member = next(name for name in archive.namelist() if name.endswith(".mp4"))
        assert Path(member).name == "视频_01.mp4" and archive.read(member) == VIDEO
    if verifier:
        result = subprocess.run([sys.executable, str(verifier), str(archive_path),
            "--expect-main", "1", "--expect-sku", "1", "--expect-detail", "1", "--expect-video", "1"],
            capture_output=True, text=True, encoding="utf-8", check=True)
        assert json.loads(result.stdout)["matches_expected"]
    legacy_gallery.close()
    worker.evaluate("() => chrome.storage.local.remove('Imagepage')")

def shortcut_check(context, worker, origin, source, options):
    page_key = options.locator('[data-action="shortcut-scan-page"]')
    window_key = options.locator('[data-action="shortcut-scan-window"]')
    expect(page_key).to_have_value("KeyQ")
    expect(window_key).to_have_value("KeyJ")

    options.bring_to_front()
    invalid = options.evaluate("""() => chrome.runtime.sendMessage({
        type:"standalone:scan", scope:"page", open:false
    })""")
    assert not invalid["ok"] and "没有可提取" in invalid["error"], invalid

    def press_from(page, chord):
        page.bring_to_front()
        with context.expect_page(timeout=5000) as opened:
            page.keyboard.press(chord)
        opened_page = opened.value
        expect(opened_page.locator(".gallery-results")).to_be_visible()
        return opened_page

    first = press_from(source, "Alt+q")
    expect(first.get_by_role("button", name="预览 ordinary.png")).to_be_visible()
    expect(first.locator(".asset-card")).to_have_count(1)
    first.close()
    batch = press_from(source, "Alt+j")
    expect(batch.get_by_role("button", name="预览 ordinary.png")).to_be_visible()
    expect(batch.locator(".asset-card")).to_have_count(8)
    batch.close()

    page_key.select_option("KeyK")
    expect(page_key).to_have_value("KeyK")
    options.reload()
    expect(page_key).to_have_value("KeyK")
    popup = context.new_page()
    popup.goto(origin + "/popup.html")
    expect(popup.get_by_role("button", name="提取当前页面", exact=True)).to_contain_text("Alt + K")
    popup.close()

    changed = press_from(source, "Alt+k")
    expect(changed.locator(".asset-card")).to_have_count(1)
    changed.close()

    source.bring_to_front()
    editor = source.get_by_role("textbox", name="填写")
    editor.focus()
    earlier = len(context.pages)
    source.keyboard.press("Alt+k")
    source.wait_for_timeout(220)
    assert len(context.pages) == earlier
    editor.evaluate("(input) => input.blur()")

    options.get_by_role("checkbox", name="启用快捷键").uncheck()
    source.bring_to_front()
    earlier = len(context.pages)
    source.keyboard.press("Alt+k")
    source.wait_for_timeout(220)
    assert len(context.pages) == earlier
    options.get_by_role("checkbox", name="启用快捷键").check()

    supported = worker.evaluate("""() => {
        if (!chrome.sidePanel.onOpened) return false;
        globalThis.testPanelOpened = 0;
        globalThis.testPanelCall = null;
        chrome.sidePanel.onOpened.addListener(() => globalThis.testPanelOpened++);
        const open = chrome.sidePanel.open.bind(chrome.sidePanel);
        chrome.sidePanel.open = options => open(options).then(() => {
            globalThis.testPanelCall = "opened";
        }, error => {
            globalThis.testPanelCall = error.message;
            throw error;
        });
        return true;
    }""")
    source.bring_to_front()
    source.keyboard.press("Alt+p")
    if supported:
        panel = worker.evaluate("""async () => {
            const end = Date.now() + 3500;
            while (globalThis.testPanelCall === null && Date.now() < end)
                await new Promise(resolve => setTimeout(resolve, 50));
            return {opened: globalThis.testPanelOpened, call: globalThis.testPanelCall};
        }""")
        assert panel["call"] == "opened", panel
    return supported

def box_check(gallery):
    gallery.bring_to_front()
    selected = gallery.get_by_role("checkbox", name="全选", exact=True)
    selected.check()
    selected.uncheck()
    marker = gallery.locator("[data-box-select]")
    expect(marker).to_be_visible()
    card = marker.locator(".asset-section").first.locator(".asset-card").first
    position = card.bounding_box()
    assert position, "No gallery card available for box selection"
    x = int(position["x"]) + 14.5
    y = int(position["y"] + position["height"] / 3) + 0.75
    gallery.mouse.move(x, y)
    gallery.mouse.down()
    gallery.mouse.move(x + 25, y + 17, steps=4)
    gallery.mouse.up()
    expect(gallery.locator(".selection-count")).to_contain_text("已选择 1")
    gallery.mouse.click(x + 25, y + 17)
    expect(gallery.locator(".selection-count")).to_contain_text("已选择 0")
    gallery.mouse.click(x + 25, y + 17)
    expect(gallery.locator(".selection-count")).to_contain_text("已选择 1")

def gallery_tools_check(gallery, options, output):
    gallery.bring_to_front()
    card = gallery.locator(".asset-card.is-selected")
    expect(card).to_have_count(1)
    preview = card.locator('[data-action="focus-preview"]')
    original_link = card.get_by_role("link", name="打开原图", exact=True)
    source_url = original_link.get_attribute("href")
    asset_id = preview.get_attribute("data-value")
    card.hover()
    preview.click()
    expect(gallery.locator(".preview-dialog[open]")).to_be_visible()
    expect(gallery.locator(".preview-dialog[open] img")).to_have_attribute("src", source_url)
    gallery.keyboard.press("Escape")
    expect(gallery.locator(".preview-dialog[open]")).to_have_count(0)
    context = gallery.context
    card.hover()
    with context.expect_page() as opened:
        original_link.click()
    original = opened.value
    original.wait_for_url(source_url)
    original.close()
    gallery.bring_to_front()
    card.hover()
    with context.expect_page() as opened:
        card.get_by_role("button", name="编辑图片", exact=True).click()
    editor = opened.value
    expect(editor.locator("#image-preview")).to_be_visible()
    editor.close()
    gallery.bring_to_front()
    exported = download(gallery, '.toolbar [data-action="export-links"]', 1, output)[0]
    assert exported.read_text(encoding="utf-8") == source_url

    options.bring_to_front()
    options.locator('[data-action="output-format"]').select_option("png")
    options.locator('[data-action="target-width"]').fill("128")
    options.locator('[data-action="target-height"]').fill("96")
    gallery.bring_to_front()
    result = download(gallery, f'[data-action="download-asset"][data-value="{asset_id}"]', 1, output)[0]
    with Image.open(result) as image:
        assert image.size == (128, 96) and image.format == "PNG" and result.suffix == ".png"

    gallery.get_by_role("button", name="一键规范尺寸").click()
    expect(gallery.get_by_role("dialog", name="一键规范尺寸")).to_be_visible()
    gallery.get_by_role("spinbutton", name="宽度（像素）").fill("160")
    resized = download(gallery, ".resize-dialog button[type=submit]", 1, output)[0]
    with Image.open(resized) as image:
        assert image.size == (160, 160) and image.format == "PNG"
    toggle = gallery.get_by_role("button", name="资产面板", exact=True)
    toggle.click()
    expect(gallery.get_by_role("complementary", name="资产面板")).to_have_count(0)
    toggle.click()
    expect(gallery.get_by_role("complementary", name="资产面板")).to_be_visible()

    options.locator('[data-action="target-width"]').fill("")
    options.locator('[data-action="target-height"]').fill("")
    options.locator('[data-action="save-folder"]').fill("竞品验收/{title}")
    options.locator("#format-rules summary").click()
    options.locator('[data-action="format-rule-jpg"]').select_option("png")
    cover_a = gallery.get_by_role("button", name="预览 商品 A", exact=True)
    asset_id = cover_a.get_attribute("data-value")
    proof = download(gallery, f'[data-action="download-asset"][data-value="{asset_id}"]', 1, output)[0]
    assert proof.parent.parts[-3:] == ("竞品验收", "取图回归", "主图"), proof
    with Image.open(proof) as image:
        assert image.size == (1440, 1440) and image.format == "PNG"
    options.locator('[data-action="format-rule-jpg"]').select_option("")
    options.locator('[data-action="save-folder"]').fill("")

    options.locator("#image-exclusions summary").click()
    options.locator("#excluded-images").fill("s.taobao.com /fixture-a")
    options.get_by_role("checkbox", name="开启图片过滤").check()
    expect(cover_a).to_have_count(0)
    expect(gallery.get_by_role("button", name="预览 商品 B", exact=True)).to_be_visible()
    gallery.locator("#conversion-controls summary").click()
    gallery.locator('[data-action="filter-source"]').fill("unmatched-origin")
    expect(gallery.locator(".asset-card")).to_have_count(0)
    gallery.locator('[data-action="filter-source"]').fill("s.taobao.com")
    expect(gallery.locator(".asset-card")).to_have_count(3)
    options.get_by_role("checkbox", name="开启图片过滤").uncheck()
    expect(cover_a).to_be_visible()
    options.locator('[data-action="preview-size"]').select_option("compact")
    expect(gallery.locator("main[data-preview-size=compact]")).to_be_visible()
    options.locator('[data-action="preview-size"]').select_option("")


def exercise(playwright, channel, package, root, port, screenshot, verifier, executable=None):
    profile = root / "profile"
    output = root / "downloads"
    output.mkdir()
    (profile / "Default").mkdir(parents=True)
    (profile / "Local State").write_text(json.dumps({"intl": {"app_locale": "zh-CN"}}), encoding="utf-8")
    (profile / "Default" / "Preferences").write_text(json.dumps({
        "download": {"default_directory": str(output), "prompt_for_download": False},
    }), encoding="utf-8")
    args = [
        f"--disable-extensions-except={package}", f"--load-extension={package}", "--no-proxy-server", "--lang=zh-CN",
        "--host-resolver-rules=MAP s.taobao.com 127.0.0.1, MAP detail.tmall.com 127.0.0.1, MAP img.alicdn.com 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    ]
    browser = {"executable_path": executable} if executable else {"channel": channel}
    context = playwright.chromium.launch_persistent_context(
        profile, headless=True, viewport={"width": 1370, "height": 900}, args=args, **browser,
    )
    try:
        cdp = context.new_cdp_session(context.pages[0])
        cdp.send("Browser.setDownloadBehavior", {"behavior": "default"})
        worker = next((w for w in context.service_workers if w.url.endswith("/worker.js")), None)
        if worker is None:
            worker = context.wait_for_event("serviceworker", predicate=lambda w: w.url.endswith("/worker.js"), timeout=12_000)
        origin = worker.url.rsplit("/", 1)[0]
        first_page = context.new_page()
        first_page.goto(f"http://127.0.0.1:{port}/ordinary")
        first_gallery = gallery_from(context, origin, first_page, "提取当前页面")
        expect(first_gallery.locator(".asset-card")).to_have_count(1)
        [first_install_file] = download(first_gallery, '.asset-card [data-action="download-asset"]', 1, output)
        with Image.open(first_install_file) as image:
            assert image.size == (190, 160)
        first_gallery.close()
        first_page.close()
        worker.evaluate("""async () => {
            while (!(await chrome.storage.local.get('standaloneSettings')).standaloneSettings)
                await new Promise(resolve => setTimeout(resolve, 20));
            await chrome.storage.local.set({
                lumenActionDark: true,
                STORAGE_APP_CONFIG: {picMaxwidth:[0,99999], picMaxheight:[0,99999],
                    saveDir:{dirType:'useDocTitle'}, enableHotKey:true,
                    HotKey:[{id:'nowPage',imgHotKey:'KeyQ'},{id:'allPage',imgHotKey:'KeyJ'},
                            {id:'sidepanel',imgHotKey:'KeyP'}]}
            });
            await chrome.storage.local.remove('standaloneSettings');
        }""")
        page = context.new_page()
        page.goto(f"http://s.taobao.com:{port}/search?q=fixture")
        page.wait_for_function("Array.from(document.images).every(img => img.naturalWidth > 0)")
        gallery = gallery_from(context, origin, page, "提取当前页面")
        expect(gallery.locator(".asset-card")).to_have_count(4)
        expect(gallery.locator('.asset-section').filter(has=gallery.get_by_role("heading", name=re.compile(r"^主图"))).locator(".asset-card")).to_have_count(2)
        expect(gallery.get_by_role("checkbox", name="竞品命名")).to_be_checked()
        expect(gallery.locator(".theme-dark")).to_be_visible()
        expect(gallery.locator(".selection-count")).to_contain_text("已选择 0")
        gallery.bring_to_front()
        gallery.wait_for_function("""() => {
            const images = Array.from(document.querySelectorAll('.asset-card img'));
            return images.length === 4 && images.every(image => image.naturalWidth > 0);
        }""")
        assert page.locator(f"#item_id_{DIRECT_ID} img").evaluate("(img)=>img.naturalWidth") == 580
        cover_a = gallery.get_by_role("button", name="预览 商品 A", exact=True).locator("xpath=ancestor::article")
        expect(cover_a.locator("[data-original-size]")).to_have_text("1440×1440")
        assert cover_a.locator(".asset-preview img").evaluate("(img)=>img.naturalWidth") == 580
        assert cover_a.get_by_role("link", name="打开原图", exact=True).get_attribute("href").endswith(
            f"/{SEARCH_MAIN[0]}.jpg"
        )
        gallery.locator("#filter-dimensions summary").click()
        gallery.locator("#filter-dimensions [data-action=minimum-width]").fill("1000")
        expect(gallery.locator(".asset-card")).to_have_count(1)
        expect(cover_a).to_be_visible()
        gallery.locator("#filter-dimensions [data-action=maximum-width]").fill("1400")
        expect(gallery.locator(".asset-card")).to_have_count(0)
        gallery.get_by_role("button", name="清除筛选").click()
        assert page.locator("iframe, #fitkun-drop-panel-close-btn, #fk-search-root").count() == 0
        page.locator("#site-operation").click()
        expect(page.locator("#site-operation")).to_have_text("网页按钮仍可操作")

        before = now()
        first_button = gallery.locator('[data-action=download-asset]').first
        first_id = first_button.get_attribute("data-value")
        first = download(gallery, f'[data-action=download-asset][data-value="{first_id}"]', 1, output)[0]
        source_name(first.name, SEARCH_DISPLAY[0], DIRECT_ID, before, now())
        assert first.read_bytes() == IMAGES[f"/{SEARCH_MAIN[0]}.jpg"]

        before = now()
        files = download(gallery, '[data-action=download-category][data-value=main]', 2, output)
        times = set()
        for stem, label, product in zip(SEARCH_MAIN, SEARCH_DISPLAY, (DIRECT_ID, AD_ID)):
            file = next(file for file in files if file.name.startswith(label + "_"))
            times.add(source_name(file.name, label, product, before, now()))
            assert file.read_bytes() == IMAGES[f"/{stem}.jpg"]
        assert len(times) == 1

        before = now()
        zip_path = download(gallery, '[data-action=zip-category][data-value=main]', 1, output)[0]
        with ZipFile(zip_path) as archive:
            assert len(archive.namelist()) == 2 and archive.testzip() is None
            for name, stem, label, product in zip(sorted(archive.namelist()), SEARCH_MAIN, SEARCH_DISPLAY, (DIRECT_ID, AD_ID)):
                source_name(Path(name).name, label, product, before, now())
                assert archive.read(name) == IMAGES[f"/{stem}.jpg"]

        gallery.get_by_role("checkbox", name="竞品命名").uncheck()
        original = download(gallery, f'[data-action=download-asset][data-value="{first_id}"]', 1, output)[0]
        assert original.name == SEARCH_MAIN[0] + ".jpg", original
        gallery.get_by_role("checkbox", name="竞品命名").check()

        details = context.new_page()
        details.goto(f"http://detail.tmall.com:{port}/item.htm?id={DIRECT_ID}")
        details.wait_for_function("Array.from(document.images).every(img => img.naturalWidth > 0)")
        assert details.locator(".desc-root img").count() == 0
        other = context.new_page()
        other.goto(f"http://127.0.0.1:{port}/ordinary")
        all_gallery = gallery_from(context, origin, details, "提取当前窗口")
        expect(all_gallery.locator(".asset-card")).to_have_count(8)
        expect(all_gallery.get_by_role("button", name="预览 蓝白", exact=True)).to_be_visible()
        expect(all_gallery.get_by_role("button", name="预览 详情_01.png")).to_be_visible()
        expect(all_gallery.get_by_role("button", name="预览 ordinary.png")).to_be_visible()
        assert details.evaluate("scrollY") == 0
        before = now()
        sku = download(all_gallery, '[data-action=download-category][data-value=sku]', 1, output)[0]
        source_name(sku.name, "SKU_01_蓝白", DIRECT_ID, before, now())
        assert sku.read_bytes() == IMAGES["/sku.jpg"]
        caller_check(context, worker, origin, details, output, verifier)
        options = context.new_page()
        options.goto(origin + "/settings.html")
        expect(options.get_by_role("heading", name="图片批量下载设置")).to_be_visible()
        options.get_by_role("checkbox", name="全窗口提取时合并重复素材").uncheck()
        expect(all_gallery.locator(".asset-card")).to_have_count(9)
        options.get_by_role("checkbox", name="全窗口提取时合并重复素材").check()
        options.get_by_role("checkbox", name="深色主题").uncheck()
        expect(gallery.locator(".theme-light")).to_be_visible()
        panel = context.new_page()
        panel.goto(origin + "/sidepanel.html")
        other.bring_to_front()
        expect(panel.get_by_role("button", name="预览 ordinary.png")).to_be_visible()
        keyboard_panel = shortcut_check(context, worker, origin, other, options)
        box_check(gallery)
        gallery_tools_check(gallery, options, output)
        x_media_check(context, origin)
        if screenshot:
            gallery.bring_to_front()
            gallery.wait_for_function("Array.from(document.querySelectorAll('.asset-card img')).every(image => image.naturalWidth > 0)")
            gallery.screenshot(path=screenshot)
        print(json.dumps({
            "channel": "chrome-for-testing" if executable else channel,
            "version": worker.evaluate("chrome.runtime.getManifest().version"),
            "fresh_install_download": first_install_file.name, "search_covers": 2, "ordinary_assets_on_search": 2,
            "actual_downloads": [first.name] + [file.name for file in files] + [zip_path.name, original.name, sku.name],
            "detail_categories": ["主图", "SKU", "详情", "视频"],
            "window_assets": 8, "window_assets_without_dedupe": 9,
            "actual_original_dimensions": [1440, 1440], "native_thumbnail_width": 580, "size_limits": True,
            "panel_updates": True, "host_page_control": True, "legacy_theme_import": True, "x_media_kinds": 3,
            "legacy_caller_zip": True, "shortcut_edit_and_press": True, "shortcut_opened_sidebar": keyboard_panel,
            "gallery_box_select": True, "blocked_wrong_tab_capture": True, "preview_export_and_convert": True,
            "card_opens_original_and_editor": True,
            "format_rule_folder_filter_and_preview_size": True,
        }, ensure_ascii=False))
    finally:
        context.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    browser = parser.add_mutually_exclusive_group()
    browser.add_argument("--channel", choices=["chromium", "msedge", "chrome"], default="chromium")
    browser.add_argument("--chrome-for-testing", type=Path, help="Path to the Chrome for Testing executable")
    parser.add_argument("--screenshot", type=Path)
    parser.add_argument("--package-verifier", type=Path)
    options = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        server_thread = Thread(target=server.serve_forever, daemon=True)
        server_thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="picture-downloader-browser-") as directory, sync_playwright() as playwright:
                exercise(playwright, options.channel, options.package.resolve(), Path(directory),
                         server.server_port, options.screenshot, options.package_verifier,
                         options.chrome_for_testing)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
