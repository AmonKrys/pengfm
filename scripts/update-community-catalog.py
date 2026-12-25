#!/usr/bin/env python3
"""Verify a stable published release; edit only the existing linked PengFM entry."""
import hashlib
import json
from datetime import datetime, timezone
from pathlib import Path
import re
import sys
import tarfile
import tempfile
import tomllib
import urllib.request

REPO = "AmonKrys/pengfm"
API = "https://api.github.com/repos/" + REPO


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fetch(url):
    return urllib.request.urlopen(urllib.request.Request(
        url, headers={"User-Agent": "PengFM-catalog-update"}), timeout=60)


def get_json(url):
    with fetch(url) as r:
        return json.load(r)


def entry(entries):
    found = [m for m in entries if m.get("id") == "pengfm"]
    require(len(found) == 1, "Expected exactly one PengFM entry")
    return found[0]


def replace_entry(text, old, new):
    decoder = json.JSONDecoder()
    matches = []
    for match in re.finditer(r'\{\s*"id"\s*:\s*"pengfm"', text):
        value, end = decoder.raw_decode(text, match.start())
        if value == old:
            matches.append((match.start(), end))
    require(len(matches) == 1, "Cannot locate unique linked entry")
    start, end = matches[0]
    indent = text[text.rfind("\n", 0, start)+1:start]
    require(not indent.strip(), "Unsupported JSON layout")
    output = text[:start] + json.dumps(new, ensure_ascii=False, indent=2).replace("\n", "\n"+indent) + text[end:]
    expected = json.loads(text)
    expected["linked"][expected["linked"].index(old)] = new
    require(json.loads(output) == expected, "Unexpected changes outside PengFM")
    return output


def published_utc(release):
    stamp = release.get("published_at")
    require(isinstance(stamp, str) and bool(stamp), "Missing release published_at")
    try:
        when = datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    except ValueError:
        raise ValueError("Invalid release published_at") from None
    require(when.tzinfo is not None, "Release published_at needs a timezone")
    return when.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def metadata(version, repo_root):
    catalog = repo_root / "catalog.json"
    current = entry(json.loads(catalog.read_text(encoding="utf-8"))["mods"])
    require(current["version"] == version, "Current catalog version mismatch")
    require(current["library"] == "libpengfm.so" and current["license"] == "GPL-3.0-or-later", "Current catalog metadata mismatch")
    return current


def prepare(version, root, repo_root=None):
    require(re.fullmatch(r"\d+\.\d+\.\d+", version), "Stable x.y.z version required")
    p = root / "catalog.json"
    text = p.read_text(encoding="utf-8")
    doc = json.loads(text)
    old = entry(doc["linked"])
    require(old["library"] == "libpengfm.so", "Unexpected catalog library")
    require(tuple(map(int, version.split("."))) > tuple(map(int, old["version"].split("."))), "Version must increase")
    tag = "v" + version
    ref = get_json(f"{API}/git/ref/tags/{tag}")["object"]
    for _ in range(5):
        if ref["type"] == "commit":
            break
        require(ref["type"] == "tag", "Invalid tag target")
        ref = get_json(f"{API}/git/tags/{ref['sha']}")["object"]
    require(ref["type"] == "commit" and re.fullmatch("[0-9a-f]{40}", ref["sha"]), "Invalid release commit")
    commit = ref["sha"]
    release = get_json(f"{API}/releases/tags/{tag}")
    require(release["tag_name"] == tag and not release["draft"] and not release["prerelease"], "Stable published release required")
    asset_name = f"pengfm-{tag}-linux-x86_64.tar.gz"
    assets = [a for a in release["assets"] if a["name"] == asset_name and a["state"] == "uploaded"]
    require(len(assets) == 1, "Archive missing or duplicated")
    asset = assets[0]
    digest = asset.get("digest") or ""
    require(re.fullmatch("sha256:[0-9a-f]{64}", digest), "Missing asset SHA-256")
    require(0 < asset["size"] <= 128*1024*1024, "Unexpected size")
    raw = f"https://raw.githubusercontent.com/{REPO}/{commit}"
    source = entry(get_json(raw+"/catalog.json")["mods"])
    require(source["version"] == version and source["library"] == old["library"] and source["license"] == "GPL-3.0-or-later", "Source mismatch")
    for name in ("Cargo.toml", "mod.toml", "Cargo.lock"):
        with fetch(raw+"/"+name) as r:
            manifest = tomllib.loads(r.read().decode())
        if name == "Cargo.lock":
            actual = next(x["version"] for x in manifest["package"] if x["name"] == "pengfm")
        elif name == "Cargo.toml":
            actual = manifest["package"]["version"]
        else:
            actual = manifest["version"]
            require(manifest["enabled"] is False and manifest["library"] == old["library"], "Source mod.toml mismatch")
        require(actual == version, "Manifest version mismatch: " + name)
    url = f"https://github.com/{REPO}/releases/download/{tag}/{asset_name}"
    require(asset["browser_download_url"] == url, "Unexpected asset URL")
    with tempfile.TemporaryDirectory() as tmp:
        archive = Path(tmp)/asset_name
        h = hashlib.sha256()
        count = 0
        with fetch(url) as r, archive.open("wb") as out:
            while chunk := r.read(1024*1024):
                count += len(chunk)
                require(count <= asset["size"], "Oversized download")
                h.update(chunk)
                out.write(chunk)
        require(count == asset["size"] and h.hexdigest() == digest[7:], "Asset size or hash mismatch")
        with tarfile.open(archive, "r:gz") as t:
            members = {}
            for m in t:
                k = m.name.removeprefix("./")
                require(not k.startswith("/") and ".." not in Path(k).parts and (m.isfile() or m.isdir()), "Unsafe archive")
                if m.isfile():
                    require(k not in members, "Duplicate archive file")
                    members[k] = m
            for k in ("mod.toml", "libpengfm.so", "LICENSE", "THIRD_PARTY_NOTICES.md"):
                require(k in members and members[k].size > 0, "Missing "+k)
            require(members["mod.toml"].size < 65536, "Oversized manifest")
            manifest = tomllib.loads(t.extractfile(members["mod.toml"]).read().decode())
            require(manifest["version"] == version and manifest["enabled"] is False and manifest["library"] == old["library"], "Packaged manifest mismatch")
    current = metadata(version, repo_root or Path(__file__).resolve().parents[1])
    require(current["license"] == source["license"], "Current catalog license mismatch")
    updated = dict(old)
    for k in ("version", "summary", "description", "hotkeys", "notes"):
        updated[k] = current[k]
    updated["updated"] = published_utc(release)
    updated["notes"] = updated["notes"].replace(" Source-only until a matching verified prebuilt is released.", "")
    updated["source"] = f"https://github.com/{REPO}/tree/{commit}"
    updated["prebuilt"] = dict(repo=REPO, tag=tag, asset=asset_name, sha256=digest[7:], size=count)
    result = replace_entry(text, old, updated)
    parsed = json.loads(result)
    for key in ("id", "name", "library"):
        require(sum(m.get(key) == updated[key] for m in parsed["mods"]+parsed["linked"]) == 1, "Duplicate PengFM "+key)
    p.write_text(result, encoding="utf-8")
    print(f"PengFM {old['version']} -> {version}: {commit}; SHA-256 {digest[7:]}; {count} bytes")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: update-community-catalog.py VERSION CATALOG_ROOT")
    prepare(sys.argv[1], Path(sys.argv[2]).resolve())
