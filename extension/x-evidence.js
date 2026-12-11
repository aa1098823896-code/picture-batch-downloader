(() => {
    if (Object.hasOwn(globalThis, "__pictureDownloaderXEvidence")) return;
    const responses = [];
    const maxBytes = 1_200_000;
    const mediaOperations = new Set([
        "TweetDetail", "TweetResultByRestId", "UserTweets", "UserTweetsAndReplies", "UserMedia",
        "SearchTimeline", "HomeTimeline", "HomeLatestTimeline", "ListLatestTweetsTimeline",
    ]);
    function isMediaResponse(address) {
        try {
            const url = new URL(address, location.href);
            const parts = url.pathname.split("/");
            return url.origin === location.origin && parts[1] === "i" && parts[2] === "api" &&
                parts[3] === "graphql" && mediaOperations.has(parts[5]);
        } catch {
            return false;
        }
    }
    function keep(text) {
        if (typeof text !== "string" || !text.length || text.length > maxBytes ||
            (!text.includes('"media_url_https"') && !text.includes('"video_info"'))) return;
        responses.push(text);
        while (responses.length > 6) responses.shift();
    }
    Object.defineProperty(globalThis, "__pictureDownloaderXEvidence", {value: () => responses.slice()});

    const fetchPage = globalThis.fetch;
    globalThis.fetch = function (...args) {
        const pending = Reflect.apply(fetchPage, this, args);
        if (isMediaResponse(args[0]?.url ?? args[0])) {
            pending.then(async response => {
                if (response.ok && response.headers.get("content-type")?.includes("json") &&
                    Number(response.headers.get("content-length")) <= maxBytes) {
                    keep(await response.clone().text());
                }
            }).catch(() => {});
        }
        return pending;
    };

    const open = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function (method, url, ...args) {
        const result = Reflect.apply(open, this, [method, url, ...args]);
        if (isMediaResponse(url)) {
            this.addEventListener("load", () => {
                try {
                    if (this.status === 200 && Number(this.getResponseHeader("content-length")) <= maxBytes) {
                        keep(this.responseType === "json" ? JSON.stringify(this.response) : this.responseText);
                    }
                } catch {
                    return;
                }
            }, {once: true});
        }
        return result;
    };
})();
