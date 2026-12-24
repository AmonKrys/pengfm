#!/usr/bin/env bash
# Build and publish only a verified, tested PengFM package.
set -Eeuo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"
exec > >(tee "$ROOT/compile.log") 2>&1
PHASE=preflight
STAGE=''
cleanup() {
    local rc=$?
    trap - EXIT
    if [[ -n "$STAGE" && -d "$STAGE" ]]; then rm -rf -- "$STAGE"; fi
    if (( rc != 0 )); then
        printf '\nFAIL: fase=%s codigo=%s. Nenhum pacote novo confirmado.\nLog: %s/compile.log\n' "$PHASE" "$rc" "$ROOT" >&2
    fi
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail 'Linux x86-64 necessário.'
command -v flock >/dev/null || fail 'Instale util-linux (flock).'
exec 9>"$ROOT/.pengfm-build.lock"
flock -n 9 || fail 'Outra compilação/instalação já está em execução.'
# Invalidate any old success marker before checking prerequisites or running Cargo.
[[ ! -L dist ]] || fail 'dist é link simbólico; operação recusada.'
rm -f -- dist/.build-ok
printf 'PengFM 0.5.3 | %s | %s\n' "$(date -Is)" "$(uname -sm)"
for cmd in cargo rustc readelf awk sha256sum mktemp; do
    command -v "$cmd" >/dev/null || fail "Ferramenta ausente: $cmd. No CachyOS: sudo pacman -S --needed base-devel rustup binutils util-linux"
done
for file in Cargo.toml Cargo.lock rust-toolchain.toml mod.toml icon.svg LICENSE README.md assets/logo.png THIRD_PARTY_NOTICES.md CHANGELOG.md ROADMAP.md docs/GUIDE.md images/banner.svg; do
    [[ -s "$file" ]] || fail "Arquivo ausente/vazio: $file"
done
export CARGO_TARGET_DIR="$ROOT/target"
export CARGO_INCREMENTAL=0
PHASE=toolchain
cargo --version
rustc --version --verbose
PHASE=build
printf '\n[1/4] cargo build --release --locked -p pengfm\n'
cargo build --release --locked -p pengfm
PHASE=tests
printf '\n[2/4] cargo test --release --locked -p pengfm\n'
cargo test --release --locked -p pengfm
PHASE=validate-elf
printf '\n[3/4] Validando ELF e símbolo de entrada\n'
BIN="$CARGO_TARGET_DIR/release/libpengfm.so"
[[ -s "$BIN" ]] || fail "Cargo não produziu $BIN"
LC_ALL=C readelf -h "$BIN" | grep -F 'Advanced Micro Devices X86-64' >/dev/null
LC_ALL=C readelf -h "$BIN" | grep -E 'Type:.*DYN' >/dev/null
LC_ALL=C readelf --dyn-syms --wide "$BIN" | awk '$7 != "UND" && $8 == "pengvin_mod_entry" {found=1} END {exit !found}'
PHASE=package
printf '\n[4/4] Empacotando mod validado\n'
STAGE=$(mktemp -d "$ROOT/.pengfm-stage.XXXXXX")
mkdir "$STAGE/pengfm"
cp -- "$BIN" mod.toml icon.svg LICENSE README.md "$STAGE/pengfm/"
cp -- assets/logo.png "$STAGE/pengfm/icon.png"
cp -- THIRD_PARTY_NOTICES.md CHANGELOG.md ROADMAP.md "$STAGE/pengfm/"
mkdir -p -- "$STAGE/pengfm/docs" "$STAGE/pengfm/images"
cp -- docs/GUIDE.md "$STAGE/pengfm/docs/"
cp -- images/banner.svg "$STAGE/pengfm/images/"
(cd "$STAGE/pengfm" && sha256sum libpengfm.so mod.toml icon.svg icon.png LICENSE README.md THIRD_PARTY_NOTICES.md CHANGELOG.md ROADMAP.md docs/GUIDE.md images/banner.svg) > "$STAGE/.build-ok"
(cd "$STAGE/pengfm" && sha256sum -c ../.build-ok)
mkdir -p dist
rm -rf -- dist/pengfm
mv -- "$STAGE/pengfm" dist/pengfm
mv -- "$STAGE/.build-ok" dist/.build-ok
PHASE=complete
printf '\nPASS: compilação, testes, ELF e pacote aprovados.\nMod: %s/dist/pengfm\nPróximo comando: bash instalar.sh\n' "$ROOT"
