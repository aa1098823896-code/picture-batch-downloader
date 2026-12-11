"""Verify gallery interaction in a disposable Microsoft Edge profile."""

import argparse
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
from threading import Thread

from playwright.sync_api import expect, sync_playwright

from browser_check import Fixture


COUNT = 120
TARGET_LABEL = "筛选目标"


def active_worker(context):
    worker = next((item for item in context.service_workers if item.url.endswith("/worker.js")), None)
    return worker or context.wait_for_event("serviceworker", predicate=lambda item: item.url.endswith("/worker.js"))


def seed_gallery(worker, base):
    return worker.evaluate("""async ([base, count, target]) => {
        const id = crypto.randomUUID();
        const source = base + "/ordinary";
        const assets = Array.from({length: count}, (_, index) => ({
            id: "sample-" + index,
            url: base + "/fixture-a-0-item_pic.jpg",
            source_url: source,
            name: "photo-" + index + ".jpg",
            label: index === 0 ? target : "样本图片 " + index,
            category: index < 48 ? "main" : index < 72 ? "sku" : "detail",
            kind: "image", mime: "image/jpeg", width: 800, height: 800,
        }));
        await chrome.storage.session.set({
            ["standalone:capture:" + id]: {captures: [{tab_id: 16, page_url: source, title: "交互验收", assets}]},
        });
        return id;
    }""", [base, COUNT, TARGET_LABEL])


def scroll_to(page, top):
    page.locator(".gallery-results").evaluate("(owner, top) => owner.scrollTo({top, behavior: 'instant'})", top)


def scroll_top(page):
    return page.locator(".gallery-results").evaluate("owner => owner.scrollTop")


def center(locator):
    bounds = locator.bounding_box()
    assert bounds, locator
    return bounds["x"] + bounds["width"] / 2, bounds["y"] + bounds["height"] / 2


def check_scroll(page):
    panel = page.locator("#asset-inspector")
    if not panel.count():
        page.locator("#inspector-toggle").click()
    for details in panel.locator("details").all():
        details.evaluate("details => details.open = true")
    metrics = page.evaluate("""() => {
        const documentScroll = document.scrollingElement;
        const scroller = document.querySelector(".gallery-results");
        const results = scroller.getBoundingClientRect();
        const inspector = document.querySelector("#asset-inspector").getBoundingClientRect();
        return {
            ownHeight: scroller.clientHeight,
            top: results.top,
            right: results.right,
            overflow: scroller.scrollHeight - scroller.clientHeight,
            gutter: scroller.offsetWidth - scroller.clientWidth,
            documentOverflow: documentScroll.scrollHeight - documentScroll.clientHeight,
            horizontal: Math.max(scroller.scrollWidth - scroller.clientWidth,
                documentScroll.scrollWidth - documentScroll.clientWidth),
            behavior: getComputedStyle(scroller).scrollBehavior,
            scrollbarColor: getComputedStyle(scroller).scrollbarColor,
            panelOverlap: Math.min(results.right, inspector.right) - Math.max(results.left, inspector.left) > 1 &&
                Math.min(results.bottom, inspector.bottom) - Math.max(results.top, inspector.top) > 1,
        };
    }""")
    assert metrics["overflow"] > 550 and metrics["horizontal"] <= 1, metrics
    assert metrics["documentOverflow"] == 0 and not metrics["panelOverlap"], metrics
    assert metrics["gutter"] >= 8 and metrics["behavior"] == "smooth", metrics
    assert metrics["scrollbarColor"] != "auto", metrics
    toolbar = page.locator(".workbench-head")
    toolbar_top = toolbar.bounding_box()["y"]
    panel_top = panel.bounding_box()["y"]
    scroll_to(page, 0)
    page.mouse.move(280, 400)
    page.mouse.wheel(0, 370)
    page.wait_for_function("() => document.querySelector('.gallery-results').scrollTop >= 300")
    wheel = scroll_top(page)
    assert toolbar.bounding_box()["y"] == toolbar_top and panel.bounding_box()["y"] == panel_top

    scroll_to(page, metrics["overflow"] / 2)
    height = metrics["ownHeight"]
    x = metrics["right"] - metrics["gutter"] / 2
    thumb_y = metrics["top"] + height / 2
    page.mouse.move(x, thumb_y)
    page.mouse.down()
    try:
        page.mouse.move(x, metrics["top"] + height - 1, steps=12)
    finally:
        page.mouse.up()
    page.wait_for_function("""() => {
        const owner = document.querySelector(".gallery-results");
        return owner.scrollHeight - owner.clientHeight - owner.scrollTop <= 2;
    }""", timeout=4000)
    expect(page.locator(".asset-card").last).to_be_in_viewport()
    expect(page.locator(".selection-count")).to_have_text(f"已选择 0 / 全部 {COUNT}")
    return {"gallery_scroll_range_px": metrics["overflow"], "wheel_px": wheel,
            "gallery_track_px": metrics["gutter"], "native_scrollbar_drag": "reached bottom",
            "document_scroll_px": 0, "fixed_toolbar_and_inspector": True}


