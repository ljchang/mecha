#!/usr/bin/env python3
"""Packs the sign-in window's extension (mecha-vault/disk/window) as Chrome
installs one: `own-pages.crx`, with `id` beside it.

    scripts/vault/pack-window-extension.py

Run after a change to its files; `site::window::tests` fails until then. It is
signed with a key made here and thrown away, so each packing has a new id, and
the policy that installs it names that id. The signature proves nothing to us:
what keeps the file is that only root can write where it is installed. Its
files are stored and not compressed, so that a test can find them in it."""

import base64, hashlib, io, json, pathlib, struct, subprocess, tempfile, zipfile

here = pathlib.Path(__file__).resolve().parents[2] / "mecha-vault/disk/window"


def openssl(*args, data=None):
    return subprocess.run(["openssl", *args], input=data, check=True, capture_output=True).stdout


def number(n):
    out = b""
    while n > 127:
        out, n = out + bytes([n & 127 | 128]), n >> 7
    return out + bytes([n])


def field(at, data):  # one length-delimited protobuf field
    return number(at << 3 | 2) + number(len(data)) + data


with tempfile.TemporaryDirectory() as work:
    key = pathlib.Path(work) / "key.pem"
    key.write_bytes(openssl("genrsa", "2048"))
    public = openssl("rsa", "-in", str(key), "-pubout", "-outform", "DER")
    digest = hashlib.sha256(public).digest()[:16]
    manifest = {
        "manifest_version": 3,
        "name": "mecha: the site's own pages",
        "version": "1",
        "minimum_chrome_version": "120",
        "permissions": ["declarativeNetRequest"],
        "host_permissions": ["http://127.0.0.1/*"],
        "background": {"service_worker": "own-pages.js"},
        "declarative_net_request": {
            "rule_resources": [{"id": "own", "enabled": True, "path": "rules.json"}]
        },
    }
    packed = io.BytesIO()
    with zipfile.ZipFile(packed, "w", zipfile.ZIP_STORED) as z:
        for name, data in [
            ("manifest.json", json.dumps(manifest, indent=2).encode()),
            ("own-pages.js", (here / "own-pages.js").read_bytes()),
            ("rules.json", (here / "rules.json").read_bytes()),
        ]:
            z.writestr(zipfile.ZipInfo(name), data)
    signed = field(1, digest)
    body = b"CRX3 SignedData\0" + struct.pack("<I", len(signed)) + signed + packed.getvalue()
    signature = openssl("dgst", "-sha256", "-sign", str(key), data=body)
    header = field(2, field(1, public) + field(2, signature)) + field(10000, signed)
    crx = b"Cr24" + struct.pack("<II", 3, len(header)) + header + packed.getvalue()

(here / "own-pages.crx").write_bytes(crx)
name = "".join(chr(ord("a") + int(c, 16)) for c in digest.hex())
(here / "id").write_text(name)
print(f"{name}: {len(crx)} bytes")
