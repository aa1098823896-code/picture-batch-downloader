# 图片批量下载

[English](README.en.md)

一款 Edge 和 Chrome 扩展，用于提取网页图片、动图和视频素材。你可以筛选和预览、保存可获取的原图、批量命名、分目录下载、打包 ZIP，或先裁剪和缩放再保存。淘宝和天猫支持主图、SKU 和详情图分类。

![图库实拍，使用本项目绘制的演示图片](docs/gallery.png)

## 安装

1. 打开 [GitHub Releases](https://github.com/aa1098823896-code/picture-batch-downloader/releases/latest)，下载 `picture-batch-downloader-<版本>.zip` 和 `SHA256SUMS`。
2. 用 `Get-FileHash -Algorithm SHA256`（Windows PowerShell）、`shasum -a 256`（macOS）或 `sha256sum`（Linux）计算 ZIP 的 SHA-256。对上 `SHA256SUMS` 中同名文件的值后，解压到你准备长期保留的目录。
3. 打开 Edge 的 `edge://extensions` 或 Chrome 的 `chrome://extensions`。开启开发人员模式，选择「加载解压缩的扩展」，选中直接包含 `manifest.json` 的目录。可把扩展固定在工具栏。
4. 打开一个含图片的网页，点扩展图标，再点「提取当前页面」。选择一张图片下载，确认浏览器下载记录里有已完成的文件。

安装包已经包含编译好的 WebAssembly 文件，解压后即可加载。扩展清单要求 Chromium 120 或更新，发行包在 Windows 的 Edge 和 Chrome for Testing 上验证。[Edge 加载说明](https://learn.microsoft.com/en-us/microsoft-edge/extensions/getting-started/extension-sideloading) · [Chrome 加载说明](https://developer.chrome.com/docs/extensions/get-started/tutorial/hello-world#load-unpacked)

## 交给 Agent 安装

> 请从 aa1098823896-code/picture-batch-downloader 的最新 GitHub Release 下载安装包，按仓库 AGENTS.md 校验、解压和加载。最后用「提取当前页面」下载一张测试图片，告诉我装上的版本和验证结果。

具备相应浏览器权限的 Agent 可以按标准流程操作。浏览器管理页由用户控制时，Agent 会把已校验的解压目录交给你完成加载。

## 使用

- 打开侧边栏 `Alt + P`，提取当前页面 `Alt + Z`，提取当前窗口 `Alt + X`。这些按键可以在设置里修改。
- 在图库里按分类、格式、尺寸或关键字筛选，通过单张下载、批量下载或 ZIP 保存选中的素材。
- 下载原图取决于网站是否提供可访问的源文件。竞品命名启用后，支持的商品素材会用已识别的商品信息命名。
- 设置里可调整拖拽下载、保存格式、文件名、下载目录和主题。图库的编辑器支持裁剪、旋转、标注、水印、等比缩放和撤销重做。

## 一句话让 AI 适配新网站

从 0.7.3 起，打开设置里的「网站专用规则」，选择网页并描述想要的效果，例如「把规格区的图归到 SKU，保存时加上商品编号」。点「复制给 AI 的指令」，把它交给能操作浏览器的 AI。AI 会检查页面，生成几行规则，试跑检查分类和文件名，再帮你启用。

现有取图、分类和命名能力覆盖的需求，改规则就能生效，省去重新编译或发版。规则保存在当前浏览器配置中，在同一扩展目录升级后继续使用。公开安装包只包含通用功能。给 AI 的规则格式和验收步骤见 [AGENTS.md](AGENTS.md#configure-a-local-website-rule)。

## 从源码构建

构建使用 Rust 与 `wasm-bindgen`。已验证 Rust 1.100.1 与 `wasm-bindgen` 0.2.130。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo test --locked
cargo run --locked --release --bin bundle -- --output ../picture-batch-downloader-unpacked
```

将生成的目录作为扩展加载。`src/` 是 Rust 源码，`extension/` 是 HTML、CSS 及浏览器 API 接入代码，`locales/` 是翻译，`icons/` 是本项目图标。Rust 的第三方库依赖锁定在 `Cargo.lock`，发行包包含许可和声明。

运行浏览器验收需要 Python 3.13、Pillow、Playwright 和本机 Edge。也可以用 `--chrome-for-testing <浏览器程序路径>` 跑主要验收用例。

```sh
python -m pip install -r tests/requirements.txt
python tests/browser_check.py ../picture-batch-downloader-unpacked --channel msedge
python tests/interaction_check.py ../picture-batch-downloader-unpacked
python tests/drag_check.py ../picture-batch-downloader-unpacked
python tests/source_check.py ../picture-batch-downloader-unpacked
python tests/site_rules_check.py ../picture-batch-downloader-unpacked
```

维护者可以用 `python tools/package_release.py ../picture-batch-downloader-unpacked ../release` 生成 ZIP、SHA-256 校验文件和第三方许可声明。生成许可声明需要 Rust 工具链的 `rust-docs` 组件。

在安装浏览器验收依赖后，可以用 `python tools/build_icons.py ../reproduced-icons` 重新生成浅色和深色图标。

## 权限与许可

扩展使用网页访问权限读取当前页或当前窗口的素材，使用下载权限把文件保存到浏览器的下载目录。对于需要来源信息的素材站点，下载请求只在所需范围内添加来源。设置与临时提取结果由浏览器本地保存。点选「百度搜图」会打开百度并传递所选图片地址。

项目原创源码与图标按 [MIT](LICENSE) 发布。发行包内的依赖沿用各自的许可。
