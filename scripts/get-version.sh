#!/usr/bin/env bash
set -euo pipefail

# Extract [workspace.package].version strictly from Cargo.toml (single source of truth).
VERSION="$(awk '
  /^\[workspace\.package\]/ { in_ws=1; next }
  /^\[/ { in_ws=0 }
  in_ws && $0 ~ /^[[:space:]]*version[[:space:]]*=/ {
    sub(/^[^"]*"/, ""); sub(/".*$/, ""); print; exit
  }
' Cargo.toml)"

if [[ -z "$VERSION" ]]; then
  echo "Error: Could not read [workspace.package] version from Cargo.toml" >&2
  exit 1
fi

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: Invalid semver version '$VERSION' in Cargo.toml" >&2
  exit 1
fi

printf '%s\n' "$VERSION"
