#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:?usage: package-linux.sh <version> <binary-path> [arch]}"
BIN_PATH="${2:?usage: package-linux.sh <version> <binary-path> [arch]}"
ARCH="${3:-x86_64}"
DEB_ARCH="amd64"
if [[ "$ARCH" == "aarch64" || "$ARCH" == "arm64" ]]; then
  DEB_ARCH="arm64"
fi

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/dianmo-linux-pkg.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

mkdir -p "$ROOT_DIR/dist"

# 1. Portable tarball (binary + desktop entry + icon + user-local installer)
TAR_ROOT="$STAGE_DIR/dianmo-${VERSION}"
mkdir -p "$TAR_ROOT"
cp "$BIN_PATH" "$TAR_ROOT/dianmo"
chmod 755 "$TAR_ROOT/dianmo"
cp "$ROOT_DIR/assets/brand/icon.svg" "$TAR_ROOT/dianmo.svg"
cp "$ROOT_DIR/assets/brand/png/icon-256.png" "$TAR_ROOT/dianmo.png"

cat > "$TAR_ROOT/dianmo.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=点墨
GenericName=Markdown Editor
Comment=轻量、离线、即时渲染的 Markdown 编辑器
Exec=dianmo %F
Icon=dianmo
Terminal=false
Categories=Office;TextEditor;Utility;
MimeType=text/markdown;text/x-markdown;text/plain;
StartupNotify=true
EOF

cat > "$TAR_ROOT/install.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" \
  "$HOME/.local/share/icons/hicolor/scalable/apps" \
  "$HOME/.local/share/icons/hicolor/256x256/apps"
install -m 755 "$HERE/dianmo" "$HOME/.local/bin/dianmo"
install -m 644 "$HERE/dianmo.svg" "$HOME/.local/share/icons/hicolor/scalable/apps/dianmo.svg"
install -m 644 "$HERE/dianmo.png" "$HOME/.local/share/icons/hicolor/256x256/apps/dianmo.png"
sed "s|^Exec=dianmo|Exec=$HOME/.local/bin/dianmo|" "$HERE/dianmo.desktop" \
  > "$HOME/.local/share/applications/dianmo.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$HOME/.local/share/applications" || true
echo "已安装点墨到 $HOME/.local/bin/dianmo"
EOF
chmod 755 "$TAR_ROOT/install.sh"

TAR_OUT="$ROOT_DIR/dist/dianmo-linux-${ARCH}-${VERSION}.tar.gz"
tar -czf "$TAR_OUT" -C "$STAGE_DIR" "dianmo-${VERSION}"

# 2. Debian / Ubuntu .deb package (when dpkg-deb is available)
if command -v dpkg-deb >/dev/null 2>&1; then
  DEB_ROOT="$STAGE_DIR/deb"
  mkdir -p "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps" \
    "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps"

  install -m 755 "$BIN_PATH" "$DEB_ROOT/usr/bin/dianmo"
  install -m 644 "$TAR_ROOT/dianmo.desktop" "$DEB_ROOT/usr/share/applications/dianmo.desktop"
  install -m 644 "$ROOT_DIR/assets/brand/icon.svg" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/dianmo.svg"
  install -m 644 "$ROOT_DIR/assets/brand/png/icon-256.png" "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps/dianmo.png"

  INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
  cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: dianmo
Version: ${VERSION}
Section: editors
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libgtk-3-0 | libgtk-3-0t64, libwebkit2gtk-4.1-0
Maintainer: YouRanxi <https://github.com/YouRanxi/dianmo>
Description: 点墨 (mdrs) - 本地优先的离线所见即所得 Markdown 编辑器
 基于 Rust 增量引擎与原生 WebView 的轻量级离线 Markdown 写作工具，支持 KaTeX 数学公式、Mermaid 图表与 HTML/PDF/PNG/Word 导出。
EOF

  DEB_OUT="$ROOT_DIR/dist/dianmo-linux-${DEB_ARCH}-${VERSION}.deb"
  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_OUT" >/dev/null
  ls -lh "$DEB_OUT" "$TAR_OUT"
else
  ls -lh "$TAR_OUT"
fi
