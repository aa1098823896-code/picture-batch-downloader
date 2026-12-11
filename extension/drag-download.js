(() => {
    const runtime = chrome.runtime;
    const marker = "__pictureDownloaderDragRuntime";
    if (globalThis[marker] === runtime) return;
    globalThis[marker] = runtime;

    const settingsKey = "standaloneSettings", legacyKey = "STORAGE_APP_CONFIG";
    const dragType = "application/x-picture-batch-drag";
    const rules = /* drag stylesheet */ null;
    const lazy = ["data-src", "data-original", "data-lazy-src", "data-ks-lazyload", "data-lazy",
        "data-actualsrc", "data-original-src", "data-echo", "data-image", "data-cover"];
    const label = (key, fallback) => chrome.i18n.getMessage(key) || fallback;
    let enabled = false, dark = false, revision = 0, active, notice, armedVideo, pressed;
    let styles;

    function finish(item = active) {
        if (!item || item !== active) return;
        active = undefined;
        clearTimeout(item.show);
        clearTimeout(item.timeout);
        item.host?.remove();
    }
    function clearNotice() {
        notice?.host.remove();
        clearTimeout(notice?.timeout);
        notice = undefined;
    }
    function releaseVideo() {
        if (armedVideo?.getAttribute("draggable") === "true") armedVideo.removeAttribute("draggable");
        armedVideo = undefined;
    }
    function reset() {
        finish();
        clearNotice();
        releaseVideo();
        pressed = undefined;
    }
    async function readSettings() {
        const epoch = ++revision;
        const values = await chrome.storage.local.get([settingsKey, legacyKey]);
        if (epoch !== revision) return;
        const settings = values[settingsKey];
        enabled = (settings?.drag_download ?? values[legacyKey]?.Dragdownload) !== false;
        dark = settings?.dark === true;
        if (!enabled) reset();
    }
    chrome.storage.onChanged.addListener((changes, area) => {
        if (area === "local" && (changes[settingsKey] || changes[legacyKey])) readSettings().catch(reset);
    });
    readSettings().catch(reset);

    function address(value, node, allowData = false) {
        if (!value?.trim() || value.startsWith("#") || value.length > 128_000) return "";
        if (allowData && value.startsWith("data:image/")) return value;
        if (value.length > 8192) return "";
        try {
            const url = new URL(value, node.baseURI);
            if (!/^https?:$/.test(url.protocol) || url.username || url.password) return "";
            url.hash = "";
            return url.href;
        } catch { return ""; }
    }
    function select(event) {
        const path = event.composedPath();
        const media = path.find(node => node instanceof HTMLImageElement || node instanceof HTMLVideoElement);
        if (media) return media;
        const link = path.find(node => node instanceof HTMLAnchorElement);
        return link && (Array.from(link.querySelectorAll("img,video")).find(node => {
            const rect = node.getBoundingClientRect();
            return rect.width && rect.height && event.clientX >= rect.left && event.clientX < rect.right &&
                event.clientY >= rect.top && event.clientY < rect.bottom;
        }) || link);
    }
    function request(node) {
        const type = "standalone:drag-download";
        const tag = node.localName;
        if (tag === "a") {
            const alternate = /(^|\.)facebook\.com$/i.test(location.hostname) && node.getAttribute("data-ploi");
            const url = address(alternate || "", node) || address(node.getAttribute("href"), node);
            return url ? {type, tag, url} : undefined;
        }
        const image = tag === "img";
        const current = address(node.currentSrc, node, image);
        const extra = image ? lazy.map(name => node.getAttribute(name)) :
            Array.from(node.querySelectorAll("source[src]"), source => source.getAttribute("src"));
        const candidates = [...new Set([current, node.getAttribute("src"), ...extra]
            .map(value => address(value, node, image)).filter(Boolean))].slice(0, 12);
        const url = image && (!current || current.startsWith("data:")) ?
            candidates.find(value => !value.startsWith("data:")) || candidates[0] : candidates[0];
        const key = node.closest('[id^="item_id_"]')?.id;
        return url ? {type, tag, url, candidates, card_key: /^item_id_\d{1,24}$/.test(key || "") ? key : "",
            label: (node.getAttribute("alt") || node.getAttribute("title") || "").slice(0, 240)} : undefined;
    }

    function element(tag, name, text = "") {
        const node = document.createElement(tag);
        node.className = name;
        node.textContent = text;
        return node;
    }
    function surface(card, kind, position) {
        styles ??= new CSSStyleSheet();
        if (!styles.cssRules.length) styles.replaceSync(rules);
        const host = document.createElement("div");
        host.dataset.pictureBatchDrag = kind;
        for (const [property, value] of Object.entries(position)) host.style.setProperty("--picture-drag-" + property, value);
        const shadow = host.attachShadow({mode: "closed"});
        shadow.adoptedStyleSheets = [styles];
        shadow.append(card);
        document.documentElement.append(host);
        return host;
    }
    function placement({x, y, dx, dy}) {
        const clamp = (position, extent, panel) => Math.max(12, Math.min(position, extent - panel - 12));
        const w = Math.min(232, Math.max(1, innerWidth - 24));
        const h = Math.min(136, Math.max(1, innerHeight - 24));
        const side = Math.abs(dx) > Math.abs(dy);
        const left = side ? (dx > 0 ? x + 80 : x - 80 - w) : x - w / 2;
        const top = side ? y - h / 2 : (dy >= 0 ? y + 80 : y - 80 - h);
        return {left: clamp(left, innerWidth, w) + "px", top: clamp(top, innerHeight, h) + "px", width: w + "px"};
    }
    function report(result) {
        if (active || !enabled || document.hidden) return;
        clearNotice();
        const message = result?.ok ? label("downloadSubmitted", "已提交下载") :
            String(result?.error || label("downloadNotStarted", "下载未启动，请重试")).slice(0, 160);
        const card = element("div", "card notice" + (dark ? " dark" : ""), message);
        card.setAttribute("role", "status");
        const host = surface(card, "notice", {right: "18px", bottom: "18px", "max-width": "calc(100vw - 36px)"});
        notice = {host, timeout: setTimeout(clearNotice, result?.ok ? 1200 : 3000)};
    }
    function show(item) {
        if (item !== active || item.start.defaultPrevented) { finish(item); return; }
        const card = element("div", "card drop" + (dark ? " dark" : ""));
        card.setAttribute("role", "status");
        const icon = element("span", "download-icon", "↓");
        icon.setAttribute("aria-hidden", "true");
        const close = element("button", "close", "×");
        close.type = "button";
        close.setAttribute("aria-label", label("closeDragPanel", "关闭"));
        close.addEventListener("click", event => { if (event.isTrusted) reset(); });
        card.append(icon, element("strong", "", label("dragHeading", "拖到这里下载")),
            element("small", "", label("dragPrompt", "放开鼠标下载")), close);
        card.addEventListener("dragover", event => {
            if (item !== active || !event.isTrusted || !event.dataTransfer?.types.includes(dragType)) return;
            event.preventDefault();
            event.stopPropagation();
            event.dataTransfer.dropEffect = "copy";
            card.dataset.over = "";
        });
        card.addEventListener("dragleave", event => { if (!card.contains(event.relatedTarget)) delete card.dataset.over; });
        card.addEventListener("drop", event => {
            if (item !== active || !event.isTrusted || event.dataTransfer?.getData(dragType) !== item.id) return;
            event.preventDefault();
            event.stopPropagation();
            finish(item);
            releaseVideo();
            try { runtime.sendMessage(item.message).then(report, () => report()); }
            catch { report(); }
        });
        item.host = surface(card, "target", placement(item));
    }

    document.addEventListener("mousedown", event => {
        if (!enabled || !event.isTrusted || event.button !== 0 || event.defaultPrevented) return;
        pressed = {x: event.clientX, y: event.clientY};
        releaseVideo();
        const video = event.target;
        if (video instanceof HTMLVideoElement && !video.hasAttribute("draggable") && request(video)) {
            armedVideo = video;
            video.draggable = true;
        }
    }, true);
    document.addEventListener("dragstart", event => {
        if (!enabled || !event.isTrusted || event.defaultPrevented || !runtime.id || !event.dataTransfer) return;
        const node = select(event);
        const message = node && request(node);
        if (!message) return;
        finish();
        clearNotice();
        const id = crypto.getRandomValues(new Uint32Array(4)).join("-");
        event.dataTransfer.setData(dragType, id);
        const {x, y} = pressed ?? {x: event.clientX, y: event.clientY};
        const item = {id, start: event, message, x, y, dx: event.clientX - x, dy: event.clientY - y};
        item.show = setTimeout(() => show(item), 150);
        item.timeout = setTimeout(() => { finish(item); releaseVideo(); }, 25_000);
        active = item;
    }, true);
    const aim = event => {
        if (!event.isTrusted || !active || active.host || !(event.clientX || event.clientY)) return;
        const dx = event.clientX - active.x, dy = event.clientY - active.y;
        if (Math.abs(dx) + Math.abs(dy) < 3) return;
        Object.assign(active, {dx, dy});
    };
    document.addEventListener("drag", aim, true);
    document.addEventListener("dragover", aim, true);
    document.addEventListener("dragend", () => { finish(); releaseVideo(); pressed = undefined; }, true);
    document.addEventListener("mouseup", () => { releaseVideo(); pressed = undefined; }, true);
    document.addEventListener("keydown", event => { if (event.isTrusted && event.key === "Escape") reset(); }, true);
    window.addEventListener("blur", reset);
    window.addEventListener("pagehide", reset);
})();
