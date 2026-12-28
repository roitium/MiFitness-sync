#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${RUSTUP_TOOLCHAIN:-}" ]]; then
  export RUSTUP_TOOLCHAIN=stable
fi

cd "$(dirname "$0")"
cargo build --locked --release --target wasm32-wasip2

rm -rf dist
mkdir -p dist
cp target/wasm32-wasip2/release/astrobox_kairo_probe.wasm dist/plugin.wasm
cp manifest.json dist/manifest.json

python3 - <<'PY'
import json
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

dist = Path("dist")
manifest = json.loads((dist / "manifest.json").read_text(encoding="utf-8"))
stem = manifest.get("id", "plugin").replace(".", "-")
archive = dist / f"{stem}-{manifest['version']}.abp"

with ZipFile(archive, "w", ZIP_DEFLATED) as package:
    package.write(dist / "manifest.json", "manifest.json")
    package.write(dist / "plugin.wasm", "plugin.wasm")

print(f"built {archive}")
PY