def action_geometry(card):
    return card.evaluate("""card => {
        const actions = card.querySelector(".asset-actions");
        const meta = card.querySelector(".asset-meta");
        const footer = meta.parentElement;
        return {
            actions: getComputedStyle(actions).opacity,
            meta: getComputedStyle(meta).opacity,
            badge: getComputedStyle(card.querySelector(".card-check")).opacity,
            duration: getComputedStyle(actions).transitionDuration,
            running: actions.getAnimations({subtree: true}).length,
            footer: footer.getBoundingClientRect().toJSON(),
            positions: Array.from(actions.children, node => node.getBoundingClientRect().toJSON()),
        };
    }""")


def check_preview(gallery):
    scroll_to(gallery, 220)
    choices = gallery.locator(".asset-card").evaluate_all("""cards => cards.filter(card => {
        const rect = card.getBoundingClientRect();
        const viewport = card.closest(".gallery-results").getBoundingClientRect();
        return rect.left < 160 && rect.top > viewport.top + 10 && rect.bottom < viewport.bottom - 25;
    }).map(card => card.dataset.assetId)""")
    assert choices, "No visible card with room for a background click"
    card = gallery.locator(f'[data-asset-id="{choices[0]}"]')
    image = card.locator(".asset-preview img")
    gallery.mouse.move(8, 8)
    card.evaluate("""card => {
        window.interactionCard = card;
        card.querySelector(".asset-actions").addEventListener("transitionrun", event => {
            if (event.propertyName === "transform") window.sliderStarted = true;
        });
    }""")
    before_hover = action_geometry(card)
    gallery.mouse.move(*center(image))
    gallery.wait_for_function("() => window.sliderStarted === true")
    gallery.wait_for_function("""() => getComputedStyle(interactionCard.querySelector(".asset-actions")).opacity === "1" &&
        getComputedStyle(interactionCard.querySelector(".asset-meta")).opacity === "0" """)
    after_hover = action_geometry(card)
    assert (before_hover["meta"], before_hover["actions"], before_hover["badge"]) == ("1", "0", "0"), before_hover
    assert (after_hover["meta"], after_hover["actions"], after_hover["badge"]) == ("0", "1", "0"), after_hover
    assert after_hover["duration"] == "0.3s, 0.3s", after_hover
    assert before_hover["footer"] == after_hover["footer"]
    assert all(old["y"] > current["y"] for old, current in zip(before_hover["positions"], after_hover["positions"]))
    assert card.locator(".asset-actions > *").evaluate_all(
        "items => items.map(item => item.dataset.action || item.className)"
    ) == ["edit-asset", "download-asset", "focus-preview", "asset-original"]

    image.click()
    expect(card.locator(".card-check")).to_be_checked()
    assert gallery.evaluate("interactionCard.isConnected")
    expect(gallery.locator("dialog:modal")).to_have_count(0)
    expect(gallery.locator(".selection-count")).to_have_text(f"已选择 1 / 全部 {COUNT}")

    opener = card.locator('[data-action="focus-preview"]')
    modal = gallery.locator("#preview-dialog:modal")
    position = scroll_top(gallery)
    background = center(image)
    opener.click()
    expect(modal).to_be_visible()
    backdrop = modal.bounding_box()
    assert backdrop and background[0] < backdrop["x"], (background, backdrop)
    gallery.mouse.click(*background)
    expect(modal).to_have_count(0)
    expect(card.locator(".card-check")).to_be_checked()

    opener.click()
    expect(modal).to_be_visible()
    gallery.keyboard.press("Escape")
    expect(modal).to_have_count(0)
    expect(opener).to_be_focused()
    assert gallery.evaluate("interactionCard.isConnected")
    assert abs(scroll_top(gallery) - position) <= 1
    return choices[0]


