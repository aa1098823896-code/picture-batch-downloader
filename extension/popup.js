import {ready, start_popup} from "./browser.js";
ready.then(start_popup).catch(error => {
    document.getElementById("status").textContent = error?.message || String(error);
});
