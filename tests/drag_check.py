"""Drive an actual mouse drag to the unpacked extension in a disposable Edge profile."""

import argparse
from base64 import b64decode
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import tempfile
from threading import Thread
from urllib.parse import urlsplit

from PIL import Image
from playwright.sync_api import expect, sync_playwright

from browser_check import BEIJING, DIRECT_ID, picture


COVER = picture((800, 800), "#61509a", "ORIGINAL", "JPEG")
THUMB = picture((120, 120), "#9983b4", "THUMB", "JPEG")
DOCUMENT = b"<!doctype html><title>Document</title><p>Downloaded through the original HTML link.</p>"
VIDEO = b64decode(
    "GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAHmEU2bdLpNu4tTq4QVSalmU6yBoU27i1Or"
    "hBZUrmtTrIHYTbuMU6uEElTDZ1OsggEfTbuMU6uEHFO7a1OsggHQ7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmsirXsYMP"
    "QkBNgI1MYXZmNTguNzYuMTAwV0GNTGF2ZjU4Ljc2LjEwMESJiEBpAAAAAAAAFlSua8KuAQAAAAAAADnXgQFzxYhDcuakJ8dQ"
    "CZyBACK1nIN1bmSGhVZfVlA4g4EBI+ODhAvrwgDgAQAAAAAAAAawgRC6gRASVMNn7nNzAQAAAAAAACdjwIBnyAEAAAAAAAAa"
    "RaOHRU5DT0RFUkSHjUxhdmY1OC43Ni4xMDBzcwEAAAAAAAAzY8CLY8WIQ3LmpCfHUAlnyKJFo4hEVVJBVElPTkSHlDAwOjAw"
    "OjAwLjIwMDAwMDAwMAAAH0O2dbnngQCjtIEAAIBwAgCdASoQABAAAEcIhYWIhYSIAaIQE61QEGXwJP75k2//PTP62/j/zM/"
    "R9cIsgIAcU7trkbuPs4EAt4r3gQHxggGS8IED"
)


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        path = urlsplit(self.path).path
        if path in ("/original.jpg", "/thumb.jpg"):
            mime = "image/jpeg"
            body = COVER if path == "/original.jpg" else THUMB
        elif path == "/clip.webm":
            mime = "video/webm"
            body = VIDEO
        elif path == "/download-document":
            mime = "text/html; charset=utf-8"
            body = DOCUMENT
        elif path == "/layout.css":
            mime = "text/css"
            body = b"""img{display:block;width:180px;height:180px} video{width:120px;height:120px}
                #site-drop{width:240px;height:100px;background:#eee}
                #placement{position:fixed;width:96px;height:96px;left:calc(50% - 48px);top:calc(50% - 48px)}"""
        elif path == "/placement":
            mime = "text/html; charset=utf-8"
            body = b"""<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>Drag placement</title>
                <link rel="stylesheet" href="/layout.css">
                <img id="placement" alt="Placement" src="/original.jpg">"""
        elif path == "/site.js":
            mime = "text/javascript"
            body = b"""
                const drop = document.querySelector('#site-drop');
                drop.addEventListener('dragover', event => event.preventDefault());
                drop.addEventListener('drop', event => {
                    event.preventDefault();
                    drop.dataset.count = Number(drop.dataset.count) + 1;
                });
                document.addEventListener('dragstart', event => {
                    document.body.dataset.trustedDrag = String(event.isTrusted);
                });
            """
        elif path == "/search":
            mime = "text/html; charset=utf-8"
            body = f"""<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>搜索拖拽</title>
                <link rel="stylesheet" href="/layout.css">
                <a id="item_id_{DIRECT_ID}" href="https://detail.tmall.com/item.htm?id={DIRECT_ID}">
                  <img id="cover" src="/thumb.jpg" data-original="/original.jpg" alt="商品 A">
                  <span class="title--fixture" title="商品 A">商品 A</span>
                </a>
                <p><a id="text-link" href="/search">网页文字链接</a></p>
                <p><a id="document-link" href="/download-document#part">下载 HTML</a></p>
                <div id="site-drop" data-count="0">站内拖放区</div>
                <video id="video" preload="metadata" src="/clip.webm"></video>
                <script src="/site.js"></script>
            """.encode()
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        if path == "/download-document":
            self.send_header("Content-Disposition", 'attachment; filename="actual-document.html"')
        self.send_header("Content-Security-Policy", "default-src 'self'; object-src 'none'; base-uri 'none'")
        self.end_headers()
        self.wfile.write(body)


