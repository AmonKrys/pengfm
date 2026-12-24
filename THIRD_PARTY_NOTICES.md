# Third-party notices and provenance

## PengFM and PengVIn

PengFM is distributed under GPL-3.0-or-later (see [LICENSE](LICENSE)). The existing source notices in `src/title.rs`, `src/wheel.rs` and `src/metadata.rs` identify their origin as PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later). Retain these notices and the applicable license terms when redistributing. The vendored PengVIn SDK and Cargo dependencies retain their own applicable licensing terms; the root license does not relicense third-party material.

## Functional references

Lafy Music 1.3.5 (https://github.com/dukezaummm/Lafy-Music) was examined as a functional reference for radio controls, seek behavior, volume, and wheel presentation, as documented in the project's earlier development notes. The supplied Lafy archive contains no general project license; its THIRD_PARTY.md states that its upstream radio base does not declare a license. The VISE and ViceHook licenses bundled in that archive do not authorize use of the entire Lafy codebase.

This reference is not a dependency, endorsement, license grant, or assertion of ownership. The PengFM 0.4.1 baseline already contains references to Lafy controls and loudness defaults. In the 0.5.2 tree, internal terminology has been made project-specific without changing control behavior or deleting the development history.

## Scope and limitations of the preliminary review

The supplied Lafy 1.3.5 archive and local PengFM 0.5.2 source snapshot were compared: 53 Lafy native source/header files were screened against PengFM Rust source for exact whitespace-normalized non-comment lines of at least 45 characters. No matches were detected by that limited check. The local PengFM logo and SVG matched the supplied PengFM 0.4.1 baseline by SHA-256, not the screened Lafy graphic/binary assets. The architectures inspected differ (PengVIn SDK and Rust local playback versus Windows-specific C++ hooks and audio paths). These observations do not establish independent authorship or exclude translated/adapted code, particularly in the earlier 0.4.1 baseline.

Do not import or translate unlicensed third-party code, artwork or binaries. Resolve any identified derivative material by obtaining compatible permission or replacing it with a documented independent implementation before release. A clean CI checks build quality, not intellectual-property clearance.

## 0.5.3 release review

The community catalog snapshot c7b5012da requires written upstream permission for material from unlicensed or restrictively licensed upstream projects. No such permission for Lafy Music or its unlicensed upstream base is documented in this repository. The earlier textual comparison is limited and does not establish independent authorship. The reference must not be described as cleared; submission requires resolving whether any protected implementation or assets were adapted and obtaining applicable permission if required.

The existing pre-boot register hooks are retained because a shared Win64 detour requires the full original function contract and coexistence testing. Build validation does not establish runtime hook coexistence or safe hot unloading.
