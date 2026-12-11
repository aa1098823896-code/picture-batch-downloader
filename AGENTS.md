# Installing Picture Batch Downloader

- Use the [latest release](https://github.com/aa1098823896-code/picture-batch-downloader/releases/latest). Download the `picture-batch-downloader-<version>.zip` asset and `SHA256SUMS`. Read the matching checksum line and compare it to the SHA-256 of the downloaded bytes before loading the extension.
- Extract to a persistent folder for the requested Edge or Chrome profile. Select the directory containing `manifest.json` in the browser's **Load unpacked** dialog. If the browser keeps that dialog under the user's control, give them the full extracted path and which button to use.
- Verify the loaded version in the extension manager. On a page the user chooses, use **Extract current page**, save an image, and check the completed browser download and file. Report separately if you could verify only the downloaded package or only the loaded version.
- Use the project's checked-in source and documented Rust build only when the user wants a source build. The released package already contains the compiled runtime.

## Configure a local website rule

- Use Settings → Local website rules on version 0.7.3 or later. Select a representative webpage already open in the browser. Inspect the page in place and express the requirement with one JSON rule when the available fields cover it. Save and test the rule through the installed extension. If a request needs a missing general capability, explain that gap before proposing a source change or rebuild.
- Set `origin` to the exact HTTP or HTTPS origin, including a nondefault port. `path`, when present, is a prefix at a path-segment boundary and defaults to `/`. The longest matching path wins on the same origin. Use at least one of `main`, `sku`, or `detail` with a CSS selector matching an image or its container. An image matching multiple selectors takes the first category in this order: `sku`, `detail`, `main`. The extension still collects other accessible images normally.
- Set `image_attr` only when a matched element has a `data-` attribute holding a preferred image URL, for example `data-full-image`. This works for an image or a matched element with the URL on the element itself. Normal image addresses are still available when that attribute is absent.
- Optionally set `id` to `query:parameterName` or `path` for the last nonempty path segment. Product IDs can contain letters, numbers, hyphens, and underscores. `filename` customizes the matched assets and accepts `{name}`, `{index}`, `{category}`, `{title}`, `{id}`, `{label}`, `{date}`, and `{ext}`. Set `id` when using `{id}`. A rule filename takes precedence over the general filename template and controls any ID or timestamp explicitly. Category folders and output-format settings still apply.
- Expand **Try and enable AI rule**, enter the JSON in **AI-generated rule**, and select **Try rule**. Check the categories, counts, and filename examples against the selected page. Fix the draft and try again if the result differs from the request. Then select **Enable rule**, verify it in **Enabled website rules**, and extract the page normally to check the result. If the browser controls require the user, give them the JSON and tell them where to paste and try it.
- Keep private rules in browser settings. The following example uses a reserved sample domain. Store any real site's rule through the settings page.

```json
{
  "origin": "https://sample.example.test", "path": "/products/",
  "main": ".cover img", "sku": ".variants img", "detail": ".description img",
  "id": "query:code", "filename": "{id}_{category}_{index}.{ext}"
}
```
