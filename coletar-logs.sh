#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
MODS="${1:-${PENGVIN_MODS_DIR:-$HOME/.local/share/PengVIn/mods}}"
DATA="$MODS/.pengvin/data/pengfm"
STAGE=$(mktemp -d)
trap 'rm -rf -- "$STAGE"' EXIT
for FILE in pengfm-diagnostics.log pengfm-diagnostics.previous.log; do
  [[ ! -f "$DATA/$FILE" ]] || cp -- "$DATA/$FILE" "$STAGE/"
done
[[ ! -f "$ROOT/compile.log" ]] || cp -- "$ROOT/compile.log" "$STAGE/"
OUT="$ROOT/pengfm-logs-$(date +%Y%m%d-%H%M%S)-$$.tar.gz"
printf 'PengFM 0.5.2\nLogs podem conter nomes de arquivos e caminhos locais.\n' > "$STAGE/README.txt"
tar -czf "$OUT" -C "$STAGE" .
echo "$OUT"
