# Release and catalog publishing

A stable version bump merged to main triggers the release workflow. The workflow also runs when its own file changes, and can be started manually from main. It validates manifests, runs Python and Rust tests, Clippy, ELF/dependency and GLIBC checks, creates the version tag only after packaging, and publishes the archive and SHA256SUMS. Existing releases are not updated. If a draft or conflicting tag remains after an interrupted run, inspect it manually; never move a published tag.

The GitHub-provided token handles the release in the same workflow. No personal GitHub token is required.

## Community catalog (opt-in)

Read the current GTA HUB CONTRIBUTING.md, AGENTS.md and PR template, confirm permissions and provenance, and complete required in-title compatibility tests before enabling. The live instance was not available for integration testing. The automation follows the documented Gitea API; permissions and the current catalog schema must be checked on the instance.

1. Create a minimally scoped GTA HUB token for Krys with access to the fork and ability to create PRs upstream. Save it as repository Actions secret GTAHUB_TOKEN. Never commit or paste the token.
2. Run Publish community catalog PR manually on main with submit unchecked and a published version without the v prefix. Read the current rules and copy the reported rules SHA-256 into Actions variable PENGFM_CATALOG_RULES_SHA256.
3. Set Actions variable PENGFM_CATALOG_AUTO to true only when the release is cleared for submission. A rule change blocks submission until reviewed again.
4. A new successful release then verifies the archive and manifests, clones upstream main, changes only the linked PengFM entry, pushes a version-specific branch to Krys/pengvin-community-mods and opens a PR to official main. It never force pushes or merges.
5. For an existing published release or retry, run Publish community catalog PR manually on main with submit checked. If a branch differs, the job fails rather than overwriting it.

Disable PENGFM_CATALOG_AUTO to prevent submissions. The official maintainer must approve the PR. CI does not certify third-party provenance or runtime behavior.
