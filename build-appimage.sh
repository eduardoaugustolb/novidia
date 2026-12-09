#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$REPO_DIR/desktop"
OUT_DIR="$REPO_DIR/dist"
WORK_DIR="$DESKTOP_DIR/target/appimage"
APPDIR="$WORK_DIR/novidia-app.AppDir"
APPIMAGE_NAME="novidia-app-x86_64.AppImage"
APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
NO_BUILD=0

usage() {
  cat <<'EOF'
Uso: ./build-appimage.sh [opções]

Compila o aplicativo desktop novidia-app em modo release e empacota um AppImage
(Linux x86_64) em dist/novidia-app-x86_64.AppImage.

Opções:
  --no-build         Pula o `cargo build --release` quando o binário já existe
  --out-dir <dir>    Diretório de saída do AppImage (padrão: ./dist)
  -h, --help         Exibe esta ajuda
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-build)
      NO_BUILD=1
      shift
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || { echo "Falta valor para --out-dir" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Opção desconhecida: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

RELEASE_BIN="$DESKTOP_DIR/target/release/novidia-app"
if [[ $NO_BUILD -eq 0 ]] || [[ ! -x "$RELEASE_BIN" ]]; then
  echo "Compilando novidia-app (release)..."
  cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" --release -p novidia-app --bin novidia-app
fi

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps" \
  "$OUT_DIR"

cp "$RELEASE_BIN" "$APPDIR/usr/bin/novidia-app"
if command -v strip >/dev/null 2>&1; then
  strip "$APPDIR/usr/bin/novidia-app"
fi
chmod +x "$APPDIR/usr/bin/novidia-app"

cat <<'EOF' > "$APPDIR/AppRun"
#!/bin/sh
set -eu
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/novidia-app" "$@"
EOF
chmod +x "$APPDIR/AppRun"

cat <<'EOF' > "$APPDIR/novidia.desktop"
[Desktop Entry]
Type=Application
Name=Novidia
Comment=Aplicativo desktop nativo do Novidia
Exec=novidia-app
Icon=novidia
Categories=Development;Utility;
Terminal=false
EOF
if [[ -n "${NOVIDIA_VERSION:-}" ]]; then
  printf 'Version=%s\nX-AppImage-Version=%s\n' "$NOVIDIA_VERSION" "$NOVIDIA_VERSION" >> "$APPDIR/novidia.desktop"
fi
cp "$APPDIR/novidia.desktop" "$APPDIR/usr/share/applications/novidia.desktop"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPDIR/novidia.desktop"
fi

cp "$REPO_DIR/brand/engraving.png" "$APPDIR/novidia.png"
cp "$REPO_DIR/brand/engraving.png" "$APPDIR/.DirIcon"
cp "$REPO_DIR/brand/engraving.png" "$APPDIR/usr/share/icons/hicolor/512x512/apps/novidia.png"

APPIMAGETOOL_CMD=""
if command -v appimagetool >/dev/null 2>&1; then
  APPIMAGETOOL_CMD="appimagetool"
else
  CACHED_TOOL="$WORK_DIR/appimagetool-x86_64.AppImage"
  if [[ ! -x "$CACHED_TOOL" ]]; then
    echo "Baixando appimagetool..."
    curl -fsSL -o "$CACHED_TOOL" "$APPIMAGETOOL_URL"
    chmod +x "$CACHED_TOOL"
  fi
  APPIMAGETOOL_CMD="$CACHED_TOOL"
fi

OUT_PATH="$OUT_DIR/$APPIMAGE_NAME"
rm -f "$OUT_PATH" "$OUT_PATH.sha256"

echo "Empacotando AppImage em $OUT_PATH..."
if [[ "$APPIMAGETOOL_CMD" == *.AppImage ]]; then
  ARCH=x86_64 "$APPIMAGETOOL_CMD" --appimage-extract-and-run "$APPDIR" "$OUT_PATH"
else
  ARCH=x86_64 "$APPIMAGETOOL_CMD" "$APPDIR" "$OUT_PATH"
fi

chmod +x "$OUT_PATH"
(
  cd "$OUT_DIR"
  sha256sum "$APPIMAGE_NAME" > "$APPIMAGE_NAME.sha256"
)

echo "AppImage gerado: $OUT_PATH"
