# Changelog

## 0.5.4 (unreleased)

- Skip unreadable subfolders during recursive library scans.
- Restrict keyboard transport controls to the selected PengFM station.
- Require both triggers to be released after opening the selected wheel before seeking.

- Sync the vendored PengVIn SDK to upstream ABI 1.8, include its MIT `LICENSE` verbatim, and document the SDK in the third-party notices. PengFM still declares `abi = "1.6"` and uses only the ABI 1.6 host interface.
- Credit Spelo's YTMusic Radio and Nightwave Plaza Radio (GPL-3.0-or-later) for the `src/station_label.rs` hook implementation in the file header, third-party notices and catalog attribution.

## 0.5.3 (published 2026-12-24)

- Guard station-label FFI callbacks against Rust unwinding and null register pointers.
- Reject null registers in the metadata hook.
- Document radio and keyboard overlaps with non-stop-pop and fp-seat-height.
- Run Python packaging and catalog validation before publishing a release.
- Keep existing staged hooks; shared detour migration requires runtime verification.

## 0.5.2

- Replace the F9 browser with contextual radio-wheel controls: LB/RB, LT/RT, X and Y/B.
- Advance to the next track when seeking past the known end; preserve reversible shuffle history.
- Restore the selected library, source, track and playback position.
- Index local music in the background with revision-aware metadata caching.
- Add optional Linux desktop library configuration, diagnostics and verified source installation scripts.
- Retain offline decoding, artwork, spatial acoustics, live spectrum and approximate -12 LUFS leveling.
- Fix three Clippy conditional warnings without disabling strict linting.

Release assets are published separately after validation. See [release history](https://github.com/AmonKrys/pengfm/releases) for previously published builds.
