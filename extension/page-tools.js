(() => {
    const runtime = chrome.runtime;
    const marker = "__pictureDownloaderPageTools";
    if (globalThis[marker] === runtime) return;
    globalThis[marker] = runtime;
    globalThis.__pictureDownloaderShortcutRuntime = runtime;
    let settings;
    let updated = false;
    let floating;
    let toolbar;
    let hovered;
    let leave;
    const position = {capture: true, passive: true};
    const word = (key, fallback) => chrome.i18n.getMessage(key) || fallback;
    const shortcuts = [["scan_page", "scan-page"], ["scan_window", "scan-window"], ["open_panel", "open-panel"]];
    const editable = "input,textarea,select,[role='textbox'],[role='combobox']";

    document.addEventListener("keydown", event => {
        if (globalThis[marker] !== runtime || settings?.shortcuts_enabled !== true ||
            !event.isTrusted || event.defaultPrevented || event.isComposing || event.keyCode === 229 ||
            event.repeat || !event.altKey || event.ctrlKey || event.shiftKey || event.metaKey ||
            event.getModifierState("AltGraph") || document.designMode === "on") return;
        const binding = shortcuts.find(([key]) => settings.shortcuts?.[key] === event.code);
        if (!binding || event.composedPath().some(node =>
            node instanceof Element && (node.isContentEditable || node.matches(editable)))) return;
        event.preventDefault();
        try {
            runtime.sendMessage({type: "standalone:shortcut", command: binding[1]}).catch(() => {});
        } catch {
            // The extension may have been reloaded since this page opened.
        }
    });

    function send(message, trigger) {
        if (globalThis[marker] !== runtime) return;
        runtime.sendMessage(message).then(response => {
            if (!response?.ok && trigger.isConnected) trigger.title = response?.error || word("pageOperationFailed", "操作没有完成");
        }).catch(() => {});
    }

    function controls(id, buttons, style) {
        const host = document.createElement("picture-downloader-tools");
        host.id = id;
        host.setAttribute("style", "all:initial!important;position:fixed!important;z-index:2147483646!important;pointer-events:none!important;" + style);
        const root = host.attachShadow({mode: "open"});
        const css = document.createElement("style");
        css.textContent = `
            .tools { display:flex;gap:4px;padding:4px;border-radius:11px;background:${settings?.dark ? "#272842" : "#f7f5ff"};
                border:1px solid ${settings?.dark ? "#6e6399" : "#bdb0ea"};font:12px system-ui;pointer-events:none;
                box-shadow:0 3px 12px #1a16462e; }
            button { width:max-content;min-height:27px;padding:2px 8px;pointer-events:auto;cursor:pointer;
                color:${settings?.dark ? "#f2ecff" : "#342164"};background:transparent;border:0;border-radius:7px;font:inherit; }
            button:hover,button:focus-visible { color:white;background:#6749c7; }
        `;
        const list = document.createElement("div");
        list.className = "tools";
        for (const [label, action] of buttons) {
            const button = document.createElement("button");
            button.type = "button";
            button.textContent = label;
            button.addEventListener("click", event => {
                if (!event.isTrusted) return;
                event.preventDefault();
                event.stopPropagation();
                action(button);
            });
            list.append(button);
        }
        root.append(css, list);
        document.documentElement.append(host);
        return host;
    }

    function closeToolbar() {
        clearTimeout(leave);
        toolbar?.remove();
        toolbar = hovered = null;
    }

    function enter(event) {
        if (!settings?.page_hover_tools || !event.isTrusted || event.buttons || event.pointerType === "touch") return;
        if (event.target === toolbar) {
            clearTimeout(leave);
            return;
        }
        const image = event.composedPath()[0];
        if (!(image instanceof HTMLImageElement) || image === hovered) return;
        closeToolbar();
        const bounds = image.getBoundingClientRect();
        const url = image.currentSrc || image.src;
        if (bounds.width < 56 || bounds.height < 56 || !/^(https?:\/\/|data:image\/)/.test(url)) return;
        const card = image.closest("[id^='item_id_']");
        const action = mode => button => send({
            type: "standalone:page-asset", mode, url, tag: "img", card_key: card?.id || "",
        }, button);
        hovered = image;
        toolbar = controls("picture-downloader-image-actions", [
            [word("edit", "编辑"), action("edit")], [word("download", "下载"), action("files")],
            [word("saveAs", "另存为"), action("save_as")], [word("baiduSearch", "百度搜图"), action("search")],
        ], `top:${Math.max(4, bounds.top + 4)}px!important;left:${Math.max(4, Math.min(innerWidth - 228, bounds.left + 4))}px!important;`);
    }

    function exit(event) {
        if (event.target === hovered || event.target === toolbar) {
            clearTimeout(leave);
            leave = setTimeout(closeToolbar, 140);
        }
    }

    function rebuildTools() {
        closeToolbar();
        floating?.remove();
        floating = null;
        document.removeEventListener("pointerover", enter, position);
        document.removeEventListener("pointerout", exit, position);
        window.removeEventListener("scroll", closeToolbar, position);
        if (settings?.page_hover_tools) {
            document.addEventListener("pointerover", enter, position);
            document.addEventListener("pointerout", exit, position);
            window.addEventListener("scroll", closeToolbar, position);
        }
        if (window === top && settings?.page_extract_button && document.documentElement) {
            floating = controls("picture-downloader-extract-button",
                [[word("extractImages", "提取图片"), button => send({type: "standalone:page-extract"}, button)]],
                "right:12px!important;bottom:24% !important;");
        }
    }

    window.addEventListener("dragstart", closeToolbar, position);
    window.addEventListener("pagehide", closeToolbar);
    function apply(incoming) {
        const previous = settings;
        settings = incoming;
        if (!previous || ["page_hover_tools", "page_extract_button", "dark"].some(key => previous[key] !== settings?.[key])) {
            rebuildTools();
        }
    }
    chrome.storage.onChanged.addListener((changes, area) => {
        if (area !== "local" || !changes.standaloneSettings) return;
        updated = true;
        apply(changes.standaloneSettings.newValue);
    });
    chrome.storage.local.get("standaloneSettings").then(values => {
        if (!updated) apply(values.standaloneSettings);
    }).catch(() => {});
})();
