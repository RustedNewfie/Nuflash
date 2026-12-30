#!/usr/bin/env bash
set -euo pipefail

# Build macOS .app bundle (in a temporary staging dir) and .dmg installer for Nuflash.
# Usage: ./scripts/build-macos-dmg.sh [arm64|x86_64|universal] [--skip-build]
# universal lipo-joins the arm64 + x86_64 release binaries (both must exist
# with --skip-build; without it both targets are built first).
# Logging is hybrid: by default arch/signing, per-crate Compiling lines and the final
# path/size/SHA-256 line are printed, and tool chatter (including hdiutil
# deprecation warnings) is suppressed; VERBOSE=1 shows everything.

VERBOSE="${VERBOSE:-0}"
export VERBOSE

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

ARCH="${1:-arm64}"
SKIP_BUILD=0
if [[ "${2:-}" == "--skip-build" ]]; then
  SKIP_BUILD=1
elif [[ -n "${2:-}" ]]; then
  echo "Error: Unknown flag '${2}'. Usage: $0 [arm64|x86_64|universal] [--skip-build]" >&2
  exit 1
fi
APP_NAME="Nuflash"
BUNDLE_ID="io.github.rustednewfie.nuflash"

# Read and strictly validate version from [workspace.package] in Cargo.toml.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERSION="$(bash "$SCRIPT_DIR/get-version.sh")"

xml_escape() {
  local s="$1"
  s="${s//&/&amp;}"
  s="${s//</&lt;}"
  s="${s//>/&gt;}"
  s="${s//\"/&quot;}"
  s="${s//\'/&apos;}"
  printf '%s' "$s"
}

case "$ARCH" in
  arm64)
    TARGET="aarch64-apple-darwin"
    ASSET_LABEL="apple-silicon"
    ;;
  x86_64)
    TARGET="x86_64-apple-darwin"
    ASSET_LABEL="intel"
    ;;
  universal)
    TARGET="universal-apple-darwin"
    ASSET_LABEL="universal"
    ;;
  *)
    echo "Error: Invalid arch '$ARCH'. Usage: $0 [arm64|x86_64|universal]" >&2
    exit 1
    ;;
esac

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  if [[ -n "${APPLE_NOTARY_PROFILE:-}" || ( -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ) || ( -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ) ]]; then
    SIGNING="Developer ID + notarization"
  else
    SIGNING="Developer ID (not notarized)"
  fi
else
  SIGNING="ad-hoc (not notarized)"
fi
echo "[$ASSET_LABEL] Nuflash v$VERSION ($TARGET), signing: $SIGNING"

if [[ ! -f "assets/Nuflash.icns" ]]; then
  echo "Error: Missing assets/Nuflash.icns. Run ./scripts/generate-icns.sh on macOS first." >&2
  exit 1
fi

BIN_PATH="target/$TARGET/release/nuflash"
if [[ "$ARCH" == "universal" ]]; then
  if [[ "$SKIP_BUILD" -eq 0 ]]; then
    echo "[$ASSET_LABEL] Building aarch64-apple-darwin + x86_64-apple-darwin..."
    cargo_build aarch64-apple-darwin
    cargo_build x86_64-apple-darwin
  fi
  for slice in aarch64-apple-darwin x86_64-apple-darwin; do
    if [[ ! -f "target/$slice/release/nuflash" ]]; then
      echo "Error: universal DMG needs target/$slice/release/nuflash (build it first or drop --skip-build)." >&2
      exit 1
    fi
  done
  mkdir -p "target/$TARGET/release"
  run_quiet lipo -create \
    "target/aarch64-apple-darwin/release/nuflash" \
    "target/x86_64-apple-darwin/release/nuflash" \
    -output "$BIN_PATH"
