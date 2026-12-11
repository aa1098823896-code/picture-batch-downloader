import {ready, start_editor} from "./browser.js";
ready.then(start_editor).catch(error => {
    document.getElementById("editor-status").textContent = error?.message || String(error);
});
