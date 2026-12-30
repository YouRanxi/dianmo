#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:?usage: package-macos.sh <version> <binary-path> [arch-label]}"
BIN_PATH="${2:?usage: package-macos.sh <version> <binary-path> [arch-label]}"
ARCH_LABEL="${3:-universal}"

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/dianmo-mac-pkg.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP_NAME="点墨.app"
APP_DIR="$STAGE_DIR/$APP_NAME"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/dianmo"
chmod +x "$APP_DIR/Contents/MacOS/dianmo"

# Build AppIcon.icns from the repo's 512x512 brand PNG using built-in sips + iconutil.
ICONSET="$STAGE_DIR/AppIcon.iconset"
SRC_PNG="$ROOT_DIR/assets/brand/png/icon-512.png"
mkdir -p "$ICONSET"
if [[ -f "$SRC_PNG" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$SRC_PNG" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    dbl=$((sz * 2))
    sips -z "$dbl" "$dbl" "$SRC_PNG" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
fi

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>点墨</string>
  <key>CFBundleExecutable</key>
  <string>dianmo</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>rs.mdrs.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>点墨</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key>
      <string>Markdown Document</string>
      <key>CFBundleTypeRole</key>
      <string>Editor</string>
      <key>LSHandlerRank</key>
      <string>Alternate</string>
      <key>CFBundleTypeExtensions</key>
      <array>
        <string>md</string>
        <string>markdown</string>
        <string>mdown</string>
        <string>txt</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
EOF

# Ad-hoc sign so Apple Silicon macOS accepts the bundle locally.
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$APP_DIR"
fi

mkdir -p "$ROOT_DIR/dist"
TAR_OUT="$ROOT_DIR/dist/dianmo-macos-${ARCH_LABEL}-${VERSION}.tar.gz"
tar -czf "$TAR_OUT" -C "$STAGE_DIR" "$APP_NAME"

DMG_STAGE="$STAGE_DIR/dmg"
mkdir -p "$DMG_STAGE"
cp -R "$APP_DIR" "$DMG_STAGE/$APP_NAME"
ln -s /Applications "$DMG_STAGE/Applications"

DMG_OUT="$ROOT_DIR/dist/dianmo-macos-${ARCH_LABEL}-${VERSION}.dmg"
rm -f "$DMG_OUT"
hdiutil create -volname "点墨 ${VERSION}" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_OUT" >/dev/null

ls -lh "$DMG_OUT" "$TAR_OUT"
