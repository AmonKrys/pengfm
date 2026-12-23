#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
MODS_ROOT="${PENGVIN_MODS_DIR:-$HOME/.local/share/PengVIn/mods}"
MOD_DIR="$MODS_ROOT/pengfm"
SETTINGS_FILE="$MODS_ROOT/.pengvin/settings/pengfm.toml"

cd "$ROOT"
CARGO_INCREMENTAL=0 cargo build --release

mkdir -p "$MOD_DIR" "$MODS_ROOT/.pengvin/settings" "$MODS_ROOT/.pengvin/data/pengfm/music"
cp "$ROOT/target/release/libpengfm.so" "$MOD_DIR/libpengfm.so"
cp "$ROOT/mod.toml" "$MOD_DIR/mod.toml"
cp "$ROOT/icon.svg" "$MOD_DIR/icon.svg"
cp "$ROOT/assets/logo.png" "$MOD_DIR/icon.png"
cp "$ROOT/README.md" "$MOD_DIR/README.md"
cp "$ROOT/LICENSE" "$MOD_DIR/LICENSE"

# Pre-sync PengVIn Launcher settings schema matching `discover_folder_presets()` exactly:
# index 0 = default folder, index 1 = custom (config.toml), then XDG + standard + mounted + subfolders.
python3 - "$MODS_ROOT/.pengvin/data/pengfm" "$SETTINGS_FILE" <<'PY'
import os, sys

data_dir, out_path = sys.argv[1], sys.argv[2]
audio_exts = {"mp3", "flac", "wav", "ogg", "m4a", "aac", "alac"}

def has_audio_shallow(d):
    try:
        for e in os.scandir(d):
            if e.is_file():
                ext = os.path.splitext(e.name)[1].lstrip(".").lower()
                if ext in audio_exts:
                    return True
    except OSError:
        pass
    return False

def read_xdg_music_dir(home):
    cfg_home = os.environ.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
    p = os.path.join(cfg_home, "user-dirs.dirs")
    try:
        with open(p, encoding="utf-8") as f:
            for raw in f:
                line = raw.strip()
                if not line or line.startswith("#") or not line.startswith("XDG_MUSIC_DIR="):
                    continue
                val = line.split("=", 1)[1].strip().strip('"').strip("'")
                if not val:
                    return None
                if val.startswith("$HOME/"):
                    return os.path.join(home, val[len("$HOME/"):])
                if val == "$HOME":
                    return home
                return os.path.expanduser(val)
    except OSError:
        return None
    return None

default_dir = os.path.join(data_dir, "music")
options = [
    "Default folder (data/pengfm/music)",
    "Custom (config.toml)",
]
seen = {default_dir}

def push_unique(label, path):
    if os.path.isdir(path) and path not in seen and len(options) < 30:
        seen.add(path)
        options.append(label)

sub_candidates = []
home = os.environ.get("HOME", "")
if home:
    xdg = read_xdg_music_dir(home)
    if xdg and os.path.isdir(xdg):
        if xdg.startswith(home + "/"):
            lbl = "~/" + xdg[len(home) + 1:]
        else:
            lbl = xdg
        push_unique(lbl, xdg)
        sub_candidates.append((lbl, xdg, True))

    for rel, label, include_all in [
        ("Músicas", "~/Músicas", True),
        ("Music", "~/Music", True),
        ("Musicas", "~/Musicas", True),
        ("Downloads", "~/Downloads", False),
        ("Área de trabalho", "~/Área de trabalho", False),
        ("Desktop", "~/Desktop", False),
    ]:
        p = os.path.join(home, rel)
        if os.path.isdir(p):
            push_unique(label, p)
            sub_candidates.append((label, p, include_all))

user = os.environ.get("USER", "")
mount_roots = []
if user:
    mount_roots.append(os.path.join("/run/media", user))
    mount_roots.append(os.path.join("/media", user))
mount_roots.append("/mnt")