def center(locator):
    rect = locator.bounding_box()
    assert rect, locator
    return rect["x"] + rect["width"] / 2, rect["y"] + rect["height"] / 2


def begin(page, locator, offset_x=16, offset_y=0):
    x, y = center(locator)
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x + offset_x, y + offset_y, steps=4)


def drop(page, locator):
    x, y = center(locator)
    page.mouse.move(x, y, steps=8)
    page.mouse.move(x + 1, y)
    page.mouse.up()


def saved(worker, downloads, count):
    entries = worker.evaluate("""async count => {
        const end = Date.now() + 10_000;
        do {
            const entries = await chrome.downloads.search({state: 'complete'});
            if (entries.length >= count) return entries;
            await new Promise(resolve => setTimeout(resolve, 50));
        } while (Date.now() < end);
        throw new Error('No actual download followed the native drop');
    }""", count)
    assert len(entries) == count, entries
    files = [Path(entry["filename"]) for entry in entries]
    assert all(file.is_relative_to(downloads) and file.is_file() for file in files), files
    return files


def directional_placement(page, port, zone, screenshot=None):
    page.goto(f"http://s.taobao.com:{port}/placement")
    page.wait_for_function("document.querySelector('#placement').naturalWidth === 800")
    source = page.locator("#placement")
    x, y = center(source)
    viewport = page.viewport_size
    directions = []
    for label, dx, dy in [("right", 46, 0), ("left", -46, 0), ("up", 0, -46), ("down", 0, 46)]:
        begin(page, source, dx, dy)
        expect(zone).to_be_visible()
        bounds = zone.bounding_box()
        assert bounds, label
        left, top, width, height = [bounds[key] for key in ("x", "y", "width", "height")]
        assert left >= 0 and top >= 0 and left + width <= viewport["width"] and top + height <= viewport["height"], bounds
        # The source is centered so the card fits on all four sides without being clamped over it.
        assert {"right": left > x, "left": left + width < x,
                "up": top + height < y, "down": top > y}[label], (label, bounds, x, y)
        if screenshot is not None and label == "right":
            page.screenshot(path=screenshot)
        page.keyboard.press("Escape")
        expect(zone).to_have_count(0)
        page.mouse.move(left + width / 2, top + height / 2, steps=4)
        page.mouse.up()
        directions.append(label)
    return directions


