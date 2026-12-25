# PengFM — User and technical guide

Linux x86-64 PengVIn mod release (ABI 1.6, supported title build 1.0.2.1). Rust local audio, no mandatory external runtime. Based on PengFM 0.4.1; original radio registration, DSP, cover art, playlist, FFT and offline decoding retained.

## CachyOS / Arch

Close the game and launcher before installation or desktop configuration.

```sh
sudo pacman -S --needed base-devel rustup binutils util-linux python tk
bash compilar.sh
bash instalar.sh
bash configurar.sh
```

`tk` and Python >= 3.11 are needed only for the desktop manager. `compilar.sh` builds, runs Rust tests, validates ELF and stages `dist/pengfm` only after all phases succeed. A failed attempt invalidates the previous install marker and logs the exact phase and exit code in `compile.log`. Old artifacts, if any, cannot be installed without a new successful build. `instalar.sh` verifies the staged hashes and replaces `mods/pengfm` without a permanent backup. The `.pengvin/data/pengfm` directory (music, configuration, cache) is left intact. Optionally supply the path to your `mods` directory to `instalar.sh` and `coletar-logs.sh`, use `configurar.sh --mods PATH`, or set `PENGVIN_MODS_DIR`.

For custom folders, use the manager or the mod's own "Choose folder (File Manager)" settings button (which invokes zenity, kdialog or yad when available), choose the library, verify file counts, save and start the game. It requests the stable Custom preset for the next initialization. The mod will attempt to confirm that preset in PengVIn before consuming the marker. If it cannot, select Custom in the launcher. A configured station name and logo take effect at startup. Existing PengVIn playback settings remain managed by the launcher/in-game Mods menu.

## Build troubleshooting (0.5.3)

Run `bash compilar.sh` in the extracted project. A successful run prints `PASS` and the path to `dist/pengfm/libpengfm.so`. A failed run prints `FAIL: fase=... codigo=...` and records Cargo output in `compile.log`. Do not run `instalar.sh` after a failed build. Use `bash coletar-logs.sh` to package the compile log even when the mod never loaded, or send `compile.log` directly. `--locked` is deliberately retained; tests are not skipped. The package has no bundled Rust compiler.

## Sources and controls

Place each local genre/playlist in a subfolder of the music directory. Sources are relative folders, not independent station tiles or online services. The analogue stick selects radio stations normally. The optional local source switch uses X only when alternate sources exist. **The F9 browser has been removed.** Open the native radio wheel and highlight PengFM to use the following controls.

