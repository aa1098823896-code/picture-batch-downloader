"""Check scoped media request headers in a disposable Edge or Chromium profile."""

import argparse
import base64
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright


SOURCE = "www.pixiv.net"
MEDIA = "i.pximg.net"
ORDINARY = "ordinary-media.test"
RACE = "/img-original/a+(b).png?probe=a.*"
REDIRECT = "/img-original/redirect.png"
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a9x0AAAAASUVORK5CYII="
)


def certificate(folder):
    """Create a one-use local certificate without installing it in a trust store."""
    cert_path, key_path = folder / "fixture.pem", folder / "fixture-key.pem"
    hosts = (SOURCE, MEDIA, ORDINARY)
    if os.name == "nt":
        syntax = r"""
using namespace System.Security.Cryptography
using namespace System.Security.Cryptography.X509Certificates
$ErrorActionPreference = 'Stop'
$key = [RSA]::Create(2048)
$request = [CertificateRequest]::new(
    'CN=Local extension test', $key, [HashAlgorithmName]::SHA256, [RSASignaturePadding]::Pkcs1
)
$names = [SubjectAlternativeNameBuilder]::new()
foreach ($name in __NAMES__) { $names.AddDnsName($name) }
$request.CertificateExtensions.Add($names.Build())
$certificate = $request.CreateSelfSigned(
    [DateTimeOffset]::UtcNow.AddMinutes(-5), [DateTimeOffset]::UtcNow.AddMinutes(60)
)
@{
    pem = $certificate.ExportCertificatePem()
    key = $key.ExportPkcs8PrivateKeyPem()
    pin = [Convert]::ToBase64String([SHA256]::HashData($key.ExportSubjectPublicKeyInfo()))
} | ConvertTo-Json -Compress
"""
        syntax = syntax.replace("__NAMES__", ", ".join(f"'{host}'" for host in hosts))
        generated = json.loads(subprocess.check_output(
            ["pwsh", "-NoProfile", "-NonInteractive", "-Command", syntax], text=True,
        ))
        cert_path.write_text(generated["pem"], encoding="ascii")
        key_path.write_text(generated["key"], encoding="ascii")
        return cert_path, key_path, generated["pin"]

    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        "-subj", "/CN=Local extension test",
        "-addext", "subjectAltName=" + ",".join(f"DNS:{host}" for host in hosts),
        "-keyout", str(key_path), "-out", str(cert_path),
    ], check=True, capture_output=True)
    key_text = subprocess.check_output(["openssl", "x509", "-in", str(cert_path), "-pubkey", "-noout"])
    key_der = subprocess.check_output(["openssl", "pkey", "-pubin", "-outform", "DER"], input=key_text)
    digest = subprocess.check_output(["openssl", "dgst", "-sha256", "-binary"], input=key_der)
    return cert_path, key_path, base64.b64encode(digest).decode("ascii")


class Fixture:
    def __init__(self, folder):
        self.records = []
        self.lock = threading.Lock()
        self.first_asset = threading.Event()
        self.release_asset = threading.Event()

        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                return

            def do_GET(self):
                host = self.headers.get("Host", "").split(":")[0]
                referer = self.headers.get("referer")
                with fixture.lock:
                    first = host == MEDIA and self.path == RACE and not any(
                        item[:2] == (MEDIA, RACE) for item in fixture.records
                    )
                    fixture.records.append((host, self.path, referer, self.headers.get("cookie")))
                if first:
                    fixture.first_asset.set()
                    fixture.release_asset.wait(15)
                if host == MEDIA and self.path == REDIRECT:
                    self.send_response(302)
                    self.send_header("Location", f"https://{ORDINARY}/redirected.png")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                if host == MEDIA and first and referer != f"https://{SOURCE}/":
                    self.reply(403, "text/plain", b"wrong origin")
                    return
                if host == MEDIA or self.path == "/redirected.png":
                    self.reply(200, "image/png", PNG)
                    return
                self.reply(200, "text/html", b"<!doctype html><title>Public fixture</title>")

            def reply(self, status, content_type, body):
                self.send_response(status)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cert_path, key_path, self.pin = certificate(folder)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert_path, key_path)
        self.server.socket = tls.wrap_socket(self.server.socket, server_side=True)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.release_asset.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()

    def host_rules(self):
        port = self.server.server_port
        mapped = [f"MAP {host}:443 127.0.0.1:{port}" for host in (SOURCE, MEDIA, ORDINARY)]
        return ",".join([*mapped, "MAP * ~NOTFOUND", "EXCLUDE 127.0.0.1"])


