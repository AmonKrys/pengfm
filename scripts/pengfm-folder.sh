#!/usr/bin/env sh
# PengFM graphical music folder selector (POSIX sh, no Python or Rust required).
# Opens zenity, kdialog, or yad, writes <data_dir>/config.toml, and selects "Custom (config.toml)" (index 1).
set -eu

detect_mods_dir() {
    if [ -n "${PENGVIN_MODS_DIR:-}" ]; then
        printf '%s\n' "$PENGVIN_MODS_DIR"
        return 0
    fi
    cfg="${XDG_CONFIG_HOME:-$HOME/.config}/PengVIn/config.toml"
    if [ -f "$cfg" ]; then
        parsed="$(awk '
            /^\[title\]/ { in_title=1; next }
            /^\[/ { in_title=0 }
            in_title && /^[[:space:]]*mods[[:space:]]*=/ {
                sub(/^[^=]*=[[:space:]]*/, "")
                gsub(/^["'\'']|["'\''][[:space:]]*$/, "")
                print
                exit
            }
        ' "$cfg")"
        if [ -n "$parsed" ]; then
            case "$parsed" in
                "~/"*) printf '%s/%s\n' "$HOME" "${parsed#~/}" ;;
                *) printf '%s\n' "$parsed" ;;
            esac
            return 0
        fi
    fi
    printf '%s\n' "${XDG_DATA_HOME:-$HOME/.local/share}/PengVIn/mods"
}

pick_folder() {
    start_dir="$1"
    if command -v zenity >/dev/null 2>&1; then
        zenity --file-selection --directory \
            --title="PengFM - Choose music folder" \
            --filename="${start_dir%/}/" 2>/dev/null || true
    elif command -v kdialog >/dev/null 2>&1; then
        kdialog --getexistingdirectory "$start_dir" \
            --title "PengFM - Choose music folder" 2>/dev/null || true
    elif command -v yad >/dev/null 2>&1; then
        yad --file --directory \
            --title="PengFM - Choose music folder" \
            --filename="${start_dir%/}/" 2>/dev/null || true
    else
        printf 'No graphical folder picker found (install zenity, kdialog, or yad).\n' >&2
        printf 'Enter the full path to your music folder: ' >&2
        IFS= read -r manual_dir || true
        printf '%s\n' "$manual_dir"
    fi
}

escape_toml() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

MODS_DIR="$(detect_mods_dir)"
DATA_DIR="$MODS_DIR/.pengvin/data/pengfm"
CFG_FILE="$DATA_DIR/config.toml"
MOD_CFG="$MODS_DIR/.pengvin/config/pengfm.toml"

START_DIR="$HOME"
[ -d "$HOME/Music" ] && START_DIR="$HOME/Music"

if [ "${1:-}" != "" ] && [ -d "$1" ]; then
    CHOSEN="$1"
else
    CHOSEN="$(pick_folder "$START_DIR")"
fi

if [ -z "$CHOSEN" ]; then
    printf 'Selection cancelled.\n'
    exit 0
fi

if [ ! -d "$CHOSEN" ]; then
    printf 'Directory not found: %s\n' "$CHOSEN" >&2
    exit 1
fi

mkdir -p "$DATA_DIR" "$MODS_DIR/.pengvin/config"
ESC_PATH="$(escape_toml "$CHOSEN")"

if [ -f "$CFG_FILE" ]; then
    TMP_CFG="$DATA_DIR/.config.toml.tmp.$$"
    awk -v val="$ESC_PATH" '
        BEGIN { done=0 }
        /^[[:space:]]*music_dir[[:space:]]*=/ {
            print "music_dir = \"" val "\""
            done=1
            next
        }
        { print }
        END {
            if (!done) print "music_dir = \"" val "\""
        }
    ' "$CFG_FILE" > "$TMP_CFG"
    mv "$TMP_CFG" "$CFG_FILE"
else
    cat > "$CFG_FILE" <<EOF
# PengFM configuration
station_name = "PengFM"
music_dir = "$ESC_PATH"
recursive = true
logo_path = ""
EOF
fi

# Pin PengVIn's "Music folder" setting to index 1 ("Custom (config.toml)").
if [ -f "$MOD_CFG" ]; then
    TMP_MCFG="$MODS_DIR/.pengvin/config/.pengfm.toml.tmp.$$"
    awk '
        BEGIN { done=0 }
        /^[[:space:]]*music_folder[[:space:]]*=/ {
            print "music_folder = 1"
            done=1
            next
        }
        { print }
        END {
            if (!done) print "music_folder = 1"
        }
    ' "$MOD_CFG" > "$TMP_MCFG"
    mv "$TMP_MCFG" "$MOD_CFG"
else
    printf 'music_folder = 1\n' > "$MOD_CFG"
fi

printf 'PengFM music folder set to: %s\n' "$CHOSEN"