def check_settings(context, gallery, worker, key, section, screenshot=None):
    scroll_to(gallery, 137)
    start = scroll_top(gallery)
    assert start > 0
    current_url = gallery.url
    tab_count = worker.evaluate("async () => (await chrome.tabs.query({})).length")
    gallery.evaluate("window.returnProof = document.querySelector('.gallery-results')")
    launcher = gallery.locator('[data-action="open-settings"][data-value="rename"]' if section else
                               '.workbench-rail [data-action="open-settings"]')
    expect(launcher).to_be_in_viewport()
    launcher.click()
    modal = gallery.get_by_role("dialog", name="图片批量下载设置")
    expect(modal).to_be_visible()
    assert modal.evaluate("panel => getComputedStyle(panel, '::backdrop').backdropFilter") == "blur(5px)"
    settings = gallery.frame_locator(".settings-dialog iframe")
    expect(settings.locator(".settings-heading")).to_be_attached()
    assert worker.evaluate("async () => (await chrome.tabs.query({})).length") == tab_count
    assert gallery.evaluate("returnProof.isConnected")
    gallery_track = gallery.locator(".gallery-results").evaluate("""owner => {
        const style = getComputedStyle(owner);
        return [style.scrollbarColor, style.scrollbarWidth, owner.offsetWidth - owner.clientWidth];
    }""")
    scroller = settings.locator(".settings-scroll")
    clip = scroller.evaluate("""owner => {
        const before = owner.scrollTop;
        const heading = owner.previousElementSibling;
        const top = heading.getBoundingClientRect().top;
        owner.scrollTo({top: 210, behavior: "instant"});
        const boundary = owner.getBoundingClientRect();
        const style = getComputedStyle(owner);
        const result = {scroll: owner.scrollTop, document: document.scrollingElement.scrollTop,
            sameTop: heading.getBoundingClientRect().top === top,
            clear: heading.getBoundingClientRect().bottom <= boundary.top,
            track: [style.scrollbarColor, style.scrollbarWidth, owner.offsetWidth - owner.clientWidth]};
        owner.scrollTo({top: before, behavior: "instant"});
        return result;
    }""")
    assert clip["scroll"] > 0 and clip["document"] == 0 and clip["sameTop"] and clip["clear"], clip
    assert clip["track"] == gallery_track, (clip, gallery_track)
    back = settings.get_by_role("button", name="关闭", exact=True)
    expect(back).to_be_in_viewport()
    if section:
        expect(settings.locator('.settings-nav a[href="#rename"]')).to_have_attribute("aria-current", "location")
        folder = settings.locator('[data-action="save-folder"]')
        folder.fill("隔离回归")
        folder.press("Escape")
    else:
        if screenshot:
            scroller.evaluate('owner => owner.scrollTo({top: 210, behavior: "instant"})')
            gallery.screenshot(path=screenshot)
        back.click()
    expect(modal).to_have_count(0)
    expect(gallery.locator(".settings-dialog")).to_have_count(0)
    assert gallery.url == current_url and worker.evaluate("async () => (await chrome.tabs.query({})).length") == tab_count
    assert gallery.evaluate("chrome.tabs.getCurrent()")["active"]
    expect(gallery.locator(f'[data-asset-id="{key}"] .card-check')).to_be_checked()
    assert abs(scroll_top(gallery) - start) <= 1
    if section:
        assert worker.evaluate("""async () => (
            await chrome.storage.local.get("standaloneSettings")
        ).standaloneSettings.save_folder""") == "隔离回归"
    return start