| Action | Keyboard | Controller (PengFM highlighted) |
|---|---|---|
| Next / previous | End / Home (Numpad 6/4); Ctrl+Right / Ctrl+Left | RB / LB (single press, no chord) |
| Pause / resume | Pause (Numpad 5) | Use keyboard; no shoulder chord |
| Switch local source | Ctrl+Shift+M | X, if available |
| Select radio station | Native game controls | Analogue stick (unchanged) |
| Seek | Ctrl+] / Ctrl+[ or hold Numpad 3/1 | RT/LT, half press 1 s, full press 5 s, repeat every 250 ms |
| Volume gain (0–200%) | ] / [ (Numpad 8/2) | Y / B |
| Shuffle / repeat one | Ctrl+Shift+S / Ctrl+Shift+R | Launcher settings |
| Now playing | Ctrl+M | Automatic on track changes |

RB/LB, X, Y/B, RT/LT and the contextual control panel are active only in the selected PengFM wheel, to avoid conflicts with vehicle and combat controls. Holding a shoulder does not repeat the skip; both shoulders together do nothing. Outside this context, the game receives its normal controller inputs. Keyboard Next/Previous/Pause shortcuts (End/Home/Pause, Numpad 6/4/5, Ctrl+Right/Left or remapped keys) act during any gameplay while the game window is focused and do not tune the radio automatically; they can act even when PengFM is not the selected station, so Pause can pause PengFM while another station is playing. Ctrl+Right/Left is hardcoded and fixed. Other keyboard actions are contextual to PengFM (volume, shuffle, repeat, source switch and seek require PengFM to be selected/active; Ctrl+M shows the card on demand). Previous follows the current playlist order, including wraparound of a shuffled cycle; a rescan or explicit shuffle change can rebuild that order. A single-track source reopens the same track. RT crossing a known end explicitly advances the playlist even when repeat-one is enabled. Unknown durations and rejected decoder seeks remain subject to codec limitations. Native station text retains title and artist; a contextual read-only control panel shows source, progress and gain when there is room outside the wheel viewport. No separate in-game manager is required.

The player restores the last confirmed local library, source and track by path and seeks to the saved position (coarse codec seek may not be exact). It saves periodically and on normal shutdown. The scan worker indexes files in the background every 45 seconds, caches metadata by size/mtime during the session, and discards superseded scan results. Missing/unreadable folders retain the previous valid library. Manual rescan is still available. Actual metadata parsing and decoder availability are separate from the manager's preliminary extension count.

## Audio and diagnostics

Supports MP3, FLAC, ALAC, AAC, WAV, OGG. Existing PengVIn stereo PCM stream and acoustic simulation retained. ReplayGain or approximate -12 LUFS normalization (first 45 s, 400 ms blocks with 75% overlap; versioned `loudness_cache_v2.toml`); old cache is not removed. No claim of full-track BS.1770 certification or true-peak limiting. The existing linear resampler is retained. The player records successful decoder opens, seek outcomes, source changes, stream acceptance/refusal, scan failures, PCM sample counts and pending queue size. Accepted PCM is not proof of audible playback.

```sh
bash coletar-logs.sh
```

Logs are in `<mods>/.pengvin/data/pengfm/pengfm-diagnostics.log` (4 MiB rotation; one previous file). Collector includes those logs and `compile.log` if present, no audio/configuration or tokens. Logs may include local track names and paths; review before sharing. Host startup/hook failures before worker initialization are recorded by PengVIn itself, not necessarily in the mod's log.

## Compatibility / limitations

- Existing station registration is exclusive; **do not enable with other custom radio mods**, including Spotify Radio, non-stop-pop, Nightwave Plaza, Custom Radio, YTMusic Radio, nubston-radio-manager, skyline (radio), Vice/VISE radio extensions and other mods altering the station table.
- Hotkey overlaps documented for the catalog: HOME/END may overlap with variable-weather, fp-seat-height (Right Alt + Home/End) and manual-6 (manual mode); HOME with x3gps; END with Kerosene (Spooner Mode); Numpad 1–5 with florinida-fr; Numpad 5/8 with Flying Cars; Ctrl+M with manual-6; and ]/[ with villain-fps and ViceDrive (radio overlay). Pause, Home and End are also Custom Radio playback defaults while its station is selected (covered by the Custom Radio conflict), and they act on PengFM during any gameplay even when another station is selected. RB may overlap with brake-check (Flash-to-pass, which can be disabled in Brake Check) and with other mods' contextual RB + D-Pad/RSB chords while the radio wheel is open with PengFM highlighted. LB may overlap with Mimi's Police Overhaul, Nubston's Money Manager (including its Trainer variant), Mission & Moments Replay, Select Fire, Leonida Patrol, VICEHUSTLING and Villain-FPV (clutch) while the radio wheel is open with PengFM highlighted.
- VISE is not required. The original build guard and title hook signatures are retained. This is not a RAGE mixer replacement. Windows-specific audio hooks are not used by PengFM. The SDK APU tap lacks a documented stream identity suitable for selective radio replacement; no speculative mixer hook is installed.
- Spotify/MPRIS/PipeWire capture, YouTube Music, Apple Music, Plex, Jellyfin, online radio, multiple independent wheel stations, native world emitters, mobile app and high-quality resampling are not implemented in this package. Do not interpret the manager as a streaming client.
- Published 0.5.3 CI verification: 32 Rust tests and 19 Python tests passed, together with Clippy, the release build and ELF/GLIBC checks. Historical local CachyOS testing of 0.5.2 confirmed 31 Rust tests plus RB/LB and seek-through-end in gameplay; those results do not replace runtime testing of 0.5.3 in each environment. Prebuilt packages are distributed separately from this source tree.

Original PengFM licensing: GPL-3.0-or-later. `title.rs`, `wheel.rs`, and `metadata.rs` derive from PengVIn bundled Spotify Radio under GPL-3.0-or-later. The vendored PengVIn SDK is MIT-licensed. See the [third-party notices](../THIRD_PARTY_NOTICES.md) for provenance, reference material and the SDK license text.
