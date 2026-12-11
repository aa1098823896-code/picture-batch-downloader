import {ready, install_worker_helpers, worker_error, worker_event, worker_message} from "./browser.js";
import {matchDraggedLink, observeDocument, prepareDocument, readXEvidence} from "./scan-browser.js";

const worker = ready.then(() => install_worker_helpers({matchDraggedLink, observeDocument, prepareDocument, readXEvidence}));
const event = (type, data) => worker.then(() => worker_event(type, data)).catch(console.error);

function respond(pending, reply) {
    pending.then(reply, error => worker.then(
        () => reply(worker_error(error)),
        () => reply({ok: false, error: error?.message || String(error)}),
    ));
    return true;
}

chrome.runtime.onMessage.addListener((message, sender, reply) => {
    if (sender.id !== chrome.runtime.id || typeof message?.type !== "string") return;
    if (message.type === "standalone:shortcut" && message.command === "open-panel") {
        if (!Number.isInteger(sender.tab?.id) || !/^https?:\/\//.test(sender.tab.url || "")) return;
        try {
            // Side panel opening must happen in the gesture's synchronous call stack.
            return respond(chrome.sidePanel.open({windowId: sender.tab.windowId}).then(() => ({ok: true})), reply);
        } catch (error) {
            return respond(Promise.reject(error), reply);
        }
    }
    if (!message.type.startsWith("standalone:") && !["openimagePage", "openAllimagePage"].includes(message.type)) return;
    return respond(worker.then(() => worker_message(message, sender)), reply);
});
chrome.runtime.onInstalled.addListener(() => event("installed"));
chrome.runtime.onStartup.addListener(() => event("startup"));
chrome.tabs.onRemoved.addListener(id => event("tab-removed", id));
chrome.contextMenus.onClicked.addListener((info, tab) => event("menu", [info, tab]));
chrome.storage.onChanged.addListener((changes, area) => event("storage", [changes, area]));
