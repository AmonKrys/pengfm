# PengFM

Local FM radio station mod for PengVIn on Linux x86-64 (ABI 1.6+).

PengFM adds a custom station to the title's vehicle radio wheel without replacing stock stations. It decodes local audio files in pure Rust with no network access (`network = false`) and no external decoder binaries.

## What it does

- Plays local MP3, FLAC, ALAC (`.m4a`), AAC, WAV, and OGG/Vorbis files using `symphonia` and reads tags and cover art via `lofty`.
- Levels track loudness to `-12 LUFS` using ReplayGain tags or background EBU R128 scans cached in `loudness_cache.toml`.
- Applies 3D exterior vehicle acoustics (Cytomic TPT/ZDF low-pass muffling, distance rolloff from 2.5 m to 28 m, and stereo panning) when you step outside your vehicle, or pauses on exit if configured.
- Renders cover art on the radio wheel, a bottom-left Now Playing card with a 16-band FFT spectrum, and an `F9` queue and subfolder filter overlay.
- Follows the title's radio volume slider, dialogue ducking, and pause state.

## Installation

### PengVIn Launcher (recommended)

1. Open PengVIn Launcher, go to Mods, then Browse, then Sources.
2. Paste `https://github.com/AmonKrys/pengfm` and add it.
3. Select PengFM and click Install, then enable it in the Installed tab.

### Universal Linux script (no Rust required)

Run directly from the latest GitHub release (verifies SHA-256 before extracting):

```sh
curl -fsSL https://raw.githubusercontent.com/AmonKrys/pengfm/main/install-pengfm.sh | sh
```

Or install offline from a downloaded `.tar.gz` archive:

```sh
./install-pengfm.sh --archive pengfm-v0.4.1-linux-x86_64.tar.gz
```

### Build from source

Requires Rust `1.100.1` (selected automatically by `rust-toolchain.toml`):

```sh
./install.sh
```

## Choosing a music folder

PengFM supports three ways to pick your local music library:

1. Default folder: open PengVIn Launcher, go to Mods, select PengFM, click Open folder on `data/pengfm`, and place audio files inside `music/`.
2. PengVIn menu presets: change Music folder in PengVIn Launcher or in-game under Pause, Settings, PengVIn, Mods, PengFM. Presets include `XDG_MUSIC_DIR`, common home folders, and mounted drives under `/run/media` and `/mnt`.
3. Graphical folder picker: click Choose folder (File Manager) in the in-game PengVIn Mods menu. It uses `zenity`, `kdialog`, or `yad` and saves the path to `data/pengfm/config.toml`.

## Controls

Default bindings follow Lafy Music. Keyboard actions (including numpad `6/4/5/8/2/*`) can be remapped in Pause, Settings, PengVIn, Mods; held `Numpad 3` / `Numpad 1` scrub and gamepad combos are fixed.

| Action | Keyboard | Gamepad |
|---|---|---|
| Next track | `END` or `Numpad 6` | `RB + A` |
| Previous track or restart | `HOME` or `Numpad 4` | `RB + B` |
| Pause or resume | `PAUSE` or `Numpad 5` | `RB + X` |
| Fast-forward or rewind | Hold `Numpad 3` / `Numpad 1` (or `Ctrl+]` / `Ctrl+[`) | Hold `D-Pad Left + RT` / `LT` (half = 1s, full = 5s) |
| Volume +5% / -5% | `]` / `[` or `Numpad 8` / `Numpad 2` | Wheel open (no bumpers): `Y` / `B` |
| Toggle shuffle | `Numpad *` or `Ctrl+Shift+S` | Via `F9` queue |
| Toggle repeat one | `Ctrl+Shift+R` | Via `F9` queue |
| Open track queue | `F9` | D-Pad, `A`, `B`, `LB`, `RB` |
| Show Now Playing card | `Ctrl+M` | Shown on track change |

## Compatibility and conflicts

- Requires PengVIn ABI 1.6+ and title build `1.0.2.1` (`1794606036`). On other builds the mod stays inactive.
- Release binaries are compiled on Ubuntu 22.04 (`GLIBC <= 2.35`, `x86-64` baseline) with no dependencies beyond `libc`, `libm`, and `libgcc_s`, and work on Debian 12+, Ubuntu 22.04+, Fedora, Arch, CachyOS, SteamOS, Bazzite, and openSUSE.
- Do not enable PengFM alongside other mods that append radio stations to the vehicle radio wheel (such as Spotify Radio, Nightwave Plaza, Custom Radio, YTMusic Radio, `nubston-radio-manager`, `skyline` radio, or VISE radio mods).
- Default `F9` queue hotkey overlaps with `leonida-undead`, `topper-trainer`, `skyline`, and `fastermp`; remap it in PengVIn Hotkeys if needed.

## Attribution

`src/title.rs`, `src/wheel.rs`, and `src/metadata.rs` derive from PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