def check_other_surfaces(context, origin):
    for page_name, viewport in [("popup.html", {"width": 750, "height": 580}),
                                ("sidepanel.html", {"width": 380, "height": 640})]:
        surface = context.new_page()
        try:
            surface.set_viewport_size(viewport)
            surface.goto(origin + "/" + page_name)
            count = len(context.pages)
            surface.get_by_role("button", name="设置", exact=True).click()
            modal = surface.get_by_role("dialog", name="图片批量下载设置")
            expect(modal).to_be_visible()
            frame = surface.frame_locator(".settings-dialog iframe")
            expect(frame.get_by_role("button", name="关闭", exact=True)).to_be_visible()
            expect(frame.locator(".settings-scroll")).to_be_visible()
            assert len(context.pages) == count
            surface.mouse.click(2, 2)
            expect(modal).to_have_count(0)
            assert surface.url == origin + "/" + page_name
        finally:
            surface.close()


def check_filtered_selection(gallery, selected_key):
    query = gallery.locator("#asset-query")
    gallery.evaluate("""() => {
        window.knownSearch = document.querySelector("#asset-query");
        window.knownResults = document.querySelector(".gallery-results");
    }""")
    query.fill(TARGET_LABEL)
    expect(gallery.locator(".asset-card")).to_have_count(1)
    query.fill("")
    expect(gallery.locator(".asset-card")).to_have_count(COUNT)
    expect(gallery.locator(f'[data-asset-id="{selected_key}"] .card-check')).to_be_checked()
    assert gallery.evaluate("knownSearch === document.activeElement && knownResults.isConnected")


def switch_theme(worker):
    return worker.evaluate("""async () => {
        const {standaloneSettings} = await chrome.storage.local.get("standaloneSettings");
        const dark = !standaloneSettings.dark;
        await chrome.storage.local.set({standaloneSettings: {...standaloneSettings, dark}});
        return dark;
    }""")


def expect_queued_theme(page, worker):
    mark = page.evaluate("window.settingsEvents")
    dark = switch_theme(worker)
    page.wait_for_function("old => window.settingsEvents > old", arg=mark)
    assert page.evaluate("""value => document.querySelector(".surface").classList.contains("theme-dark") !== value""", dark)
    return ".theme-dark" if dark else ".theme-light"


def check_selection_during_refresh(gallery, worker):
    scroll_to(gallery, 0)
    card = gallery.locator(".asset-card").first
    thumbnail = card.locator(".asset-preview")
    expect(card.locator(".card-check")).not_to_be_checked()
    x, y = center(thumbnail)
    gallery.evaluate("window.targetDuringDrag = document.querySelector('[data-box-select]')")
    gallery.mouse.move(x - 20, y - 12)
    gallery.mouse.down()
    try:
        gallery.mouse.move(x + 19, y + 12, steps=4)
        new_theme = expect_queued_theme(gallery, worker)
        assert gallery.evaluate("targetDuringDrag.isConnected")
    finally:
        gallery.mouse.up()
    expect(card.locator(".card-check")).to_be_checked()
    expect(gallery.locator(new_theme)).to_be_attached()
    expect(gallery.locator("dialog:modal")).to_have_count(0)


