# Third-party notices and provenance

## PengFM and PengVIn

PengFM is distributed under GPL-3.0-or-later (see [LICENSE](LICENSE)). The existing source notices in `src/title.rs`, `src/wheel.rs` and `src/metadata.rs` identify their origin as PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later). Retain these notices and the applicable license terms when redistributing. The vendored PengVIn SDK and Cargo dependencies retain their own applicable licensing terms; the root license does not relicense third-party material.

`src/station_label.rs` implements the title's localized text-object hook contract for the private PengFM station label. The same title-build hook address (`0x4FFE10`), 14-byte function prologue and WKTT label values are used by other PengVIn community radio mods (custom-radio, ytmusic-radio, plaza-radio and nubston-radio-manager). They are title data and an ecosystem-wide hook contract for title build 1.0.2.1, not material from Lafy Music.

## Functional references

Lafy Music 1.3.5 (https://github.com/dukezaummm/Lafy-Music) was examined as a functional reference for radio controls, seek behavior, volume, and wheel presentation, as documented in the project's earlier development notes. The project author confirms that no Lafy Music code or assets were copied or translated into PengFM; only playlist and control behavior was studied and implemented independently. The supplied Lafy archive contains no general project license; its `THIRD_PARTY.md` states that its upstream radio base does not declare a license. The VISE and ViceHook licenses bundled in that archive do not authorize use of the entire Lafy codebase.

This reference is not a dependency, endorsement, license grant, or assertion of ownership. The PengFM 0.4.1 baseline already contains references to Lafy controls and loudness defaults. In the 0.5.2 tree, internal terminology has been made project-specific without changing control behavior or deleting the development history.

## Provenance review against Lafy Music 1.3.5

The supplied Lafy 1.3.5 archive and the PengFM source history (tags v0.4.0, v0.4.1, v0.5.2 and v0.5.3, including the removed `src/browser_ui.rs`) were compared file by file and structurally:

- No file shares a SHA-256 hash with a Lafy file, including binaries and artwork. The local PengFM logo and SVGs match the PengFM 0.4.1 baseline by SHA-256, not any Lafy asset.
- Normalized non-comment source lines of 20 characters or more matched only generic Python boilerplate (`from pathlib import Path`, `if __name__ == "__main__":`). No distinctive Lafy identifiers or function names occur in any revision, and shared identifiers are limited to game-native names, Windows virtual-key constants and common programming vocabulary.
- Shared string literals are limited to game-native names from the title's native list (present in both archives), generic UI words (such as "previous" and "now playing") and third-party decoder code already vendored by PengVIn. Shared six-token sequences are limited to boilerplate and game-native byte patterns.
- The technical constants common to both projects are facts about title build 1.0.2.1 that are also used by other PengVIn radio mods: `0x4FFE10` (text-object lookup), its 14-byte function prologue, the `{vtable, text}` text-object layout, `0x53A58C0` and `0xAB5CDF8`. The WKTT label list in `src/station_label.rs` does not appear anywhere in Lafy Music; it appears in the PengVIn community radio mods named above. The `0x53A58C0` and `0xAB5CDF8` addresses are already part of PengFM's PengVIn Spotify Radio-derived title/wheel code.
- Lafy Music's own `src/text_hook.cpp` is the PengVIn custom-radio upstream `text_hook.cpp` without 41 lines of menu-helper additions present in the community snapshot (retaining `namespace fm`, `kDictLookupRva`, `kPrologue` and the upstream comments). That overlap originates in the PengVIn community radio base, not in PengFM.

The architectures also differ: PengFM is a Rust local playback engine built on the PengVIn SDK for Linux, while the inspected Lafy code is Windows-specific C++ hooking code. Lafy Music is not a dependency of PengFM, and no Lafy Music code, artwork or binaries are redistributed in PengFM. This section records the audit evidence available on 2026-12-25; it is an engineering record, not a legal certification.

The published `v0.5.3` tag and its release assets are immutable: the archive published for 0.5.3 carries the earlier text of this notice. This revised notice is on `main` and applies to future releases; review and update it with each new version.

The existing pre-boot register hooks are retained because a shared Win64 detour requires the full original function contract and coexistence testing. Build validation does not establish runtime hook coexistence or safe hot unloading.
