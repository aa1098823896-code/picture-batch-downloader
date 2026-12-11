"""Compare the same gallery operations in real Edge with local test images."""

import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
import json
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory
from threading import Thread
from urllib.parse import urlsplit

from PIL import Image
from playwright.sync_api import expect, sync_playwright

from interaction_check import active_worker


def image_bytes(size, sample):
    image = Image.effect_noise((size, size), sample * 5 + 18).convert("RGB")
    output = BytesIO()
    image.save(output, "JPEG", quality=79)
    return output.getvalue()


class Images(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        path = urlsplit(self.path).path
        content = self.server.images.get(path)
        if content is None:
            return self.send_error(404)
        self.send_response(200)
        self.send_header("Content-Type", "image/jpeg")
        self.send_header("Content-Length", str(len(content)))
        self.send_header("Cache-Control", "public, max-age=3600")
        self.end_headers()
        self.wfile.write(content)


def open_gallery(browser, package, folder, port, count):
    folder.mkdir(parents=True)
    (folder / "Local State").write_text(json.dumps({"intl": {"app_locale": "zh-CN"}}), encoding="utf-8")
    context = browser.chromium.launch_persistent_context(
        folder, channel="msedge", headless=True, locale="zh-CN", viewport={"width": 1920, "height": 950},
        args=[f"--load-extension={package}", f"--disable-extensions-except={package}",
              "--lang=zh-CN", "--no-proxy-server", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"],
    )
    try:
        worker = active_worker(context)
        origin = worker.url.rsplit("/", 1)[0]
        identifier = worker.evaluate("""async ([port, count]) => {
            const base = "http://127.0.0.1:" + port;
            const url = base + "/search";
            const id = crypto.randomUUID();
            const assets = Array.from({length: count}, (_, index) => ({
                id: "fixture-" + index, label: "sample " + index, name:"fixture-" + index + ".jpg",
                url: base + "/original/" + index % 12 + ".jpg?asset=" + index,
                preview: base + "/preview/" + index % 12 + ".jpg?asset=" + index,
                source_url: url, category: index < Math.ceil(count * 49 / 63) ? "main" : "other",
                kind: "image", mime: "image/jpeg", width: [800, 1440, 2000][index % 3],
                height: [800, 1440, 2000][index % 3],
            }));
            await chrome.storage.session.set({
                ["standalone:capture:" + id]: {captures:[{tab_id:16,title:"图库性能测试",page_url:url,assets}]}
            });
            return id;
        }""", [port, count])
        page = context.pages[0]
        page.goto(origin + "/imagePage.html#" + identifier)
        expect(page.locator(".asset-card")).to_have_count(count)
        page.wait_for_function("""() => [...document.querySelectorAll(".asset-card img")].slice(0, 20)
            .every(image => image.complete && image.naturalWidth > 0)""")
        metrics = context.new_cdp_session(page)
        metrics.send("Performance.enable")
        return context, worker.evaluate("chrome.runtime.getManifest().version"), page, metrics
    except BaseException:
        context.close()
        raise


OPERATIONS = """async count => {
    const node = selector => document.querySelector(selector);
    const ensure = (passed, message) => { if (!passed) throw new Error(message); };
    const check = () => node(".asset-card .card-check");
    const measured = {};
    function time(name, repetitions, operation) {
        const elapsed = [];
        for (let i = 0; i < repetitions; i++) {
            const [run, verify] = operation(i);
            const start = performance.now();
            run();
            elapsed.push(performance.now() - start);
            verify();
        }
        measured[name] = elapsed.reduce((sum, value) => sum + value, 0) / repetitions;
    }
    time("single_selection_handler_ms", 24, i => {
        const input = check();
        const checked = i % 2 === 0;
        return [() => input.click(), () => {
            ensure(check().checked === checked, "Checkbox did not change");
            ensure(node(".asset-card").classList.contains("is-selected") === checked, "Card did not change");
            const stats = node(".selection-count").textContent.match(/[0-9]+/g);
            ensure(stats?.join(",") === (checked ? 1 : 0) + "," + count, "Count did not change");
        }];
    });
    time("select_all_handler_ms", 6, i => {
        const input = node('[data-action="select-all"]');
        const expected = i % 2 === 0 ? count : 0;
        return [() => input.click(), () => ensure(
            document.querySelectorAll(".asset-card.is-selected").length === expected, "Select all did not complete")];
    });
    time("filter_handler_ms", 6, i => {
        const input = node("#asset-query");
        const filtering = i % 2 === 0;
        input.value = filtering ? "fixture-" + (count - 1) + ".jpg" : "";
        return [() => input.dispatchEvent(new InputEvent("input", {bubbles: true})), () => ensure(
            document.querySelectorAll(".asset-card").length === (filtering ? 1 : count), "Filter did not complete")];
    });
    time("preview_handler_ms", 6, i => {
        const opening = i % 2 === 0;
        const button = node(opening ? '[data-action="focus-preview"]' : "#preview-close");
        return [() => button.click(), () => ensure(Boolean(node("#preview-dialog:modal")) === opening, "Preview did not update")];
    });
    return measured;
}"""


def click_frame(page):
    point = page.evaluate("""() => {
        document.querySelector(".gallery-results").scrollTo({top:0, behavior:"instant"});
        const card = document.querySelector(".asset-card");
        const rect = card.querySelector(".asset-preview").getBoundingClientRect();
        window.selectionFrame = undefined;
        document.addEventListener("change", () => {
            const start = performance.now();
            requestAnimationFrame(() => {
                const mark = document.querySelector(".asset-card").classList.contains("is-selected");
                window.selectionFrame = {ms:performance.now() - start, marked:mark};
            });
        }, {capture:true, once:true});
        return [rect.x + rect.width / 2, rect.y + rect.height / 2];
    }""")
    page.mouse.click(*point)
    page.wait_for_function("() => window.selectionFrame !== undefined")
    result = page.evaluate("window.selectionFrame")
    assert result["marked"], result
    page.mouse.click(*point)
    assert not page.locator(".asset-card .card-check").first.is_checked()
    return {"selection_to_next_frame_ms": result["ms"]}


def scroll(page, client):
    page.evaluate("""() => {
        const owner = document.querySelector(".gallery-results");
        owner.scrollTo({top:0, behavior:"instant"});
        const start = performance.now();
        window.perfScroll = {samples:[], position:0};
        let last;
        function measure(now) {
            if (last !== undefined && owner.scrollTop !== window.perfScroll.position) {
                window.perfScroll.samples.push(now - last);
            }
            last = now;
            window.perfScroll.position = owner.scrollTop;
            if (now - start < 1_250) requestAnimationFrame(measure);
        }
        requestAnimationFrame(measure);
    }""")
    client.send("Input.synthesizeScrollGesture", {
        "x": 520, "y": 450, "xDistance": 0, "yDistance": -480,
        "speed": 1050, "gestureSourceType": "mouse",
    })
    result = page.evaluate("window.perfScroll")
    assert result["position"] >= 200 and len(result["samples"]) >= 4, result
    ordered = sorted(result["samples"])
    return {"scroll_median_frame_ms": median(ordered),
            "scroll_p95_frame_ms": ordered[round((len(ordered) - 1) * .95)],
            "scroll_frames_over_32_ms": sum(value > 32 for value in ordered)}


def profile(page):
    return page.evaluate("""() => {
        const input = document.querySelector(".asset-card .card-check");
        const root = document.querySelector(".gallery-results");
        const card = input.closest(".asset-card");
        try {
            input.click();
            return {gallery_replaced:!root.isConnected, card_replaced:!card.isConnected};
        } finally {
            document.querySelector(".asset-card .card-check").click();
        }
    }""")


def compare(browser, root, packages, server, count, samples):
    with ExitStack() as browsers:
        versions = {}
        for index, package in enumerate(packages):
            context, version, page, metrics = open_gallery(browser, package, root / str(index), server.server_port, count)
            browsers.callback(context.close)
            page.evaluate(OPERATIONS, count)
            timings = []
            versions[version] = (page, metrics, timings)
        for round_index in range(samples):
            candidates = list(versions.values())
            if round_index % 2:
                candidates.reverse()
            for page, metrics, timings in candidates:
                timings.append({**page.evaluate(OPERATIONS, count), **click_frame(page), **scroll(page, metrics)})
        return {version: {
            "runs": runs,
            "profile": profile(page),
            "median": {name: median(sample[name] for sample in runs) for name in runs[0]},
            "range": {name: [min(sample[name] for sample in runs), max(sample[name] for sample in runs)]
                      for name in runs[0]},
        } for version, (page, _, runs) in versions.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", type=Path, nargs="+")
    parser.add_argument("--count", type=int, default=63)
    parser.add_argument("--samples", type=int, default=5)
    options = parser.parse_args()
    packages = [path.resolve(strict=True) for path in options.packages]
    with ThreadingHTTPServer(("127.0.0.1", 0), Images) as server:
        server.images = {
            f"/{mode}/{index}.jpg": image_bytes(size, index)
            for index in range(12)
            for mode, size in [("original", [800, 1440, 2000][index % 3]), ("preview", 580)]
        }
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with TemporaryDirectory(prefix="gallery-perf-") as folder, sync_playwright() as browser:
                result = compare(browser, Path(folder), packages, server, options.count, options.samples)
                print(json.dumps({"assets": options.count, "repetitions": options.samples, "versions": result},
                                 ensure_ascii=False))
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
