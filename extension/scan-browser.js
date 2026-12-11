// Chrome serializes this function before running it in an isolated content world.
export function observeDocument(plan, wanted) {
    const limit = 2_500;
    const maxUrl = 128_000;
    const elements = [];
    const cardByElement = new Map();

    function resolve(value) {
        if (typeof value !== "string" || !value.trim() || value.length > maxUrl) return "";
        try {
            const url = new URL(value, document.baseURI);
            return ["http:", "https:", "data:", "blob:"].includes(url.protocol) ? url.href : "";
        } catch {
            return "";
        }
    }

    function selectorList(selectors) {
        return selectors.filter(selector => {
            try {
                document.querySelector(selector);
                return typeof selector === "string" && Boolean(selector);
            } catch {
                return false;
            }
        });
    }

    const cards = selectorList(plan.cards || []);
    const [titleSelector] = selectorList(plan.card_title ? [plan.card_title] : []);
    if (cards.length) {
        for (const [index, element] of Array.from(document.querySelectorAll(cards.join(",")))
            .slice(0, limit).entries()) {
            const link = element.matches("a[href]") ? element : element.querySelector("a[href]");
            const titleNode = titleSelector ? element.querySelector(titleSelector) : null;
            const title = titleNode?.getAttribute("data-product-title") || titleNode?.getAttribute("title") ||
                titleNode?.textContent || link?.getAttribute("title") || "";
            cardByElement.set(element, {
                key: element.id || element.getAttribute("data-item-id") ||
                    element.getAttribute("data-itemid") || element.getAttribute("data-product-id") ||
                    element.getAttribute("data-id") || "",
                href: resolve(link?.getAttribute("href")),
                title: title.trim().slice(0, 240),
                index,
            });
        }
    }
    const selectors = (plan.selectors || []).filter(item => selectorList([item.selector]).length);
    const siteRule = plan.site_rule;
    const siteSelectors = [];
    const siteRuleErrors = [];
    let siteAttribute = "";
    if (siteRule && window === window.top && location.origin === siteRule.origin &&
        (location.pathname === siteRule.path || location.pathname.startsWith(siteRule.path.endsWith("/") ? siteRule.path : `${siteRule.path}/`))) {
        siteAttribute = siteRule.image_attr;
        for (const item of siteRule.selectors) {
            if (selectorList([item.selector]).length) siteSelectors.push(item);
            else siteRuleErrors.push(item.key);
        }
    }

    function parentCard(element) {
        if (!cardByElement.size) return undefined;
        for (let current = element; current; current = current.parentElement) {
            const card = cardByElement.get(current);
            if (card) return card;
        }
        return undefined;
    }

    function srcset(value) {
        if (!value) return [];
        // The URL comes before its width or density. Base64 data URLs stay whole.
        return (value.match(/(?:data:[^\s]+|[^\s,]+)(?:\s+\d+(?:\.\d+)?[wx])?(?:\s*,|$)/g) || [])
            .map(entry => entry.trim().replace(/,\s*$/, "").split(/\s+/)[0]);
    }

    function backgrounds(value) {
        return Array.from((value || "").matchAll(/url\(\s*(?:"([^"]+)"|'([^']+)'|([^)\s]+))\s*\)/g),
            match => match[1] ?? match[2] ?? match[3]);
    }

    function labelOf(element, sku) {
        const neighborText = neighbor => neighbor &&
            !neighbor.matches("script,style,link,meta,template,img,video,source") ? neighbor.textContent : null;
        const possibilities = [
            element.getAttribute("data-label"),
            element.getAttribute("alt"),
            element.getAttribute("title"),
            element.getAttribute("aria-label"),
        ];
        if (sku) {
            possibilities.push(neighborText(element.nextElementSibling), neighborText(element.parentElement?.nextElementSibling));
        }
        return (possibilities.find(value => value && value.trim() && value.length <= 240) || "").trim();
    }

    const media = "img,video,svg image,video source,picture source";
    const lazyAttributes = [
        "data-src", "data-original", "data-lazy-src", "data-ks-lazyload", "data-lazy",
        "data-actualsrc", "data-original-src", "data-echo", "data-image", "data-cover",
    ];
    const observed = new Set();
    function add(element, backgroundOnly = false) {
        if (elements.length >= limit || observed.has(element)) return;
        const values = [];
        if (!backgroundOnly) {
            if (siteAttribute && element.hasAttribute(siteAttribute) &&
                siteSelectors.some(rule => element.closest(rule.selector))) {
                values.push(element.getAttribute(siteAttribute));
            }
            for (const name of lazyAttributes) values.push(element.getAttribute(name));
            values.push(element.currentSrc, element.getAttribute("src"), element.getAttribute("href"),
                element.getAttribute("xlink:href"));
            values.push(...srcset(element.getAttribute("data-srcset")), ...srcset(element.getAttribute("srcset")));
        }
        values.push(...backgrounds(element.style?.backgroundImage));
        if (backgroundOnly || element.hasAttribute("style")) {
            values.push(...backgrounds(getComputedStyle(element).backgroundImage));
        }
        const candidates = Array.from(new Set(values.map(resolve).filter(Boolean))).slice(0, 12);
        if (!candidates.length) return;
        const card = parentCard(element);
        if (wanted && (!candidates.includes(wanted.url) || wanted.card_key && card?.key !== wanted.card_key)) return;
        observed.add(element);
        const source = element.localName === "source" ? element.parentElement : element;
        const width = source?.naturalWidth || source?.videoWidth || 0;
        const height = source?.naturalHeight || source?.videoHeight || 0;
        const responsive = source?.hasAttribute("srcset") || source?.parentElement?.localName === "picture";
        const matches = selectors.filter(rule => element.closest(rule.selector)).map(rule => rule.key);
        for (const rule of siteSelectors) if (element.closest(rule.selector)) matches.push(rule.key);
        elements.push({
            candidates,
            tag: backgroundOnly ? "background" : source?.localName,
            width: Math.min(width, 65_535),
            height: Math.min(height, 65_535),
            measured_url: width && height && !responsive ? resolve(source.currentSrc) : "",
            matches,
            card,
            label: labelOf(element, matches.includes("sku") || matches.includes("site_sku")),
            poster: resolve(source?.getAttribute("poster")),
            x_in_article: plan.x_media && Boolean(element.closest("article")),
        });
    }

    if (wanted) {
        const container = wanted.card_key && document.getElementById(wanted.card_key) || document;
        const selector = wanted.tag === "video" ? "video,video source" : "img,svg image";
        for (const element of container.querySelectorAll(selector)) {
            add(element);
            if (elements.length) break;
        }
        return {url: location.href, title: document.title, elements};
    }

    for (const element of document.querySelectorAll(media)) {
        add(element);
        if (elements.length >= limit) break;
    }
    if (siteAttribute) {
        for (const element of document.querySelectorAll(`[${siteAttribute}]`)) {
            if (siteSelectors.some(rule => element.closest(rule.selector))) add(element);
            if (elements.length >= limit) break;
        }
    }
    // CSS backgrounds may never appear in an image tag. Bound computed-style reads.
    const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_ELEMENT);
    for (let i = 0, element; i < 1_800 && elements.length < limit && (element = walker.nextNode()); i++) {
        if (!observed.has(element) && !element.matches("script,style,link,meta,template")) add(element, true);
    }

    const resources = performance.getEntriesByType("resource")
        .filter(entry => ["img", "image", "video", "audio"].includes(entry.initiatorType) ||
            /\.(?:png|jpe?g|webp|gif|avif|bmp|ico|svg|mp4|m4v|mov|webm)(?:[\/?.#_&]|$)/i.test(entry.name))
        .slice(-limit).map(entry => resolve(entry.name)).filter(Boolean);

    const structured = [];
    let remaining = 1_000_000;
    for (const script of document.querySelectorAll('script[type="application/json"],script[type="application/ld+json"]')) {
        const text = script.textContent.trim();
        if (text && text.length <= remaining) {
            structured.push(text);
            remaining -= text.length;
        }
        if (!remaining || structured.length >= 24) break;
    }
    const x_post_links = plan.x_media ? Array.from(document.querySelectorAll("article time"))
        .map(time => resolve(time.closest("a[href]")?.getAttribute("href"))).filter(Boolean) : [];
    return {url: location.href, title: document.title, elements, resources, structured, x_post_links, site_rule_errors: siteRuleErrors};
}

export async function prepareDocument(plan) {
    const ready = item => Array.from(document.querySelectorAll(item.ready)).some(image =>
        ["data-src", "data-original", "src", "srcset"].some(name => {
            const value = image.getAttribute(name);
            return value && !value.startsWith("data:");
        }));
    const missing = plan.reveal.filter(item => !ready(item));
    if (!missing.length) return;

    const position = {left: scrollX, top: scrollY, behavior: "instant"};
    const settle = async item => {
        const end = performance.now() + plan.wait_ms;
        do {
            if (ready(item)) return;
            await new Promise(resolve => setTimeout(resolve, 50));
        } while (performance.now() < end);
    };
    try {
        const switcher = Array.from(document.querySelectorAll(plan.section))
            .find(button => plan.section_labels.includes(button.textContent.trim()));
        if (switcher && missing.some(item => !document.querySelector(item.anchor))) {
            switcher.click();
            await new Promise(resolve => setTimeout(resolve, 50));
        }
        for (const item of missing) {
            const anchor = document.querySelector(item.anchor);
            if (anchor && !ready(item)) {
                anchor.scrollIntoView({block: "center", behavior: "instant"});
                await settle(item);
            }
        }
    } finally {
        scrollTo(position);
    }
}

export function readXEvidence() {
    const reader = globalThis.__pictureDownloaderXEvidence;
    return typeof reader === "function" ? reader() : [];
}

export function matchDraggedLink(wanted) {
    function normalize(value) {
        if (typeof value !== "string" || !value.trim() || value.startsWith("#")) return "";
        try {
            const address = new URL(value, document.baseURI);
            if (!["http:", "https:"].includes(address.protocol) || address.username || address.password) return "";
            address.hash = "";
            return address.href;
        } catch {
            return "";
        }
    }
    const expected = normalize(wanted);
    if (!expected) return "";
    const facebook = location.hostname === "facebook.com" || location.hostname.endsWith(".facebook.com");
    const anchors = document.querySelectorAll(facebook ? "a[href],a[data-ploi]" : "a[href]");
    for (const anchor of anchors) {
        const address = (facebook && normalize(anchor.getAttribute("data-ploi"))) || normalize(anchor.getAttribute("href"));
        if (address === expected) return expected;
    }
    return "";
}
