#!/bin/zsh
# Comprueba desde macOS que el código compila para Windows (sin enlazar ni
# ejecutar). Las dependencias en C (SQLite, Oniguruma) no hacen falta para
# `cargo check`: un compilador falso deja sus objetos vacíos.
#
#   ./scripts/check-windows.sh            # la app
#   ./scripts/check-windows.sh --tests    # también las pruebas
set -euo pipefail
cd "${0:A:h}/.."
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
rustup target add x86_64-pc-windows-msvc >/dev/null 2>&1 || true

tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
cat > "$tools/fake-clang-cl" <<'SH'
#!/bin/sh
for a in "$@"; do
  case "$a" in
    -E|/E) exit 1 ;;
    -Fo*) : > "${a#-Fo}" ;;
    /Fo*) : > "${a#/Fo}" ;;
  esac
done
SH
cat > "$tools/fake-lib" <<'SH'
#!/bin/sh
for a in "$@"; do
  case "$a" in
    -out:*|-OUT:*|/out:*|/OUT:*) : > "${a#*:}" ;;
  esac
done
SH
chmod +x "$tools"/*
export CC_x86_64_pc_windows_msvc="$tools/fake-clang-cl"
export AR_x86_64_pc_windows_msvc="$tools/fake-lib"
cargo clippy --target x86_64-pc-windows-msvc --target-dir "${CARGO_TARGET_DIR:-target}/windows-check" "$@"
