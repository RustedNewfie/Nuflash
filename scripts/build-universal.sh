#!/usr/bin/env bash
set -euo pipefail

# Build all three macOS DMGs (universal + Apple Silicon + Intel), companion
# parity with Nuflow/Nufolio/Nuframe. Requires macOS (lipo/hdiutil/codesign).
# Usage: bash scripts/build-universal.sh [--skip-build]
#   --skip-build reuses target/<triple>/release/nuflash for both slices.

cd "$(dirname "$0")/.."

SKIP_BUILD=0
if [[ "${1:-}" == "--skip-build" ]]; then
  SKIP_BUILD=1
elif [[ -n "${1:-}" ]]; then
  echo "Error: Unknown flag '${1}'. Usage: $0 [--skip-build]" >&2
  exit 1
fi

bash scripts/generate-icns.sh

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  cargo build --release --locked --target aarch64-apple-darwin -p nuflash-app
  cargo build --release --locked --target x86_64-apple-darwin -p nuflash-app
fi

bash scripts/build-macos-dmg.sh universal --skip-build
bash scripts/build-macos-dmg.sh arm64 --skip-build
bash scripts/build-macos-dmg.sh x86_64 --skip-build
