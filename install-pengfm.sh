#!/usr/bin/env sh
# PengFM Universal Linux Installer (POSIX sh; works on Debian, Ubuntu, Fedora, Arch, SteamOS/Bazzite, openSUSE).
# Requires no Rust toolchain and no Python. Verifies SHA-256 and archive entries before installing.
#
# Usage:
#   ./install-pengfm.sh [--tag v0.5.3]
#   ./install-pengfm.sh --archive /path/to/pengfm-v0.5.3-linux-x86_64.tar.gz
set -eu

REPO="${PENGFM_REPO:-AmonKrys/pengfm}"
TAG="${PENGFM_TAG:-latest}"
LOCAL_ARCHIVE=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --archive)
            shift
            LOCAL_ARCHIVE="${1:-}"
            ;;
        --repo)
            shift
            REPO="${1:-}"
            ;;
        --tag)
            shift
            TAG="${1:-}"
            ;;
        -h|--help)
            cat <<'EOF'
PengFM Universal Linux Installer

Options:
  --repo OWNER/REPO     GitHub repository hosting PengFM releases
  --tag TAG             Release tag (default: latest)
  --archive FILE        Install from a local .tar.gz release archive (offline)
EOF
            exit 0
            ;;
        *)
            TAG="$1"
            ;;
    esac
    shift
done

die() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

fetch() {
    url="$1"
    dest="$2"
    case "$url" in
        https://*) ;;
        *) die "Refusing non-HTTPS URL: $url" ;;
    esac
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https' --tlsv1.2 "$url" -o "$dest"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --https-only "$url" -O "$dest"
    else
        die "Install curl or wget to download PengFM."
    fi
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "sha256sum is required."
    fi
}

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

validate_tar_safety() {
    archive="$1"
    # Reject symlinks, hardlinks, device nodes, absolute paths, or '..' traversal before extraction.
    bad_type="$(tar -tvzf "$archive" | awk 'substr($1,1,1) !~ /^[-d]$/ { print; exit }')"
    [ -z "$bad_type" ] || die "Archive rejected (disallowed entry type): $bad_type"
    bad_path="$(tar -tzf "$archive" | awk '/^\// || /(^|\/)\.\.(\/|$)/ { print; exit }')"
    [ -z "$bad_path" ] || die "Archive rejected (unsafe path): $bad_path"
}

ARCH="$(uname -m)"
[ "$ARCH" = "x86_64" ] || die "PengFM requires Linux x86_64 (detected: $ARCH)."
command -v tar >/dev/null 2>&1 || die "tar is required."

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/pengfm-install.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT HUP INT TERM

ARCHIVE_PATH="$TMP_DIR/pengfm.tar.gz"
if [ -n "$LOCAL_ARCHIVE" ]; then
    [ -f "$LOCAL_ARCHIVE" ] || die "Archive not found: $LOCAL_ARCHIVE"
    cp "$LOCAL_ARCHIVE" "$ARCHIVE_PATH"
else
    if [ "$TAG" = "latest" ]; then
        META="$TMP_DIR/release.json"
        fetch "https://api.github.com/repos/$REPO/releases/latest" "$META"
        TAG="$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$META" | head -n1)"
        [ -n "$TAG" ] || die "Could not resolve latest release tag for $REPO."
    fi
    ASSET="pengfm-${TAG}-linux-x86_64.tar.gz"
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
    printf 'Downloading PengFM %s...\n' "$TAG"
    fetch "$BASE_URL/$ASSET" "$ARCHIVE_PATH"
    fetch "$BASE_URL/SHA256SUMS" "$TMP_DIR/SHA256SUMS"

    EXPECTED="$(awk -v a="$ASSET" '$2 == a || $2 == "*"a { print $1; exit }' "$TMP_DIR/SHA256SUMS")"
    [ -n "$EXPECTED" ] || die "SHA-256 for $ASSET not found in SHA256SUMS."
    ACTUAL="$(sha256_of "$ARCHIVE_PATH")"
    [ "$ACTUAL" = "$EXPECTED" ] || die "SHA-256 mismatch (expected $EXPECTED, got $ACTUAL)."
    printf 'SHA-256 verified: %s\n' "$ACTUAL"
fi

validate_tar_safety "$ARCHIVE_PATH"

STAGE="$TMP_DIR/stage"
mkdir -p "$STAGE"
tar -xzf "$ARCHIVE_PATH" --no-same-owner --no-same-permissions -C "$STAGE"
[ -f "$STAGE/libpengfm.so" ] && [ -f "$STAGE/mod.toml" ] || die "Invalid package (missing libpengfm.so or mod.toml)."

MODS_DIR="$(detect_mods_dir)"
DEST="$MODS_DIR/pengfm"
DATA_DIR="$MODS_DIR/.pengvin/data/pengfm"

mkdir -p "$DEST" "$DATA_DIR/music"
cp "$STAGE/libpengfm.so" "$DEST/libpengfm.so"
cp "$STAGE/mod.toml" "$DEST/mod.toml"
[ -f "$STAGE/icon.svg" ] && cp "$STAGE/icon.svg" "$DEST/icon.svg"
[ -f "$STAGE/icon.png" ] && cp "$STAGE/icon.png" "$DEST/icon.png"
[ -f "$STAGE/README.md" ] && cp "$STAGE/README.md" "$DEST/README.md"
[ -f "$STAGE/LICENSE" ] && cp "$STAGE/LICENSE" "$DEST/LICENSE"
for doc in THIRD_PARTY_NOTICES.md CHANGELOG.md ROADMAP.md; do
    if [ -f "$STAGE/$doc" ]; then cp "$STAGE/$doc" "$DEST/$doc"; fi
done
if [ -f "$STAGE/docs/GUIDE.md" ]; then
    mkdir -p "$DEST/docs"
    cp "$STAGE/docs/GUIDE.md" "$DEST/docs/GUIDE.md"
fi
if [ -d "$STAGE/images" ]; then
    rm -rf "$DEST/images"
    cp -r "$STAGE/images" "$DEST/images"
fi

printf 'PengFM installed to: %s\n' "$DEST"
printf 'Enable it in PengVIn Launcher -> Mods -> PengFM.\n'
printf 'Default music folder: %s/music\n' "$DATA_DIR"

# Optional graphical folder picker when the installer is run from a source
# checkout. The picker script is not bundled in the prebuilt archive.
if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
    SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
    if [ -x "$SCRIPT_DIR/scripts/pengfm-folder.sh" ]; then
        if command -v zenity >/dev/null 2>&1; then
            if zenity --question --title="PengFM" \
                --text="PengFM is installed.\n\nChoose your music folder now using the file manager?" 2>/dev/null; then
                "$SCRIPT_DIR/scripts/pengfm-folder.sh" || true
            fi
        elif command -v kdialog >/dev/null 2>&1; then
            if kdialog --yesno "PengFM is installed.\n\nChoose your music folder now using the file manager?" --title "PengFM" 2>/dev/null; then
                "$SCRIPT_DIR/scripts/pengfm-folder.sh" || true
            fi
        fi
    fi
fi
