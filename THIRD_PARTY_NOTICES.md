# Third-party notices and provenance

## PengFM and PengVIn

PengFM is distributed under GPL-3.0-or-later (see [LICENSE](LICENSE)). The existing source notices in `src/title.rs`, `src/wheel.rs` and `src/metadata.rs` identify their origin as PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later). Retain these notices and the applicable license terms when redistributing. The vendored PengVIn SDK and Cargo dependencies retain their own applicable licensing terms; the root license does not relicense third-party material.

`src/station_label.rs` implements the title's localized text-object hook contract for the private PengFM station label. It closely follows the `station_label.rs` implementations in YTMusic Radio and Nightwave Plaza Radio by Spelo (GPL-3.0-or-later), including the hook flow and label handling. The title-build hook address (`0x4FFE10`), 14-byte function prologue and WKTT label values are shared with other PengVIn community radio mods (custom-radio, ytmusic-radio, plaza-radio and nubston-radio-manager); those shared elements are title data and an ecosystem-wide hook contract for title build 1.0.2.1, not material from Lafy Music.

## Vendored PengVIn SDK

`sdk/pengvin-mod` is the PengVIn native mod SDK (ABI 1.8) vendored from `pengvin-community/pengvin-community-mods` at commit `e96914f90206cf9756acdd78a9dda04b4d8abf4e` (upstream PengVIn commit `87067c04`). The SDK is licensed under MIT; its upstream `LICENSE` is included verbatim at `sdk/pengvin-mod/LICENSE`. The standalone vendored copy differs from upstream only in `sdk/pengvin-mod/Cargo.toml`, where workspace-inherited fields are written out and the package version is the upstream workspace value `0.2.3`.

```
MIT License

Copyright (c) 2026 PengVIn contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

The SDK's MIT license applies only to `sdk/pengvin-mod`; PengFM and its Spotify Radio-derived files remain GPL-3.0-or-later. `mod.toml` declares `abi = "1.6"` because PengFM uses only the ABI 1.6 host interface; the SDK retains runtime support for 1.6+ hosts and adds the unused 1.7 and 1.8 tables.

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

The published `v0.5.3` tag and its release assets are immutable: the archive published for 0.5.3 carries the earlier text of this notice and was built from the earlier vendored SDK snapshot (ABI 1.6, licensed GPL-3.0-or-later in its standalone `Cargo.toml`, with no separate `LICENSE`). This revised notice, the MIT-licensed SDK 1.8 snapshot and `sdk/pengvin-mod/LICENSE` are on `main` for the next release; review and update this notice with each new version.

The existing pre-boot register hooks are retained because a shared Win64 detour requires the full original function contract and coexistence testing. Build validation does not establish runtime hook coexistence or safe hot unloading.