def check(context, fixture):
    worker = next(iter(context.service_workers), None)
    if worker is None:
        worker = context.wait_for_event("serviceworker", timeout=10_000)
    extension_url = "chrome-extension://" + urlsplit(worker.url).netloc
    context.add_cookies([{
        "name": "fixture_session", "value": "local-test", "url": f"https://{MEDIA}/",
        "secure": True, "sameSite": "None",
    }])
    control = context.new_page()
    control.goto(f"https://{MEDIA}/cookie-control")
    assert any(item[:2] == (MEDIA, "/cookie-control") and item[3] == "fixture_session=local-test"
               for item in fixture.records), fixture.records
    control.close()
    documented_source = context.new_page()
    documented_source.goto(f"https://{SOURCE}/artworks/1?private=test#preview")
    ordinary = context.new_page()
    ordinary.goto(f"https://{ORDINARY}/post")
    page = context.new_page()
    page.goto(extension_url + "/settings.html")
    result = page.evaluate(
        """async ({actualSource, race, redirect}) => {
            const {ready, request_core, source_blob_api} = await import(chrome.runtime.getURL("browser.js"));
            await ready;
            const assets = [
                {id:"approved",name:"cover.png",url:race,source_url:actualSource,mime:"image/png"},
                {id:"ordinary",name:"again.png",url:race,source_url:"https://ordinary-media.test/post",mime:"image/png"},
                {id:"redirect",name:"next.png",url:redirect,source_url:actualSource,mime:"image/png"},
            ];
            const {entries} = request_core({op:"downloads", assets, settings:{}, mode:"files", now_ms:0});
            const load = entry => source_blob_api(entry)
                .then(blob => ({size:blob.size,type:blob.type}), error => ({error:error.message}));
            window.fixtureCalls = {entries, load};
            window.approvedDownload = load(entries[0]);
            return entries;
        }""",
        {
            "actualSource": documented_source.url,
            "race": f"https://{MEDIA}{RACE}#fragment",
            "redirect": f"https://{MEDIA}{REDIRECT}",
        },
    )
    assert result[0].get("request") == {"referer": f"https://{SOURCE}/"}, result
    assert result[1].get("request") is None, result
    assert result[2].get("request") == {"referer": f"https://{SOURCE}/"}, result
    assert fixture.first_asset.wait(8), page.evaluate("""Promise.race([
        window.approvedDownload, new Promise(resolve => setTimeout(() => resolve("pending"), 800))
    ])""")
    try:
        rules = page.evaluate("chrome.declarativeNetRequest.getSessionRules()")
        assert len(rules) == 1, rules
        # Issue the same URL from an ordinary tab while the extension's rule is live.
        ordinary.evaluate(
            """url => fetch(url, {mode:"no-cors",credentials:"omit",referrerPolicy:"origin"})""",
            f"https://{MEDIA}{RACE}",
        )
        page.evaluate("() => { window.ordinaryDownload = fixtureCalls.load(fixtureCalls.entries[1]); }")
    finally:
        fixture.release_asset.set()
    assert page.evaluate("window.approvedDownload") == {"size": len(PNG), "type": "image/png"}, fixture.records
    assert page.evaluate("window.ordinaryDownload") == {"size": len(PNG), "type": "image/png"}, fixture.records
    redirected = page.evaluate("fixtureCalls.load(fixtureCalls.entries[2])")
    assert "error" in redirected, redirected
    assert page.evaluate("chrome.declarativeNetRequest.getSessionRules()") == []

    requested = [item for item in fixture.records if item[1] in (RACE, REDIRECT, "/redirected.png")]
    assert requested == [
        (MEDIA, RACE, f"https://{SOURCE}/", None),
        (MEDIA, RACE, f"https://{ORDINARY}/", None),
        (MEDIA, RACE, None, None),
        (MEDIA, REDIRECT, f"https://{SOURCE}/", None),
    ], requested
    return {"requests": requested, "remaining_session_rules": 0, "refused_redirect": redirected["error"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="Built unpacked extension directory")
    parser.add_argument("--channel", choices=("msedge", "chromium"), default="msedge")
    args = parser.parse_args()
    package = args.package.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="lumen-source-check-") as path:
        root = Path(path)
        with Fixture(root) as fixture, sync_playwright() as playwright:
            context = playwright.chromium.launch_persistent_context(
                str(root / "profile"), channel=args.channel, headless=True,
                args=[
                    f"--disable-extensions-except={package}",
                    f"--load-extension={package}",
                    "--disable-background-networking", "--disable-quic", "--no-proxy-server",
                    "--host-resolver-rules=" + fixture.host_rules(),
                    "--ignore-certificate-errors-spki-list=" + fixture.pin,
                ],
            )
            try:
                result = check(context, fixture)
            finally:
                context.close()
    print(json.dumps({"channel": args.channel, **result}, ensure_ascii=False))


if __name__ == "__main__":
    main()
