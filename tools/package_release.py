"""Create the release ZIP and its checksum from a clean Rust bundle."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


ROOT = Path(__file__).resolve().parents[1]
NOTICE_NAMES = ("LICENSE", "UNLICENSE", "COPYRIGHT", "NOTICE")


def dependency_notices(wasm):
    metadata = subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", "wasm32-unknown-unknown",
        "--manifest-path", str(ROOT / "Cargo.toml"),
    ], encoding="utf-8")
    packages = sorted(json.loads(metadata)["packages"], key=lambda package: (package["name"], package["version"]))
    index = ["Cargo dependencies installed with the release build\n"]
    documents = {}
    for package in packages:
        directory = Path(package["manifest_path"]).parent
        if any(prefix.encode("utf-8") in wasm for prefix in (str(directory), directory.as_posix())):
            raise ValueError(f"The compiled runtime contains a local source path for {package['name']}")
        if package["source"] is None:
            continue
        if not package["source"].startswith("registry+"):
            raise ValueError(f"Review the license for the non-registry dependency {package['name']}")
        crate = f"{package['name']}-{package['version']}"
        entries = sorted(path for path in directory.iterdir()
                         if path.is_file() and path.name.upper().startswith(NOTICE_NAMES))
        if package.get("license_file"):
            license_file = directory / package["license_file"]
            if license_file not in entries:
                entries.append(license_file)
        if not entries:
            raise ValueError(f"No license or notice files found for {crate}")
        index.append(f"{crate}: {package['license'] or 'See the included license file'}")
        for path in entries:
            documents[f"licenses/cargo/{crate}/{path.name}"] = path.read_bytes()
    index.append("\nRust standard library notices: Rust-stdlib.html\n")
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], encoding="utf-8").strip())
    rust_notice = sysroot / "share/doc/rust/COPYRIGHT-library.html"
    if not rust_notice.is_file():
        raise FileNotFoundError("Install the release toolchain's rust-docs component to include its standard library notices")
    documents["licenses/Rust-stdlib.html"] = rust_notice.read_bytes()
    documents["licenses/INDEX.txt"] = "\n".join(index).encode("utf-8")
    return documents


def package(bundle, output):
    manifest = json.loads((bundle / "manifest.json").read_text(encoding="utf-8"))
    version = manifest["version"]
    if not re.fullmatch(r"\d+(?:\.\d+){2,3}", version):
        raise ValueError(f"Invalid extension version {version!r}")
    bootstrap = (bundle / "browser.js").read_text(encoding="utf-8")
    runtimes = set(re.findall(r'\./(runtime-[0-9a-f]{16})/bindings\.js', bootstrap))
    if len(runtimes) != 1:
        raise ValueError("The browser bootstrap must refer to one compiled runtime")
    runtime, = runtimes
    wasm = (bundle / runtime / "bindings_bg.wasm").read_bytes()
    if ((bundle / "app.wasm").exists() or (bundle / "shortcuts.js").exists()
            or not (bundle / runtime / "bindings.js").is_file()
            or not wasm.startswith(b"\0asm")):
        raise ValueError("Use a clean bundle from the Rust build command")

    payloads = {}
    for path in bundle.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(bundle)
        parts = relative.parts
        shipped = (
            len(parts) == 1 and (relative.name == "manifest.json" or relative.suffix in {".js", ".css", ".html", ".png"})
            or len(parts) == 2 and parts[0] == runtime and parts[1] in {"bindings.js", "bindings_bg.wasm"}
            or len(parts) == 3 and parts[0] == "_locales" and parts[2] == "messages.json"
        )
        if not shipped:
            raise ValueError(f"Unexpected file in the release bundle: {relative.as_posix()}")
        payloads[relative.as_posix()] = path.read_bytes()
    payloads["LICENSE"] = (ROOT / "LICENSE").read_bytes()
    payloads.update(dependency_notices(wasm))
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"picture-batch-downloader-{version}.zip"
    checksums = output / "SHA256SUMS"
    if checksums.exists():
        raise FileExistsError(checksums)
    with ZipFile(archive, "x") as zip_file:
        for name, data in sorted(payloads.items()):
            entry = ZipInfo(name)
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            zip_file.writestr(entry, data, compress_type=ZIP_DEFLATED, compresslevel=9)
    with ZipFile(archive) as zip_file:
        if zip_file.testzip() is not None:
            raise ValueError("The written release ZIP failed verification")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    with checksums.open("x", encoding="utf-8", newline="\n") as file:
        file.write(f"{digest}  {archive.name}\n")
    return archive


if __name__ == "__main__":
    arguments = argparse.ArgumentParser(description=__doc__)
    arguments.add_argument("bundle", type=Path)
    arguments.add_argument("output", type=Path)
    options = arguments.parse_args()
    print(package(options.bundle.resolve(strict=True), options.output.resolve()))
