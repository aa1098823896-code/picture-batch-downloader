"""Install a rule for an unfamiliar page through Settings and verify real downloads."""

import argparse
from contextlib import nullcontext
from hashlib import sha256
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
from threading import Thread
from time import perf_counter
from urllib.parse import urlsplit
from uuid import uuid4
from zipfile import ZipFile

from playwright.sync_api import expect, sync_playwright

from browser_check import Fixture, download, gallery_from, picture


KEY = "standaloneSiteRulesV1"
PRODUCT_ID = "LAB-A7"
EXPECTED = {"main": ("主图", "cover.png"), "sku": ("SKU", "variants.png"), "detail": ("详情", "details.png")}
IMAGES = {f"/{name}.png": picture(size, color, name, "PNG") for name, size, color in [
    ("cover", (1100, 900), "#325a90"), ("cover-small", (200, 160), "#325a90"),
    ("variants", (560, 480), "#806bb2"), ("details", (760, 980), "#248268"),
    ("decoration", (88, 55), "#384958"),
]}


class Catalog(Fixture):
    def do_GET(self):
        path = urlsplit(self.path).path
        if path in IMAGES:
            body, mime = IMAGES[path], "image/png"
        elif path.startswith(("/catalogue/", "/catalogue-extra/")):
            nonce = self.server.nonce
            body = f'''<!doctype html><html lang="en"><meta charset="utf-8"><title>Sample catalog</title>
                <section aria-label="Cover image" class="s-{nonce}-a"><img alt="Cover" src="/cover-small.png" data-full-image="/cover.png"></section>
                <section aria-label="Variant images" class="s-{nonce}-b"><img alt="Blue" src="/variants.png"></section>
                <section aria-label="Description images" class="s-{nonce}-c"><div aria-label="Details" data-full-image="/details.png"></div></section>
                <img alt="Decoration" src="/decoration.png">
            '''.encode()
            mime = "text/html; charset=utf-8"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def manifest(package):
    return json.loads((package / "manifest.json").read_text(encoding="utf-8"))


def files_hash(package):
    return {path.relative_to(package).as_posix(): sha256(path.read_bytes()).hexdigest()
            for path in package.rglob("*") if path.is_file()}


def stored(worker):
    return worker.evaluate("async key => (await chrome.storage.local.get(key))[key] || []", KEY)


def worker_for(context):
    worker = next((worker for worker in context.service_workers if worker.url.endswith("/worker.js")), None)
    return worker or context.wait_for_event("serviceworker", predicate=lambda w: w.url.endswith("/worker.js"), timeout=12000)


