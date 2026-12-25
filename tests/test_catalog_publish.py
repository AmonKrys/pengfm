"""Offline tests for the catalog updater and submission guards."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


update = load("update-community-catalog")
submit = load("submit-community-pr")
VERSION = "0.5.3"
COMMIT = "a" * 40
OLD = {"id": "pengfm", "name": "PengFM", "version": "0.4.1", "library": "libpengfm.so",
       "updated": "2026-12-23T19:44:19Z"}
SOURCE = dict(OLD, version=VERSION, license="GPL-3.0-or-later",
              summary="Local music", description="Offline", hotkeys="RB/LB",
              notes="No F9 binding. Source-only until a matching verified prebuilt is released.")
OTHER = {"id": "other", "name": "Other", "library": "libother.so"}
MANIFEST = b'version = "0.5.3"\nenabled = false\nlibrary = "libpengfm.so"\n'


def archive(manifest=MANIFEST):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as t:
        for name, data in {"mod.toml": manifest, "libpengfm.so": b"fake test binary",
                           "LICENSE": b"test", "THIRD_PARTY_NOTICES.md": b"test"}.items():
            item = tarfile.TarInfo("./" + name)
            item.size = len(data)
            t.addfile(item, io.BytesIO(data))
    return stream.getvalue()


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.path = self.root / "catalog.json"
        self.original = json.dumps({"mods": [OTHER], "linked": [OLD]}, indent=2) + "\n"
        self.path.write_text(self.original)
        self.main = dict(SOURCE, summary="Local music radio",
                         notes="Updated notice. No F9 binding. Source-only until a matching verified prebuilt is released.")
        self.source_root = self.root / "source"
        self.source_root.mkdir()
        (self.source_root / "catalog.json").write_text(json.dumps({"mods": [self.main]}))
        self.payload = archive()
        self.asset_url = "https://github.com/AmonKrys/pengfm/releases/download/v0.5.3/pengfm-v0.5.3-linux-x86_64.tar.gz"

    def mock_fetch(self, url):
        if url.endswith("/git/ref/tags/v0.5.3"):
            value = {"object": {"type": "commit", "sha": COMMIT}}
        elif url.endswith("/releases/tags/v0.5.3"):
            value = {"tag_name": "v0.5.3", "draft": False, "prerelease": False,
                     "published_at": "2026-12-23T22:27:41-03:00",
                     "assets": [{"name": "pengfm-v0.5.3-linux-x86_64.tar.gz", "state": "uploaded",
                                 "size": len(self.payload), "digest": "sha256:" + hashlib.sha256(self.payload).hexdigest(),
                                 "browser_download_url": self.asset_url}]}
        elif url.endswith("/catalog.json"):
            value = {"mods": [SOURCE]}
        elif url.endswith("/Cargo.toml"):
            return io.BytesIO(b'[package]\nversion = "0.5.3"\n')
        elif url.endswith("/Cargo.lock"):
            return io.BytesIO(b'[[package]]\nname = "pengfm"\nversion = "0.5.3"\n')
        elif url.endswith("/mod.toml"):
            return io.BytesIO(MANIFEST)
        elif url == self.asset_url:
            return io.BytesIO(self.payload)
        else:
            raise AssertionError(url)
        return io.BytesIO(json.dumps(value).encode())

    def test_updates_only_pengfm_and_pins_release(self):
        with patch.object(update, "fetch", self.mock_fetch):
            update.prepare(VERSION, self.root, self.source_root)
        doc = json.loads(self.path.read_text())
        self.assertEqual(doc["mods"], [OTHER])
        m = doc["linked"][0]
        self.assertEqual(m["version"], VERSION)
        self.assertEqual(m["updated"], "2026-12-24T01:27:41Z")
        self.assertTrue(m["source"].endswith(COMMIT))
        self.assertEqual(m["summary"], "Local music radio")
        self.assertEqual(m["notes"], "Updated notice. No F9 binding.")
        self.assertEqual(m["prebuilt"]["size"], len(self.payload))
        self.assertEqual(m["prebuilt"]["sha256"], hashlib.sha256(self.payload).hexdigest())
        self.assertNotIn("Source-only", m["notes"])

    def test_rejects_mismatched_current_catalog_without_edit(self):
        bad = self.root / "bad-source"
        bad.mkdir()
        (bad / "catalog.json").write_text(json.dumps({"mods": [dict(self.main, version="0.5.2")]}))
        with patch.object(update, "fetch", self.mock_fetch):
            with self.assertRaisesRegex(ValueError, "Current catalog version mismatch"):
                update.prepare(VERSION, self.root, bad)
        self.assertEqual(self.path.read_text(), self.original)

    def test_missing_release_date_rejected_without_edit(self):
        def no_date(url):
            if url.endswith("/releases/tags/v0.5.3"):
                value = json.loads(self.mock_fetch(url).read())
                del value["published_at"]
                return io.BytesIO(json.dumps(value).encode())
            return self.mock_fetch(url)
        with patch.object(update, "fetch", no_date):
            with self.assertRaisesRegex(ValueError, "Missing release published_at"):
                update.prepare(VERSION, self.root, self.source_root)
        self.assertEqual(self.path.read_text(), self.original)

    def test_wrong_packaged_version_rejected_without_edit(self):
        self.payload = archive(MANIFEST.replace(b"0.5.3", b"0.5.2"))
        with patch.object(update, "fetch", self.mock_fetch):
            with self.assertRaisesRegex(ValueError, "Packaged manifest mismatch"):
                update.prepare(VERSION, self.root, self.source_root)
        self.assertEqual(self.path.read_text(), self.original)

    def test_corrupt_download_rejected_without_edit(self):
        def corrupt(url):
            if url == self.asset_url:
                return io.BytesIO(b"x" * len(self.payload))
            return self.mock_fetch(url)
        with patch.object(update, "fetch", corrupt):
            with self.assertRaisesRegex(ValueError, "hash mismatch"):
                update.prepare(VERSION, self.root, self.source_root)
        self.assertEqual(self.path.read_text(), self.original)

    def test_refuses_downgrade_without_network(self):
        with patch.object(update, "fetch", side_effect=AssertionError("network")):
            with self.assertRaisesRegex(ValueError, "Version must increase"):
                update.prepare("0.4.0", self.root, self.source_root)

    def test_refuses_duplicate_linked_entries(self):
        self.path.write_text(json.dumps({"mods": [OTHER], "linked": [OLD, OLD]}))
        with patch.object(update, "fetch", side_effect=AssertionError("network")):
            with self.assertRaisesRegex(ValueError, "exactly one"):
                update.prepare(VERSION, self.root, self.source_root)

    def test_submit_requires_secret_before_network(self):
        with patch.dict(submit.os.environ, {"GTAHUB_TOKEN": ""}):
            with patch.object(submit, "api", side_effect=AssertionError("network")):
                with self.assertRaisesRegex(ValueError, "Configure GTAHUB_TOKEN"):
                    submit.submit(VERSION, self.root)


if __name__ == "__main__":
    unittest.main()
