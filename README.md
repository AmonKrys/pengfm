<p align="center">
  <img src="images/banner.svg" alt="PengFM — Local radio for PengVIn" width="100%">
</p>

<p align="center">
  <a href="https://github.com/AmonKrys/pengfm/actions/workflows/ci.yml"><img src="https://github.com/AmonKrys/pengfm/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/AmonKrys/pengfm/releases"><img src="https://img.shields.io/github/v/release/AmonKrys/pengfm?label=release" alt="Published release"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20x86--64-0e7490" alt="Linux x86-64">
  <img src="https://img.shields.io/badge/PengVIn-ABI%201.6%2B-7c3aed" alt="PengVIn ABI 1.6+">
  <img src="https://img.shields.io/badge/playback-offline-0e7490" alt="Offline">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-475569" alt="GPL-3.0-or-later"></a>
</p>

<p align="center">
  <a href="https://github.com/AmonKrys/pengfm/releases">Downloads</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#controls">Controls</a> ·
  <a href="docs/GUIDE.md">Full guide</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="ROADMAP.md">Roadmap</a>
</p>

# PengFM

PengFM is a Linux mod for PengVIn that adds a radio station for local music files. Select it from the vehicle radio wheel alongside the original stations. Playback, decoding and metadata processing run offline.

## Features

| Feature | Description |
| --- | --- |
| Native radio wheel | Select PengFM like any other station; control playback with the wheel open. |
| Audio formats | MP3, FLAC, ALAC, AAC, WAV and OGG/Vorbis, including album art and track metadata. |
| Vehicle acoustics | 3D exterior vehicle muffling, distance attenuation, stereo panning and live spectrum. |
| Loudness | ReplayGain or approximate -12 LUFS normalization, with a 0–200% user gain. |
| Playback | Local source switching, reversible shuffle order, seek across track end and persistent playback state. |
| Library manager | Optional Linux desktop configuration and background library indexing (source-tree tools, not required for playback). |

Version 0.5.3 is published on [GitHub Releases](https://github.com/AmonKrys/pengfm/releases/tag/v0.5.3) as a Linux x86-64 prebuilt archive. Since 0.5.2, the F9 queue is replaced by playback controls on the radio wheel. The source tree also builds and runs the optional desktop tools.

## Installation

Close the title and launcher before installation. Use only one custom radio mod at a time.

### PengVIn Launcher (recommended for published builds)

Open Mods → Browse → Sources, add `https://github.com/AmonKrys/pengfm` if needed, then install the available PengFM version and enable it under Installed. The official community catalog may lag behind GitHub releases.

### Linux prebuilt (no Rust required)

Download the installer, inspect it if desired, and run it:

```sh
curl -fsSL https://raw.githubusercontent.com/AmonKrys/pengfm/main/install-pengfm.sh -o install-pengfm.sh
sh install-pengfm.sh
```

The installer downloads the latest published release and verifies its SHA-256. For an offline archive, verify its SHA-256 against the release's SHA256SUMS before passing it to `sh install-pengfm.sh --archive /path/to/archive.tar.gz`.

### Build from source (CachyOS / Arch)

```sh
sudo pacman -S --needed base-devel rustup binutils util-linux python tk
bash compilar.sh
bash instalar.sh
bash configurar.sh
```

Rust is pinned to 1.100.1. Python 3.11+ and Tk are needed only for the optional desktop manager. Build artifacts are staged only after successful checks. Existing music and playback data are preserved by the source installer. See the [full guide](docs/GUIDE.md) for logs, source presets, dependency notes and custom paths.

## Controls

Open the native radio wheel and highlight PengFM. The following controls apply to the current source; earlier releases may use different bindings.

| Action | Controller | Keyboard |
| --- | --- | --- |
| Next / previous | RB / LB | End / Home, Numpad 6/4, Ctrl+Right/Left |
| Seek | RT / LT | Ctrl+]/Ctrl+[ or hold Numpad 3/1 |
| Switch local source | X (if available) | Ctrl+Shift+M |
| Volume + / − | Y / B | ]/[ or Numpad 8/2 |
| Pause / resume | — | Pause / Numpad 5 |
| Shuffle / repeat one | Launcher settings | Ctrl+Shift+S or Numpad * / Ctrl+Shift+R |
| Now playing | Automatic | Ctrl+M |

The analog stick remains the native station selector. Gamepad controls, Ctrl+Right/Left and the held Numpad 3/1 scrub are fixed; registered keyboard actions are remappable. Next/previous and pause keyboard shortcuts require PengFM to be selected. Release both triggers after opening the wheel before using RT/LT to seek. See the [full guide](docs/GUIDE.md) for timing, behavior and limitations.

## Compatibility

- Linux x86-64; PengVIn ABI 1.6+; title build 1.0.2.1 (1794606036).
- Release builds target Ubuntu 22.04 with GLIBC ≤ 2.35. The release workflow verifies ELF exports and shared dependencies.
- Do not enable alongside other custom radio station mods: Spotify Radio, non-stop-pop, Nightwave Plaza, Custom Radio, YTMusic Radio, nubston-radio-manager, skyline (radio), VISE radio mods or other station-table modifications.
- HOME/END may overlap with variable-weather, fp-seat-height (Right Alt + Home/End) and manual-6 (manual mode); HOME with x3gps; END with Kerosene (Spooner Mode); Numpad 1–5 with florinida-fr; Numpad 5/8 with Flying Cars; Ctrl+M with manual-6; and ]/[ with villain-fps and ViceDrive (radio overlay). RB may overlap with brake-check (Flash-to-pass, which can be disabled in Brake Check) and with other mods' contextual RB + D-Pad/RSB chords while PengFM is highlighted on the open wheel. LB may overlap with Mimi's Police Overhaul, Nubston's Money Manager (including its Trainer variant), Mission & Moments Replay, Select Fire, Leonida Patrol, VICEHUSTLING and Villain-FPV (clutch) while PengFM is highlighted on the open wheel. Pause, Home and End are also Custom Radio playback defaults while its station is selected (covered by the Custom Radio conflict). No F9 binding since 0.5.2.
- The compiled mod includes a "Choose folder (File Manager)" button that invokes zenity, kdialog or yad when available. Optional source-tree tools (not bundled in the prebuilt archive and not required for playback): the desktop manager needs Python 3.11+ and Tk; `scripts/pengfm-folder.sh` needs zenity, kdialog or yad. Running `install-pengfm.sh` from the source tree offers the folder picker when that script is present beside it.
- No streaming, online radio, high-quality sinc resampling, gapless playback, crossfade or EQ is claimed in this release.

## Documentation and support

Read the [user and technical guide](docs/GUIDE.md), [changelog](CHANGELOG.md) and [roadmap](ROADMAP.md). For installed archives, these documents are also available in the [upstream repository](https://github.com/AmonKrys/pengfm).

If a source build fails, check `compile.log`. Run `bash coletar-logs.sh` to collect diagnostics from the source tree. Review logs before posting them; they can include local music paths.

[Report an issue](https://github.com/AmonKrys/pengfm/issues) with the PengFM version, title build, PengVIn version, reproduction steps and relevant logs.

## License and attribution

[GPL-3.0-or-later](LICENSE). `src/title.rs`, `src/wheel.rs` and `src/metadata.rs` derive from PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later). The vendored PengVIn SDK (`sdk/pengvin-mod`) is under the MIT license. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for provenance, third-party references and the SDK license text.
