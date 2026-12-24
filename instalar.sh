#!/usr/bin/env bash
set -Eeuo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
MODS="${1:-${PENGVIN_MODS_DIR:-$HOME/.local/share/PengVIn/mods}}"
fail() { echo "$*" >&2; exit 1; }
[[ -d "$MODS" ]] || fail "Pasta mods ausente: $MODS"
MODS=$(cd -- "$MODS" && pwd -P)
command -v flock >/dev/null || fail 'Instale util-linux (flock).'
exec 9>"$ROOT/.pengfm-build.lock"
flock -n 9 || fail 'Outra compilação/instalação já está em execução.'
[[ ! -L "$ROOT/dist" && ! -L "$ROOT/dist/pengfm" && -f "$ROOT/dist/.build-ok" ]] || fail 'Build não confirmado. Execute compilar.sh primeiro e consulte compile.log.'
# Reject malformed or incomplete manifests and verify the exact expected package files.
FILES=(libpengfm.so mod.toml icon.svg icon.png LICENSE README.md THIRD_PARTY_NOTICES.md CHANGELOG.md ROADMAP.md docs/GUIDE.md images/banner.svg)
for file in "${FILES[@]}"; do
    [[ -s "$ROOT/dist/pengfm/$file" && ! -L "$ROOT/dist/pengfm/$file" ]] || fail "Pacote incompleto: $file"
done
(cd "$ROOT/dist/pengfm" && sha256sum "${FILES[@]}") | cmp -s -- "$ROOT/dist/.build-ok" - || fail 'Pacote alterado ou manifesto inválido; recompile.'
[[ ! -L "$MODS/pengfm" ]] || fail 'Destino é link simbólico; instalação recusada.'
# Prepare persistent user data first. Never remove/overwrite it on replacement.
mkdir -p -- "$MODS/.pengvin/data/pengfm/music"
STAGE=$(mktemp -d "$(dirname -- "$MODS")/.pengfm-install.XXXXXX")
cleanup() {
    local rc=$?
    trap - EXIT
    # If interrupted between renames, restore the original directory before removing staging.
    if [[ -e "$STAGE/old" && ! -e "$MODS/pengfm" ]]; then
        if ! mv -- "$STAGE/old" "$MODS/pengfm"; then
            echo "Restauração falhou; arquivos preservados em $STAGE" >&2
            exit 1
        fi
    fi
    rm -rf -- "$STAGE"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p -- "$STAGE/new/docs" "$STAGE/new/images"
for file in "${FILES[@]}"; do cp -- "$ROOT/dist/pengfm/$file" "$STAGE/new/$file"; done
(cd "$STAGE/new" && sha256sum "${FILES[@]}") | cmp -s -- "$ROOT/dist/.build-ok" - || fail 'Falha na verificação da cópia.'
if [[ -e "$MODS/pengfm" ]]; then mv -- "$MODS/pengfm" "$STAGE/old"; fi
mv -- "$STAGE/new" "$MODS/pengfm"
printf 'PASS: instalado em %s/pengfm (músicas e configurações preservadas).\n' "$MODS"
