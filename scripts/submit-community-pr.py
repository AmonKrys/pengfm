#!/usr/bin/env python3
"""Push only to Krys's fork and propose a PR; never force-push or merge the PR."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

HOST = "https://git.gtahub.st"
UPSTREAM = "pengvin-community/pengvin-community-mods"
FORK = "Krys/pengvin-community-mods"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def api(path, token, payload=None, method=None):
    req = urllib.request.Request(HOST+"/api/v1/"+path,
        data=None if payload is None else json.dumps(payload).encode(),
        headers={"Authorization": "token "+token, "Accept": "application/json",
                 "Content-Type": "application/json", "User-Agent": "PengFM-catalog"},
        method=method)
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            return None
    try:
        with urllib.request.build_opener(NoRedirect()).open(req, timeout=60) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"GTA HUB API HTTP {e.code}: {path}") from None


def enable_maintainer_edits(pr, token):
    if pr.get("allow_maintainer_edit"):
        return
    updated = api(f"repos/{UPSTREAM}/pulls/{pr['number']}", token,
                  {"allow_maintainer_edit": True}, method="PATCH")
    require(updated.get("allow_maintainer_edit") is True,
            "Could not enable maintainer edits on the existing PR")


def submit(version, root):
    require(re.fullmatch(r"\d+\.\d+\.\d+", version), "Invalid version")
    token = os.environ.get("GTAHUB_TOKEN", "")
    require(bool(token), "Configure GTAHUB_TOKEN first")
    branch = "update/pengfm-v"+version
    user = api("user", token)
    require(user["login"].casefold() == "krys", "Unexpected GTA HUB token owner")
    fork = api("repos/"+FORK, token)
    require(fork["full_name"].casefold() == FORK.casefold() and fork.get("fork"), "Expected existing fork")
    require((fork.get("parent") or {}).get("full_name", "").casefold() == UPSTREAM.casefold(), "Unexpected fork parent")
    def git(*args, env=None):
        return subprocess.check_output(["git", "-C", str(root), *args], env=env, text=True).strip()
    require(git("branch", "--show-current") == branch, "Wrong update branch")
    require(git("diff", "--name-only") == "catalog.json" and not git("diff", "--cached", "--name-only"), "Unexpected changes")
    git("diff", "--check")
    entry = next(m for m in json.loads((root/"catalog.json").read_text())["linked"] if m["id"] == "pengfm")
    require(entry["version"] == version, "Catalog version mismatch")
    git("config", "user.name", "Krys")
    git("config", "user.email", "pengfm-catalog[bot]@users.noreply.github.com")
    git("remote", "add", "fork", HOST+"/"+FORK+".git")
    message = "pengfm: update to v"+version
    git("add", "--", "catalog.json")
    git("commit", "-m", message)
    with tempfile.TemporaryDirectory() as tmp:
        askpass = Path(tmp)/"askpass"
        askpass.write_text('#!/bin/sh\ncase "$1" in *Username*) printf "%s\\n" Krys;; *Password*) printf "%s\\n" "$GTAHUB_TOKEN";; *) exit 1;; esac\n')
        askpass.chmod(0o700)
        env = dict(os.environ, GIT_ASKPASS=str(askpass), GIT_TERMINAL_PROMPT="0")
        remote = git("-c", "credential.helper=", "-c", "http.followRedirects=false", "ls-remote", "--heads", "fork", "refs/heads/"+branch, env=env)
        if remote:
            git("-c", "credential.helper=", "-c", "http.followRedirects=false", "fetch", "fork", "refs/heads/"+branch, env=env)
            if git("rev-parse", "HEAD^{tree}") == git("rev-parse", "FETCH_HEAD^{tree}"):
                print("Fork branch already up to date")
            else:
                # The fork branch may be based on an older upstream main. Verify it only
                # ever changed catalog.json, then advance it with a merge commit whose
                # tree is the candidate (current upstream main + catalog edit) and whose
                # parents are the old branch head and current upstream main. This is a
                # fast-forward push that brings in upstream main, so the PR diff stays
                # catalog-only without force-pushing.
                base = git("merge-base", "FETCH_HEAD", "HEAD")
                changed = git("diff", "--name-only", base, "FETCH_HEAD").splitlines()
                require(changed == ["catalog.json"], "Fork branch differs in unexpected files; review manually")
                upstream_main = git("rev-parse", "HEAD^")
                updated = git("commit-tree", "HEAD^{tree}", "-p", "FETCH_HEAD", "-p", upstream_main, "-m", message)
                require(git("diff", "--name-only", upstream_main, updated).splitlines() == ["catalog.json"],
                        "Fork branch update would change unexpected files")
                git("merge-base", "--is-ancestor", "FETCH_HEAD", updated)
                git("update-ref", "refs/heads/"+branch, updated)
                git("-c", "credential.helper=", "-c", "http.followRedirects=false", "push", "fork", updated+":refs/heads/"+branch, env=env)
                print("Updated fork branch: "+updated)
        else:
            git("-c", "credential.helper=", "-c", "http.followRedirects=false", "push", "fork", "HEAD:refs/heads/"+branch, env=env)
    for page in range(1, 101):
        prs = api(f"repos/{UPSTREAM}/pulls?state=open&limit=50&page={page}", token)
        for pr in prs:
            h = pr.get("head") or {}
            if h.get("ref") == branch and (h.get("repo") or {}).get("full_name", "").casefold() == FORK.casefold() and (pr.get("base") or {}).get("ref") == "main":
                enable_maintainer_edits(pr, token)
                print("Existing PR: "+pr["html_url"])
                return
        if len(prs) < 50:
            break
    else:
        raise ValueError("Too many open PRs; review manually")
    pre = entry["prebuilt"]
    body = ("Updates the linked PengFM entry to "+version+
            ".\n\nRelease: https://github.com/AmonKrys/pengfm/releases/tag/v"+version+
            "\nSource: "+entry["source"]+
            "\nSHA-256: "+pre["sha256"]+
            "\nSize: "+str(pre["size"])+" bytes"+
            "\n\nThe release workflow checks locked builds, tests, Clippy, ELF exports and GLIBC <= 2.35. Attribution and provenance notes remain in the source. Maintainer review is required; this does not certify legal clearance or runtime compatibility.")
    pr = api("repos/"+UPSTREAM+"/pulls", token, dict(
        title="pengfm: update to v"+version, body=body, base="main", head="Krys:"+branch,
        allow_maintainer_edit=True))
    print("Opened PR: "+pr["html_url"])


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: submit-community-pr.py VERSION CATALOG_ROOT")
    submit(sys.argv[1], Path(sys.argv[2]).resolve())
