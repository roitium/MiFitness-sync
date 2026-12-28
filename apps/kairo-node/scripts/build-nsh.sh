#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$APP_DIR/../.." && pwd)"
NSH="$REPO_ROOT/toolchains/nsh/cli/nsh/bin/nsh"
OUT="${KAIRO_NSH_OUT:-$APP_DIR/app/build/generated/assets}/nsh"

mkdir -p "$(dirname "$OUT")"
rm -rf "$OUT"
cd "$APP_DIR/nsh"
# The NSH component crate needs a newer compiler than the protocol workspace.
RUSTUP_TOOLCHAIN="${KAIRO_NSH_TOOLCHAIN:-stable}" "$NSH" build App.tsx --release --out "$OUT"
