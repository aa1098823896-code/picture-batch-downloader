# Picture Batch Downloader

[简体中文](README.md)

An Edge and Chrome extension for collecting, filtering, editing, and downloading images and other page media. Save accessible originals or export a selection as a ZIP. Taobao and Tmall product images are grouped into covers, SKU variants, and description images.

![The gallery displaying original demo illustrations](docs/gallery.png)

## Install

1. From the [latest GitHub Release](https://github.com/aa1098823896-code/picture-batch-downloader/releases/latest), download `picture-batch-downloader-<version>.zip` and `SHA256SUMS`.
2. Compare the archive's SHA-256 with its entry in `SHA256SUMS`, then extract it to a folder you intend to keep. Use `Get-FileHash -Algorithm SHA256` in PowerShell, `shasum -a 256` on macOS, or `sha256sum` on Linux.
3. Open `edge://extensions` or `chrome://extensions`, turn on Developer mode, and select **Load unpacked**. Choose the folder that directly contains `manifest.json`.
4. On a page with images, open the extension, choose **Extract current page**, and save one image. Confirm that the file appears in the browser's downloads.

The package includes the compiled WebAssembly. It uses Manifest V3 and requires Chromium 120 or later. The release was tested in Edge and Chrome for Testing on Windows. [Edge instructions](https://learn.microsoft.com/en-us/microsoft-edge/extensions/getting-started/extension-sideloading) · [Chrome instructions](https://developer.chrome.com/docs/extensions/get-started/tutorial/hello-world#load-unpacked)

For an installation agent, give it this repository URL and ask it to follow [AGENTS.md](AGENTS.md). The browser's extension controls may require the user's participation in the final load step.

## Adapt a website with one request to AI

Starting in 0.7.3, open **Local website rules** in Settings, choose a page, and describe how its images should be grouped and named. Copy the instructions to an AI agent with access to your browser. It can inspect the page, create a short rule, preview the groups and example filenames, then enable it. A rule takes effect on the next extraction with the installed build.

Rules stay in the current browser profile and survive upgrades in the same extension folder. The public package distributes the shared features. See [the agent guide](AGENTS.md#configure-a-local-website-rule) for the rule format and verification steps.

Build and test commands are in the [main README](README.md#从源码构建). The project's original code and icons use the [MIT license](LICENSE). Dependencies retain their respective licenses. Site access is used to collect and fetch assets. The optional Baidu image search sends the selected image URL to Baidu.
