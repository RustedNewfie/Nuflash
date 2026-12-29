#!/usr/bin/env bash
set -euo pipefail

# Generate assets/Nuflash.icns from the repository app icon on macOS.
# Requires macOS `sips` and `iconutil`.

SRC="${1:-src/assets/images/nuflash_app_icon_1798544185859.jpg}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
ICONSET="$TMP_DIR/Nuflash.iconset"
mkdir -p "$ICONSET" assets

for tool in sips iconutil; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Error: Required macOS tool '$tool' not found in PATH." >&2
    exit 1
  fi
done

if [[ ! -f "$SRC" ]]; then
  echo "Error: Source icon not found at $SRC" >&2
  exit 1
fi

for size in 16 32 128 256 512; do
  sips -s format png -z "$size" "$size" "$SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -s format png -z "$double" "$double" "$SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done

iconutil -c icns "$ICONSET" -o assets/Nuflash.icns
echo "Generated assets/Nuflash.icns"
