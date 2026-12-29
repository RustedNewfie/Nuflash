#!/usr/bin/env bash
set -euo pipefail

# Companion-parity version sync check: Cargo.toml [workspace.package] is the
# single source of truth; every surface repeating the version must match.
# Nuflash JS lockfile is bun.lock (not package-lock.json, unlike companions).

cd "$(dirname "$0")/.."

cargo_ver="$(bash scripts/get-version.sh)"
if [[ -z "$cargo_ver" ]]; then
  echo "ERROR: Could not parse version from Cargo.toml" >&2
  exit 1
fi

fail=0
check_contains() {
  local file="$1"
  local expected="$2"
  local label="$3"
  if [[ ! -f "$file" ]]; then
    echo "ERROR: Missing file: $file" >&2
    fail=1
    return
  fi
  if ! grep -Fq "$expected" "$file"; then
    echo "ERROR: $label out of sync in $file (expected '$expected')" >&2
    fail=1
  fi
}

check_contains "package.json" "\"version\": \"$cargo_ver\"" "package.json version"
check_contains "README.md" "v$cargo_ver" "README.md version reference"
check_contains "USER_GUIDE.md" "v$cargo_ver" "USER_GUIDE.md version reference"
check_contains "SKILL.md" "v$cargo_ver" "SKILL.md version reference"
check_contains "installer/windows/nuflash.iss" "#define AppVersion \"$cargo_ver\"" "Inno Setup AppVersion"
check_contains "installer/linux/io.github.rustednewfie.nuflash.metainfo.xml" "<release version=\"$cargo_ver\"" "AppStream metainfo release entry"

for required in \
  "assets/icon.ico" \
  "assets/icon.png" \
  "assets/dmg_background.png" \
  "scripts/build-windows.ps1" \
  "scripts/build-appimage.sh" \
  "scripts/build-universal.sh" \
  "scripts/build-macos-dmg.sh" \
  "installer/linux/io.github.rustednewfie.nuflash.desktop" \
  "installer/linux/io.github.rustednewfie.nuflash.metainfo.xml" \
  "installer/windows/nuflash.iss"; do
  if [[ ! -f "$required" ]]; then
    echo "ERROR: Missing required packaging file: $required" >&2
    fail=1
  fi
done

# Every workspace member in Cargo.lock must carry the workspace version.
if [[ -f "Cargo.lock" ]]; then
  for member in nuflash-app nuflash-catalog nuflash-core nuflash-esp nuflash-i18n; do
    lock_ver="$(awk -v pkg="$member" '
      $0 == "[[package]]" { in_pkg = 1; is_member = 0; next }
      in_pkg && $0 == "name = \"" pkg "\"" { is_member = 1; next }
      in_pkg && is_member && $0 ~ /^version = / {
        gsub(/^version = "|"/, "", $0)
        print
        exit
      }
    ' Cargo.lock)"
    if [[ "$lock_ver" != "$cargo_ver" ]]; then
      echo "ERROR: Cargo.lock $member version out of sync (got '$lock_ver', expected '$cargo_ver')" >&2
      fail=1
    fi
  done
else
  echo "ERROR: Missing required lockfile: Cargo.lock (required for --locked Rust builds)" >&2
  fail=1
fi

if [[ ! -f "bun.lock" ]]; then
  echo "ERROR: Missing required lockfile: bun.lock (required for bun install --frozen-lockfile)" >&2
  fail=1
fi

if [[ "$fail" -ne 0 ]]; then
  exit 1
fi

echo "OK: version $cargo_ver synced across Cargo.toml, Cargo.lock, package.json, installer/windows/nuflash.iss, metainfo, and docs."