def exercise(playwright, channel, package, root, port, screenshot=None):
    profile = root / "profile"
    downloads = root / "downloads"
    downloads.mkdir()
    (profile / "Default").mkdir(parents=True)
    (profile / "Local State").write_text(json.dumps({"intl": {"app_locale": "zh-CN"}}), encoding="utf-8")
    (profile / "Default" / "Preferences").write_text(json.dumps({
        "download": {"default_directory": str(downloads), "prompt_for_download": False},
    }), encoding="utf-8")
    context = playwright.chromium.launch_persistent_context(
        profile, channel=channel, headless=True, viewport={"width": 960, "height": 660}, args=[
            f"--disable-extensions-except={package}", f"--load-extension={package}", "--no-proxy-server", "--lang=zh-CN",
            "--host-resolver-rules=MAP s.taobao.com 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ],
    )
    try:
        worker = next((candidate for candidate in context.service_workers if candidate.url.endswith("/worker.js")), None)
        if worker is None:
            worker = context.wait_for_event("serviceworker", predicate=lambda w: w.url.endswith("/worker.js"))
        worker.evaluate("""async () => {
            const deadline = Date.now() + 5_000;
            let standaloneSettings;
            do {
                ({standaloneSettings} = await chrome.storage.local.get('standaloneSettings'));
                if (standaloneSettings) break;
                await new Promise(resolve => setTimeout(resolve, 20));
            } while (Date.now() < deadline);
            if (!standaloneSettings) throw new Error('Extension settings did not initialize');
            await chrome.storage.local.set({standaloneSettings: {
                ...standaloneSettings, drag_download: true, competitor_naming: true,
            }});
        }""")
        page = context.pages[0]
        context.new_cdp_session(page).send("Browser.setDownloadBehavior", {"behavior": "default"})
        page.goto(f"http://s.taobao.com:{port}/search")
        page.wait_for_function("document.querySelector('#cover').naturalWidth === 120")
        cover = page.locator("#cover")
        site_drop = page.locator("#site-drop")
        zone = page.locator('[data-picture-batch-drag="target"]')
        expect(zone).to_have_count(0)

        cover.evaluate("""image => image.dispatchEvent(new DragEvent('dragstart', {
            bubbles: true, dataTransfer: new DataTransfer(), cancelable: true,
        }))""")
        expect(zone).to_have_count(0)
        begin(page, page.locator("#text-link"))
        expect(zone).to_be_visible()
        drop(page, site_drop)
        expect(zone).to_have_count(0)
        expect(site_drop).to_have_attribute("data-count", "1")

        begin(page, cover)
        expect(page.locator("body")).to_have_attribute("data-trusted-drag", "true")
        expect(zone).to_be_visible()
        drop(page, site_drop)
        expect(zone).to_have_count(0)
        expect(site_drop).to_have_attribute("data-count", "2")
        assert worker.evaluate("chrome.downloads.search({})") == []

        before = datetime.now(BEIJING)
        begin(page, cover)
        expect(zone).to_be_visible()
        drop(page, zone)
        expect(zone).to_have_count(0)
        result, = saved(worker, downloads, 1)
        assert result.read_bytes() == COVER, result
        name = re.fullmatch(rf"主图_商品 A_{DIRECT_ID}_(\d{{8}}-\d{{6}})\.jpg", result.name)
        assert name, result
        dated = datetime.strptime(name.group(1), "%Y%m%d-%H%M%S").replace(tzinfo=BEIJING)
        assert before.replace(microsecond=0) <= dated <= datetime.now(BEIJING)

        worker.evaluate("""async () => {
            const {standaloneSettings} = await chrome.storage.local.get('standaloneSettings');
            await chrome.storage.local.set({standaloneSettings: {...standaloneSettings, output: 'png', target_width: 200}});
        }""")
        begin(page, cover)
        expect(zone).to_be_visible()
        drop(page, zone)
        converted = next(file for file in saved(worker, downloads, 2) if file.suffix == ".png")
        with Image.open(converted) as image:
            assert image.size == (200, 200) and image.format == "PNG", converted

        video = page.locator("#video")
        page.wait_for_function("document.querySelector('#video').videoWidth === 16")
        begin(page, video)
        expect(zone).to_be_visible()
        drop(page, zone)
        video_file = next(file for file in saved(worker, downloads, 3) if file.suffix == ".webm")
        assert video_file.name == "clip.webm" and video_file.read_bytes() == VIDEO, video_file
        assert video.get_attribute("draggable") is None

        begin(page, page.locator("#document-link"))
        expect(zone).to_be_visible()
        drop(page, zone)
        document = next(file for file in saved(worker, downloads, 4) if file.suffix == ".html")
        assert document.name == "actual-document.html" and document.read_bytes() == DOCUMENT, document

        placement = directional_placement(page, port, zone, screenshot)
        assert len(worker.evaluate("chrome.downloads.search({})")) == 4
        page.goto(f"http://s.taobao.com:{port}/search")

        worker.evaluate("""async () => {
            const {standaloneSettings} = await chrome.storage.local.get('standaloneSettings');
            await chrome.storage.local.set({standaloneSettings: {...standaloneSettings, drag_download: false}});
        }""")
        page.reload()
        page.wait_for_function("document.querySelector('#cover').naturalWidth === 120")
        begin(page, cover)
        expect(zone).to_have_count(0)
        drop(page, site_drop)
        expect(site_drop).to_have_attribute("data-count", "1")
        assert len(worker.evaluate("chrome.downloads.search({})")) == 4
        print(json.dumps({
            "channel": channel, "dragged_original": result.name, "converted_image": converted.name,
            "dragged_video": video_file.name, "dragged_document": document.name,
            "drag_directions": placement, "escape_no_download": True,
            "synthetic_ignored": True, "other_drops_unaffected": True, "setting_respected": True,
        }, ensure_ascii=False))
    finally:
        context.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--channel", choices=["msedge", "chromium", "chrome"], default="msedge")
    parser.add_argument("--screenshot", type=Path)
    options = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="picture-drag-check-") as work, sync_playwright() as browser:
                exercise(browser, options.channel, options.package.resolve(), Path(work), server.server_port,
                         options.screenshot)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
