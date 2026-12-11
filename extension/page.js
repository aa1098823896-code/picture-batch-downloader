import {ready, start_gallery} from "./browser.js";
ready.then(start_gallery).catch(error => {
    document.getElementById("status").textContent = error?.message || String(error);
});
