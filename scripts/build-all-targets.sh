#!/usr/bin/env bash
set -euo pipefail

# Multi-target release builder for Nuflash.
# Usage: ./scripts/build-all-targets.sh [--list|--build]

MODE="${1:---list}"

# Read and strictly validate version from [workspace.package] in Cargo.toml.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERSION="$(bash "$SCRIPT_DIR/get-version.sh")"

TARGETS=(
  "aarch64-apple-darwin"
  "x86_64-apple-darwin"
  "x86_64-unknown-linux-gnu"
  "aarch64-unknown-linux-gnu"
  "x86_64-pc-windows-msvc"
  "aarch64-pc-windows-msvc"
)

case "$MODE" in
  --list)
    echo "Nuflash v${VERSION} — configured release targets:"
    for target in "${TARGETS[@]}"; do
      echo "  - $target"
    done
    ;;
  --build)
    for target in "${TARGETS[@]}"; do
      echo "Building Nuflash v${VERSION} for $target..."
      cargo build --release --target "$target" -p nuflash-app
    done
    ;;
  *)
    echo "Error: Unknown mode '$MODE'. Usage: $0 [--list|--build]" >&2
    exit 1
    ;;
esac
