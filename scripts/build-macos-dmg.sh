#!/usr/bin/env bash
set -euo pipefail

# Build macOS .app bundle (in a temporary staging dir) and .dmg installer for Nuflash.
# Usage: ./scripts/build-macos-dmg.sh [arm64|x86_64] [--skip-build]

ARCH="${1:-arm64}"
SKIP_BUILD=0
if [[ "${2:-}" == "--skip-build" ]]; then
  SKIP_BUILD=1
elif [[ -n "${2:-}" ]]; then
  echo "Error: Unknown flag '${2}'. Usage: $0 [arm64|x86_64] [--skip-build]" >&2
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
    ;;
  x86_64)
    TARGET="x86_64-apple-darwin"
    ;;
  *)
    echo "Error: Invalid arch '$ARCH'. Usage: $0 [arm64|x86_64]" >&2
    exit 1
    ;;
esac

if [[ ! -f "assets/Nuflash.icns" ]]; then
  echo "Error: Missing assets/Nuflash.icns. Run ./scripts/generate-icns.sh on macOS first." >&2
  exit 1
fi

BIN_PATH="target/$TARGET/release/nuflash"
if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "Building $APP_NAME v$VERSION for $TARGET..."
  cargo build --release --target "$TARGET" -p nuflash-app
elif [[ ! -f "$BIN_PATH" ]]; then
  echo "Error: --skip-build requested, but $BIN_PATH does not exist." >&2
  exit 1
fi

# Stage .app outside dist/ so dist/ holds only final release archives (R2-04).
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT
APP_BUNDLE="$STAGE_DIR/$APP_NAME.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" dist

cp "target/$TARGET/release/nuflash" "$APP_BUNDLE/Contents/MacOS/nuflash"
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
  <key>NSHumanReadableCopyright</key><string>Copyright © RustedNewfie (MIT OR Apache-2.0)</string>
</dict>
</plist>
EOF

# Optional Developer ID signing hook gated on CI secrets.
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  echo "Signing $APP_BUNDLE with Developer ID..."
  codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$APP_BUNDLE"
  codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"
else
  echo "Note: MACOS_SIGN_IDENTITY not set; producing unsigned beta bundle."
fi

DMG_OUT="dist/nuflash-${VERSION}-${TARGET}.dmg"
if ! hdiutil create -volname "$APP_NAME" -srcfolder "$APP_BUNDLE" -ov -format UDZO "$DMG_OUT"; then
  echo "hdiutil busy; retrying once after brief pause..." >&2
  sleep 2
  hdiutil create -volname "$APP_NAME" -srcfolder "$APP_BUNDLE" -ov -format UDZO "$DMG_OUT"
fi

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  echo "Signing $DMG_OUT with Developer ID..."
  codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$DMG_OUT"
fi

# Optional notarization hook: prefer keychain profile or App Store Connect API key
# so no app-specific password is exposed on the command line.
NOTARIZED=0
if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
  echo "Submitting $DMG_OUT for notarization via keychain profile..."
  xcrun notarytool submit "$DMG_OUT" \
    --keychain-profile "$APPLE_NOTARY_PROFILE" \
    --wait
  NOTARIZED=1
elif [[ -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
  echo "Submitting $DMG_OUT for notarization via App Store Connect API key..."
  xcrun notarytool submit "$DMG_OUT" \
    --key "$APPLE_API_KEY_PATH" \
    --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER" \
    --wait
  NOTARIZED=1
elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ]]; then
  echo "Warning: APPLE_APP_PASSWORD passed via argv; prefer APPLE_NOTARY_PROFILE or App Store Connect API key." >&2
  xcrun notarytool submit "$DMG_OUT" \
    --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" \
    --password "$APPLE_APP_PASSWORD" \
    --wait
  NOTARIZED=1
fi

if [[ "$NOTARIZED" -eq 1 ]]; then
  xcrun stapler staple "$DMG_OUT"
  xcrun stapler validate "$DMG_OUT"
  spctl --assess --type open --context context:primary-signature --verbose "$DMG_OUT"
fi

echo "Created $DMG_OUT"
