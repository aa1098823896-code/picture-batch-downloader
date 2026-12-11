# Installing Picture Batch Downloader

- Use the [latest release](https://github.com/aa1098823896-code/picture-batch-downloader/releases/latest). Download the `picture-batch-downloader-<version>.zip` asset and `SHA256SUMS`. Read the matching checksum line and compare it to the SHA-256 of the downloaded bytes before loading the extension.
- Extract to a persistent folder for the requested Edge or Chrome profile. Select the directory containing `manifest.json` in the browser's **Load unpacked** dialog. If the browser keeps that dialog under the user's control, give them the full extracted path and which button to use.
- Verify the loaded version in the extension manager. On a page the user chooses, use **Extract current page**, save an image, and check the completed browser download and file. Report separately if you could verify only the downloaded package or only the loaded version.
- Use the project's checked-in source and documented Rust build only when the user wants a source build. The released package already contains the compiled runtime.