elif [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "[$ASSET_LABEL] Building $TARGET..."
  cargo_build "$TARGET"
elif [[ ! -f "$BIN_PATH" ]]; then
  echo "Error: --skip-build requested, but $BIN_PATH does not exist." >&2
  exit 1
fi

# Stage .app outside dist/ so dist/ holds only final release archives (R2-04).
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT
APP_BUNDLE="$STAGE_DIR/$APP_NAME.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" dist

cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/nuflash"
chmod +x "$APP_BUNDLE/Contents/MacOS/nuflash"
cp "assets/Nuflash.icns" "$APP_BUNDLE/Contents/Resources/Nuflash.icns"

ESCAPED_VERSION="$(xml_escape "$VERSION")"
cat > "$APP_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleExecutable</key><string>nuflash</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleIconFile</key><string>Nuflash.icns</string>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$ESCAPED_VERSION</string>
  <key>CFBundleVersion</key><string>$ESCAPED_VERSION</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright © RustedNewfie (MIT)</string>
</dict>
</plist>
EOF

# Optional Developer ID signing hook gated on CI secrets.
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  run_quiet codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$APP_BUNDLE"
  if [[ "$VERBOSE" == "1" ]]; then
    codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"
  else
    run_quiet codesign --verify --deep --strict "$APP_BUNDLE"
  fi
else
  # Companion parity: ad-hoc sign so Gatekeeper shows the recoverable
  # "Open Anyway" path instead of treating the app as damaged.
  run_quiet codesign --force --deep --sign - "$APP_BUNDLE"
fi
ln -s /Applications "$STAGE_DIR/Applications"
if [[ -f "assets/dmg_background.png" ]]; then
  mkdir -p "$STAGE_DIR/.background"
  cp "assets/dmg_background.png" "$STAGE_DIR/.background/dmg_background.png"
fi

# Companion asset scheme: Nuflash-<version>-<apple-silicon|intel|universal>.dmg
DMG_OUT="dist/Nuflash-${VERSION}-${ASSET_LABEL}.dmg"
MOUNTED_DEV=""
cleanup_mount() {
  if [[ -n "${MOUNTED_DEV:-}" ]]; then
    run_quiet hdiutil detach "$MOUNTED_DEV" -force -quiet || true
    MOUNTED_DEV=""
  fi
}
trap 'cleanup_mount; rm -rf "$STAGE_DIR"' EXIT
if [[ -f "assets/dmg_background.png" ]]; then
  # Companion-parity styled DMG: background image, drag-to-Applications layout.
  # RW image must live outside the staged srcfolder.
  RW_DMG="dist/.Nuflash-${VERSION}-${ASSET_LABEL}-rw.$$.dmg"
  run_quiet hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE_DIR" -fs HFS+ -ov -format UDRW "$RW_DMG"
  # attach output is parsed for device/mount point; keep it off the log
  # unless VERBOSE=1, and drop deprecation warnings from stderr.
  ATTACH_ERR="$(mktemp)"
  ATTACH_STATUS=0
  ATTACH_OUT="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG" 2>"$ATTACH_ERR")" || ATTACH_STATUS=$?
  if [[ "$ATTACH_STATUS" -ne 0 ]]; then
    grep -viE 'deprecat' "$ATTACH_ERR" >&2 || true
    rm -f "$ATTACH_ERR"
    exit "$ATTACH_STATUS"
  fi
  if [[ "$VERBOSE" == "1" ]]; then
    printf '%s\n' "$ATTACH_OUT"
    cat "$ATTACH_ERR" >&2
  fi
  rm -f "$ATTACH_ERR"
  MOUNTED_DEV="$(printf '%s\n' "$ATTACH_OUT" | awk '/^\/dev\// {print $1; exit}')"
  MOUNT_DIR="$(printf '%s\n' "$ATTACH_OUT" | awk -F'\t' '/\/Volumes\// {print $NF; exit}')"
  if [[ -n "$MOUNT_DIR" && -d "$MOUNT_DIR" ]]; then
    VOL_NAME="$(basename "$MOUNT_DIR")"
    VOL_NAME_AS="${VOL_NAME//\\/\\\\}"
    VOL_NAME_AS="${VOL_NAME_AS//\"/\\\"}"
    sleep 1
    if ! run_quiet osascript <<APPLESCRIPT
tell application "Finder"
  tell disk "${VOL_NAME_AS}"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    -- Window size 660x472 pt = 660x440 pt Retina background (1320x880 px @ 144 DPI) + 32 pt titlebar.
    -- Drop-zone boxes are centered at x=152 and x=508 (y=126..306, center y=216).
    -- Positioning 128 pt icons at y=198 centers the icon+caption unit vertically inside each box.
    set the bounds of container window to {100, 100, 760, 572}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 128
    set text size of viewOptions to 12
    set background picture of viewOptions to file ".background:dmg_background.png"
    set position of item "Nuflash.app" of container window to {152, 198}
    set position of item "Applications" of container window to {508, 198}
    close
    open
    update without registering applications
    delay 1
    close
  end tell
end tell
APPLESCRIPT
    then
      echo "Warning: Finder DMG layout customization skipped (headless session?)." >&2
    fi
    sync
  fi
  cleanup_mount
  run_quiet hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -ov -o "$DMG_OUT"
  rm -f "$RW_DMG"
else
  if ! run_quiet hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_OUT"; then
    echo "hdiutil busy; retrying once after brief pause..." >&2
    sleep 2
    run_quiet hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_OUT"
  fi
fi

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  run_quiet codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$DMG_OUT"
fi

# Optional notarization hook: prefer keychain profile or App Store Connect API key
# so no app-specific password is exposed on the command line.
NOTARIZED=0
if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
  echo "[$ASSET_LABEL] Notarizing via keychain profile..."
  run_quiet xcrun notarytool submit "$DMG_OUT" \
    --keychain-profile "$APPLE_NOTARY_PROFILE" \
    --wait
  NOTARIZED=1
elif [[ -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
  echo "[$ASSET_LABEL] Notarizing via App Store Connect API key..."
  run_quiet xcrun notarytool submit "$DMG_OUT" \
    --key "$APPLE_API_KEY_PATH" \
    --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER" \
    --wait
  NOTARIZED=1
elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ]]; then
  echo "Warning: APPLE_APP_PASSWORD passed via argv; prefer APPLE_NOTARY_PROFILE or App Store Connect API key." >&2
  run_quiet xcrun notarytool submit "$DMG_OUT" \
    --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" \
    --password "$APPLE_APP_PASSWORD" \
    --wait
  NOTARIZED=1
fi

if [[ "$NOTARIZED" -eq 1 ]]; then
  run_quiet xcrun stapler staple "$DMG_OUT"
  run_quiet xcrun stapler validate "$DMG_OUT"
  if [[ "$VERBOSE" == "1" ]]; then
    spctl --assess --type open --context context:primary-signature --verbose "$DMG_OUT"
  else
    run_quiet spctl --assess --type open --context context:primary-signature "$DMG_OUT"
  fi
fi

# Hybrid summary: path, size and SHA-256 (asset naming unchanged).
DMG_SIZE="$(wc -c < "$DMG_OUT" | tr -d ' ')"
if command -v shasum >/dev/null 2>&1; then
  DMG_SHA256="$(shasum -a 256 "$DMG_OUT" | awk '{print $1}')"
elif command -v sha256sum >/dev/null 2>&1; then
  DMG_SHA256="$(sha256sum "$DMG_OUT" | awk '{print $1}')"
else
  DMG_SHA256="unavailable"
fi
echo "[$ASSET_LABEL] $DMG_OUT (${DMG_SIZE} bytes, sha256 $DMG_SHA256)"
