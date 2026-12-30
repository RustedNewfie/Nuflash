#!/usr/bin/env bash
set -euo pipefail

# Build all three macOS DMGs (universal + Apple Silicon + Intel), companion
# parity with Nuflow/Nufolio/Nuframe. Requires macOS (lipo/hdiutil/codesign).
# Usage: bash scripts/build-universal.sh [--skip-build]
#   --skip-build reuses target/<triple>/release/nuflash for both slices.
# Logging is hybrid: by default arch/signing summary, per-crate Compiling lines and one
# path/size/SHA-256 line per DMG are printed, and tool chatter (including
# hdiutil deprecation warnings) is suppressed; VERBOSE=1 shows everything.

cd "$(dirname "$0")/.."

VERBOSE="${VERBOSE:-0}"
export VERBOSE

SKIP_BUILD=0
if [[ "${1:-}" == "--skip-build" ]]; then
  SKIP_BUILD=1
elif [[ -n "${1:-}" ]]; then
  echo "Error: Unknown flag '${1}'. Usage: $0 [--skip-build]" >&2
  exit 1
fi

VERSION="$(bash scripts/get-version.sh)"
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  if [[ -n "${APPLE_NOTARY_PROFILE:-}" || ( -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ) || ( -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ) ]]; then
    SIGNING="Developer ID + notarization"
  else
    SIGNING="Developer ID (not notarized)"
  fi
else
  SIGNING="ad-hoc (not notarized)"
fi
echo "Nuflash v$VERSION - macOS DMGs"
echo "  archs:   universal, apple-silicon (arm64), intel (x86_64)"
echo "  signing: $SIGNING"
echo "  output:  dist/Nuflash-${VERSION}-{universal,apple-silicon,intel}.dmg"
if [[ "$VERBOSE" != "1" ]]; then
  echo "  (quiet logging; VERBOSE=1 for full tool output)"
fi

# Suppress tool output (incl. deprecation warnings) unless VERBOSE=1;
# on failure the captured output is shown (minus deprecation warnings).
run_quiet() {
  if [[ "$VERBOSE" == "1" ]]; then
    "$@"
    return
  fi
  local log_file status
  log_file="$(mktemp)"
  if "$@" >"$log_file" 2>&1; then
    rm -f "$log_file"
  else
    status=$?
    grep -viE 'deprecat' "$log_file" >&2 || true
    rm -f "$log_file"
    return "$status"
  fi
}

cargo_build() {
  echo "[$1] cargo build --release --locked -p nuflash-app"
  if [[ "$VERBOSE" == "1" ]]; then
    cargo build --release --locked --target "$1" -p nuflash-app
    return
  fi
  # Stream per-crate Compiling lines live; suppress other cargo chatter on
  # success, replay it (minus Compiling/deprecation) on failure.
  local log_file status=0
  log_file="$(mktemp "${TMPDIR:-/tmp}/nuflash-build.XXXXXX")"
  ( set +o pipefail
    cargo build --release --locked --target "$1" -p nuflash-app 2>&1 | awk -v log_file="$log_file" '
      { print >> log_file; fflush(log_file) }
      /^[[:space:]]*Compiling / { print; fflush() }
    '
    exit "${PIPESTATUS[0]}"
  ) || status=$?
  if [[ "$status" -ne 0 ]]; then
    grep -viE 'deprecat' "$log_file" | grep -Ev '^[[:space:]]*Compiling ' >&2 || true
  fi
  rm -f "$log_file"
  return "$status"
}

run_quiet bash scripts/generate-icns.sh

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "Building aarch64-apple-darwin + x86_64-apple-darwin..."
  cargo_build aarch64-apple-darwin
  cargo_build x86_64-apple-darwin
fi

bash scripts/build-macos-dmg.sh universal --skip-build
bash scripts/build-macos-dmg.sh arm64 --skip-build
bash scripts/build-macos-dmg.sh x86_64 --skip-build

echo "Done: 3 DMGs in dist/"