for mroot in mount_roots:
    if not os.path.isdir(mroot):
        continue
    try:
        vols = sorted(e.path for e in os.scandir(mroot) if e.is_dir())[:6]
    except OSError:
        continue
    for vol in vols:
        vname = os.path.basename(vol)
        for rel in ("Music", "Músicas", "Musicas"):
            cand = os.path.join(vol, rel)
            if os.path.isdir(cand):
                push_unique(f"{vname}/{rel}", cand)
        users_dir = os.path.join(vol, "Users")
        if os.path.isdir(users_dir):
            try:
                udirs = sorted(e.path for e in os.scandir(users_dir) if e.is_dir())[:4]
            except OSError:
                udirs = []
            for udir in udirs:
                uname = os.path.basename(udir)
                if uname in ("", "Public", "Default", "Default User", "All Users"):
                    continue
                win_music = os.path.join(udir, "Music")
                if os.path.isdir(win_music) and has_audio_shallow(win_music):
                    push_unique(f"Windows ({uname}/Music)", win_music)

for label, parent, include_all in sub_candidates:
    try:
        subs = sorted(
            e.path for e in os.scandir(parent)
            if e.is_dir() and not e.name.startswith(".")
            and (include_all or has_audio_shallow(e.path))
        )
        for sub in subs[:10]:
            push_unique(f"{label}/{os.path.basename(sub)}", sub)
    except OSError:
        pass

def esc(s):
    return s.replace("\\", "\\\\").replace('"', '\\"')

opts_toml = ",\n".join(f'    "{esc(o)}"' for o in options)

content = f'''[[setting]]
default = 0
description = "Select the folder PengFM scans for local audio files."
key = "music_folder"
kind = "choice"
label = "Music folder"
options = [
{opts_toml},
]

[[setting]]
default = 1.0
description = "Playback gain multiplier (also adjustable with ] / [ or Y / B on the radio wheel)."
key = "volume_boost"
kind = "float"
label = "Volume gain"
max = 2.0
min = 0.25
step = 0.05

[[setting]]
default = true
description = "Normalize track loudness to -12 LUFS using ReplayGain tags or cached EBU R128 scans."
key = "auto_level"
kind = "bool"
label = "Automatic loudness leveling (LUFS)"

[[setting]]
default = 0
description = "Keep playing with 3D exterior muffling around the vehicle, or pause when exiting."
key = "exit_mode"
kind = "choice"
label = "On vehicle exit"
options = [
    "3D exterior acoustics (muffled)",
    "Pause on vehicle exit",
]

[[setting]]
default = true
description = "Play tracks in random order without repeating until the cycle finishes."
key = "shuffle"
kind = "bool"
label = "Shuffle"

[[setting]]
default = false
description = "Loop the active track when playback reaches the end."
key = "repeat_one"
kind = "bool"
label = "Repeat current track"

[[setting]]
default = false
description = "Keep advancing track time while tuned to other stations."
key = "radio_clock"
kind = "bool"
label = "Continuous radio clock"

[[setting]]
default = 0
description = "Display current album cover art or keep the PengFM logo on the wheel."
key = "wheel_icon"
kind = "choice"
label = "Radio wheel icon"
options = [
    "Album art (fallback to logo)",
    "Always PengFM logo",
]

[[setting]]
default = 0
description = "Show the bottom-left track card."
key = "card_mode"
kind = "choice"
label = "Now Playing card"
options = [
    "On track change",
    "Always visible",
    "Off",
]

[[setting]]
default = true
description = "Draw 16 live frequency bars on the Now Playing card and queue overlay."
key = "show_spectrum"
kind = "bool"
label = "Spectrum visualizer"
'''

with open(out_path, "w", encoding="utf-8") as f:
    f.write(content)
PY

echo "PengFM 0.4.0 installed to: $MOD_DIR"
echo "Launcher settings synced to: $SETTINGS_FILE"