def launch(playwright, args, package, profile):
    browser = {"executable_path": args.chrome_for_testing} if args.chrome_for_testing else {"channel": "msedge"}
    context = playwright.chromium.launch_persistent_context(profile, headless=True,
        viewport={"width": 1220, "height": 920}, args=[
            f"--disable-extensions-except={package}", f"--load-extension={package}", "--no-proxy-server", "--lang=zh-CN",
            "--host-resolver-rules=MAP *.example.test 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ], **browser)
    session = context.new_cdp_session(context.pages[0])
    session.send("Browser.setDownloadBehavior", {"behavior": "default"})
    return context


def visit(context, origin, path="/catalogue/sample"):
    tab = context.new_page()
    tab.goto(f"{origin}{path}?code={PRODUCT_ID}#private-fixture-fragment")
    tab.wait_for_function("Array.from(document.images).every(img => img.naturalWidth > 0)")
    return tab


def draft_from_page(page, origin, nonce):
    rule = {"origin": origin, "path": "/catalogue/", "id": "query:code",
            "filename": "PrivateRule_" + nonce + "_{id}_{category}.{ext}"}
    for category, accessible_name in [("main", "Cover image"), ("sku", "Variant images"), ("detail", "Description images")]:
        region = page.get_by_role("region", name=accessible_name, exact=True)
        rule[category] = "." + region.get_attribute("class")
    attribute = page.get_by_role("img", name="Cover", exact=True).evaluate(
        "img => Array.from(img.attributes).find(attr => attr.name.startsWith('data-') && attr.value.endsWith('.png')).name")
    rule["image_attr"] = attribute
    return rule


def select_page(panel, origin):
    option = panel.locator("#site-rule-tab option").filter(has_text=origin)
    expect(option).to_have_count(1)
    panel.locator("#site-rule-tab").select_option(option.get_attribute("value"))


def expect_generic(gallery):
    expect(gallery.locator(".asset-card")).to_have_count(3)
    expect(gallery.locator('[data-action="download-category"]')).to_have_count(0)


def sample_downloads(gallery, output, nonce):
    actual = []
    for category, (name, image) in EXPECTED.items():
        expect(gallery.get_by_role("heading", name=f"{name} 1", exact=True)).to_be_visible()
        [file] = download(gallery, f'[data-action="download-category"][data-value="{category}"]', 1, output)
        assert file.name == f"PrivateRule_{nonce}_{PRODUCT_ID}_{name}.png", file.name
        assert file.read_bytes() == IMAGES[f"/{image}"], file.name
        actual.append(file.name)
    return actual


def settings_panel(gallery):
    gallery.get_by_role("button", name="设置", exact=True).click()
    iframe = gallery.frame_locator("dialog.settings-dialog iframe")
    iframe.get_by_role("link", name="网站专用规则", exact=True).click()
    panel = iframe.locator("#site-rules-panel")
    expect(panel).to_be_visible()
    return iframe, panel


def perform_first_trial(context, origin, catalog, outsider, output, nonce, screenshot):
    context.add_init_script("""if (location.protocol === 'chrome-extension:') {
        Object.defineProperty(navigator, 'clipboard', {configurable:true, value:{writeText: async text => {
            if (window.__denyRuleClipboard) throw new Error('Clipboard unavailable');
            window.__ruleHandoff = text;
        }}});
    }""")
    source = visit(context, catalog)
    other = visit(context, outsider)
    baseline = gallery_from(context, origin, source, "提取当前页面")
    expect_generic(baseline)
    iframe, panel = settings_panel(baseline)
    select_page(panel, catalog)
    panel.locator("#site-rule-need").fill("把封面、规格和详情分组，优先取原图，用商品编号命名。")
    panel.get_by_role("button", name="复制给 AI 的指令", exact=True).click()
    status = panel.locator("#site-rule-status")
    expect(status).to_contain_text("已复制指令")
    handoff = panel.locator("#site-rule-need").evaluate("node => node.ownerDocument.defaultView.__ruleHandoff")
    assert "image_attr" in handoff and "启用规则" in handoff and catalog in handoff
    assert "?code=" not in handoff and "private-fixture-fragment" not in handoff
    panel.locator("#site-rule-need").evaluate("node => node.ownerDocument.defaultView.__denyRuleClipboard = true")
    panel.get_by_role("button", name="复制给 AI 的指令", exact=True).click()
    expect(panel.locator("#site-rule-prompt")).to_have_value(handoff)
    expect(status).to_contain_text("请复制已选中的指令")
    panel.locator("#site-rule-need").evaluate("node => node.ownerDocument.defaultView.__denyRuleClipboard = false")
    panel.get_by_role("button", name="复制给 AI 的指令", exact=True).click()
    expect(panel.locator("#site-rule-prompt")).to_be_hidden()

    panel.locator("#site-rule-import summary").click()
    draft = panel.locator("#site-rule-draft")
    preview = panel.get_by_role("button", name="试跑规则", exact=True)
    enable = panel.get_by_role("button", name="启用规则", exact=True)
    worker = worker_for(context)
    rule = draft_from_page(source, catalog, nonce)
    for broken, error in [
        ("{not-json", "网站规则 JSON 无效"),
        (json.dumps(dict(rule, origin=outsider)), "规则的地址与所选网页不匹配"),
        (json.dumps(dict(rule, main="[[")), "CSS 选择器无效"),
        (json.dumps(dict(rule, id="query:missing")), "没有找到规则要求的商品编号"),
        (json.dumps(dict(rule, main=".missing", sku="", detail="")), "规则没有匹配到素材"),
    ]:
        draft.fill(broken)
        preview.click()
        expect(status).to_contain_text(error)
        expect(enable).to_be_disabled()
        assert stored(worker) == []

    text = json.dumps(rule, indent=2)
    draft.fill(text)
    preview.click()
    expect(status).to_contain_text("试跑通过")
    expect(enable).to_be_enabled()
    assert stored(worker) == []
    draft.fill(text.replace("PrivateRule_", "ChangedRule_"))
    expect(enable).to_be_disabled()
    assert stored(worker) == []

    draft.fill(text)
    start = perf_counter()
    preview.click()
    expect(status).to_contain_text("试跑通过")
    preview_ms = round((perf_counter() - start) * 1000, 1)
    trial = panel.locator("#site-rule-preview")
    expect(trial).to_contain_text("主图 1 · SKU 1 · 详情 1")
    for name, _ in EXPECTED.values():
        expect(trial).to_contain_text(f"PrivateRule_{nonce}_{PRODUCT_ID}_{name}.png")

    # The main settings view re-renders on theme changes. Its rule editor stays live.
    iframe.get_by_role("checkbox", name="深色主题", exact=True).check()
    expect(draft).to_have_value(text)
    expect(enable).to_be_enabled()
    iframe.get_by_role("checkbox", name="深色主题", exact=True).uncheck()
    start = perf_counter()
    enable.click()
    expect(status).to_contain_text("已启用网站规则")
    enable_ms = round((perf_counter() - start) * 1000, 1)
    expect(panel.locator("#site-rule-list")).to_contain_text(catalog + rule["path"])
    assert stored(worker) == [rule]
    if screenshot:
        iframe.get_by_role("link", name="网站专用规则", exact=True).click()
        baseline.locator("dialog.settings-dialog").screenshot(path=screenshot)
    iframe.get_by_role("button", name="关闭", exact=True).click()
    gallery = gallery_from(context, origin, source, "提取当前页面")
    actual = sample_downloads(gallery, output, nonce)
    [archive] = download(gallery, '.toolbar [data-action="zip-selected"]', 1, output)
    with ZipFile(archive) as group:
        members = {name.rsplit("/", 1)[-1]: group.read(name) for name in group.namelist()}
        assert members == {f"PrivateRule_{nonce}_{PRODUCT_ID}_{name}.png": IMAGES[f"/{image}"]
                           for name, image in EXPECTED.values()}
    isolated = gallery_from(context, origin, other, "提取当前页面")
    expect_generic(isolated)
    another_path = visit(context, catalog, "/catalogue-extra/sample")
    scoped = gallery_from(context, origin, another_path, "提取当前页面")
    expect_generic(scoped)
    return rule, actual, preview_ms, enable_ms


def verify_concurrent_rules(context, origin, worker, rule, catalog, outsider, third):
    settings = context.new_page()
    settings.goto(origin + "/settings.html#site-rules")
    for address in (outsider, third):
        visit(context, address)
    variants = [dict(rule, origin=address) for address in [outsider, third]]
    result = settings.evaluate("""async rules => {
        const tabs = await chrome.tabs.query({currentWindow: true});
        return Promise.all(rules.map(rule => chrome.runtime.sendMessage({type:"standalone:site-rules", operation:"enable",
            draft:JSON.stringify(rule), tab_id:tabs.find(tab => tab.url?.startsWith(rule.origin + "/catalogue/")).id})));
    }""", variants)
    assert all(item["ok"] for item in result), result
    assert {cfg["origin"] for cfg in stored(worker)} == {catalog, outsider, third}
    settings.reload()
    panel = settings.locator("#site-rules-panel")
    panel.locator("#site-rule-saved summary").click()
    row = panel.locator("#site-rule-list li").filter(has_text=outsider)
    row.get_by_role("button", name="移除规则", exact=True).click()
    expect(row).to_have_count(0)
    assert {cfg["origin"] for cfg in stored(worker)} == {catalog, third}


def exercise(playwright, args, root, port, nonce):
    profile, output, package = root / "profile", root / "downloads", root / "installed"
    output.mkdir()
    shutil.copytree(args.package.resolve(), package)
    (profile / "Default").mkdir(parents=True)
    (profile / "Local State").write_text(json.dumps({"intl": {"app_locale": "zh-CN"}}), encoding="utf-8")
    (profile / "Default" / "Preferences").write_text(json.dumps({
        "download": {"default_directory": str(output), "prompt_for_download": False},
    }), encoding="utf-8")
    catalog, outsider, third = [f"http://{kind}-{nonce}.example.test:{port}" for kind in ("catalog", "outside", "extra")]
    original_files = files_hash(package)
    original_version = manifest(package)["version"]
    context = launch(playwright, args, package, profile)
    try:
        worker = worker_for(context)
        origin = worker.url.rsplit("/", 1)[0]
        assert worker.evaluate("chrome.runtime.getManifest().version") == original_version
        rule, downloads, preview_ms, enable_ms = perform_first_trial(context, origin, catalog, outsider, output, nonce, args.screenshot)
        assert files_hash(package) == original_files, "Editing a runtime rule changed the installed extension files"
    finally:
        context.close()

    version = manifest(package)
    parts = version["version"].split(".")
    parts[-1] = str(int(parts[-1]) + 1)
    version["version"] = ".".join(parts)
    (package / "manifest.json").write_text(json.dumps(version, ensure_ascii=False), encoding="utf-8")
    context = launch(playwright, args, package, profile)
    try:
        worker = worker_for(context)
        assert worker.url.rsplit("/", 1)[0] == origin
        assert worker.evaluate("chrome.runtime.getManifest().version") == version["version"]
        assert stored(worker) == [rule]
        source = visit(context, catalog)
        gallery = gallery_from(context, origin, source, "提取当前页面")
        expect(gallery.get_by_role("heading", name="主图 1", exact=True)).to_be_visible()
        [saved] = download(gallery, '[data-action="download-category"][data-value="main"]', 1, output)
        assert saved.read_bytes() == IMAGES["/cover.png"]
        assert f"PrivateRule_{nonce}_{PRODUCT_ID}_主图" in saved.name
        verify_concurrent_rules(context, origin, worker, rule, catalog, outsider, third)
        assert rule in stored(worker)
    finally:
        context.close()
    return {"version": original_version, "test_upgrade": version["version"], "same_extension_id": True,
            "site_scope": catalog, "marker": f"PrivateRule_{nonce}", "downloaded": downloads,
            "preview_ms": preview_ms, "enable_ms": enable_ms, "saved_bytes_match": True,
            "zip_uses_same_rule_names_and_bytes": True,
            "installed_files_unchanged_by_rule": True, "upgrade_rule_preserved": True,
            "cross_origin_and_path_isolated": True, "concurrent_rules_preserved": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--chrome-for-testing", type=Path)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--screenshot", type=Path)
    args = parser.parse_args()
    if args.evidence:
        args.evidence.mkdir(parents=True)
    storage = nullcontext(args.evidence.resolve()) if args.evidence else TemporaryDirectory(prefix="picture-site-rules-")
    with storage as root, ThreadingHTTPServer(("127.0.0.1", 0), Catalog) as server, sync_playwright() as playwright:
        server.nonce = uuid4().hex[:10]
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            result = exercise(playwright, args, Path(root), server.server_port, server.nonce)
        finally:
            server.shutdown()
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