def check_composition_during_refresh(context, gallery, worker):
    query = gallery.locator('[data-action="filter-query"]')
    query.focus()
    gallery.evaluate("""() => {
        window.composingField = document.activeElement;
        document.addEventListener("compositionstart", event => {
            window.nativeComposition = event.isTrusted;
        }, {once:true});
    }""")
    client = context.new_cdp_session(gallery)
    try:
        client.send("Input.imeSetComposition", {"text": TARGET_LABEL[0], "selectionStart": 1, "selectionEnd": 1})
        gallery.wait_for_function("() => window.nativeComposition === true")
        new_theme = expect_queued_theme(gallery, worker)
        assert gallery.evaluate("composingField.isConnected && document.activeElement === composingField")
        expect(gallery.locator(".asset-card")).to_have_count(COUNT)
        client.send("Input.insertText", {"text": TARGET_LABEL})
        expect(query).to_have_value(TARGET_LABEL)
        expect(gallery.locator(".asset-card")).to_have_count(1)
        expect(gallery.locator(new_theme)).to_be_attached()
    finally:
        client.detach()


def exercise(playwright, package, profile, port, screenshot):
    viewport = {"width": 1370, "height": 900}
    profile.mkdir(parents=True)
    (profile / "Local State").write_text(json.dumps({"intl": {"app_locale": "zh-CN"}}), encoding="utf-8")
    context = playwright.chromium.launch_persistent_context(
        profile, channel="msedge", headless=True, viewport=viewport, locale="zh-CN",
        ignore_default_args=["--hide-scrollbars"], args=[
            f"--disable-extensions-except={package}", f"--load-extension={package}", "--no-proxy-server",
            "--lang=zh-CN", "--disable-features=OverlayScrollbar,OverlayScrollbars,FluentOverlayScrollbar",
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ],
    )
    try:
        worker = active_worker(context)
        origin = worker.url.rsplit("/", 1)[0]
        identifier = seed_gallery(worker, f"http://127.0.0.1:{port}")
        gallery = context.pages[0]
        capture_url = origin + "/imagePage.html#" + identifier
        gallery.goto(capture_url)
        expect(gallery.locator("html")).to_have_attribute("lang", "zh-CN")
        expect(gallery.locator(".asset-card")).to_have_count(COUNT)
        gallery.evaluate("""() => {
            window.settingsEvents = 0;
            chrome.storage.onChanged.addListener((changes, area) => {
                if (area === "local" && changes.standaloneSettings) window.settingsEvents++;
            });
        }""")
        wide = check_scroll(gallery)
        key = check_preview(gallery)
        return_scroll = {
            "settings_px": check_settings(context, gallery, worker, key, "", screenshot),
            "rename_px": check_settings(context, gallery, worker, key, "#rename"),
        }
        check_filtered_selection(gallery, key)
        check_selection_during_refresh(gallery, worker)
        check_composition_during_refresh(context, gallery, worker)

        gallery.set_viewport_size({"width": 800, "height": 600})
        gallery.reload()
        expect(gallery.locator(".asset-card")).to_have_count(COUNT)
        narrow = check_scroll(gallery)
        check_other_surfaces(context, origin)
        assert len(context.pages) == 1
        assert not worker.evaluate("chrome.downloads.search({})")
        print(json.dumps({
            "version": worker.evaluate("chrome.runtime.getManifest().version"), "assets": COUNT,
            "desktop_1370x900": wide, "narrow_800x600": narrow, "hover_layout_stable": True,
            "hover_slide_ms": 300, "settings_same_tab_blurred_overlay": True, "settings_on_all_surfaces": True,
            "settings_toolbar_clear_and_scrollbar_matches_gallery": True,
            "filter_keeps_input_scroll_container_and_hidden_selection": True,
            "thumbnail_select": True, "modal_background_inert": True, "escape_restores_focus_and_scroll": True,
            "return_same_tab": return_scroll, "box_selection_during_refresh": True, "ime_during_refresh": True,
        }, ensure_ascii=False))
    finally:
        context.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--screenshot", type=Path)
    options = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="picture-interaction-") as directory, sync_playwright() as browser:
                exercise(browser, options.package.resolve(strict=True), Path(directory) / "profile",
                         server.server_port, options.screenshot)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
