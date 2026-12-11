import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import {test} from "node:test";
import {dirname, resolve} from "node:path";
import {pathToFileURL} from "node:url";

const image = {width: 160, height: 90};
const modulePath = process.env.PICTURE_WASM_PATH;
assert.ok(modulePath, "Set PICTURE_WASM_PATH to the bundled bindings_bg.wasm");
const bindingsPath = pathToFileURL(resolve(dirname(modulePath), "bindings.js"));
const {initSync, request_core, editor_core_geometry} = await import(bindingsPath);
initSync({module: await readFile(modulePath)});
const editor = (action, fields) => request_core({op: "editor", action, ...fields});

test("browser bindings apply a crop, keep aspect ratio, and share the Rust history", () => {
    const filename = "商品详情/主图_01_100000000002_20261210-120000.jpg";
    editor("open", {size: image, filename});
    const [x, y, width, height] = editor_core_geometry(2, 100, 50, 20, 10);
    const cropped = editor("crop", {x, y, width, height});
    assert.deepEqual(cropped.size, {width:80, height:40});
    assert.equal(editor_core_geometry(3, 40, 0, 0, 0)[0], 20);
    assert.deepEqual(editor("resize", {size:{width:40,height:20}}).size, {width:40,height:20});
    assert.deepEqual(editor("undo").size, cropped.size);
    assert.equal(editor("redo").active, 2);
    assert.equal(editor("export",{format:"png"}).filename, filename.replace(/jpg$/, "png"));
    editor("undo");
    assert.equal(editor("rotate",{angle:90}).can_redo, false);
    assert.equal(editor("reset").active, 0);
    for (const invalid of ["../photo.jpg", "C:/photo.jpg", "\\photo.jpg", "//photo.jpg", "COM¹.png"]) {
        editor("open",{size:image,filename:invalid});
        assert.throws(() => editor("export",{format:"jpeg"}), /文件名/);
    }
});
