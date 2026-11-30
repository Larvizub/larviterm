#!/bin/zsh
# Compila en release y crea dist/Larviterm.app (firma ad-hoc, para uso local).
set -euo pipefail
cd "${0:A:h}/.."
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=13.0

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=dist/Larviterm.app

cargo build --release

if [[ ! -f assets/Larviterm.icns || scripts/icon.swift -nt assets/Larviterm.icns ]]; then
  TMP=$(mktemp -d)
  swift scripts/icon.swift "$TMP/Larviterm.iconset"
  iconutil -c icns "$TMP/Larviterm.iconset" -o assets/Larviterm.icns
  rm -rf "$TMP"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/larviterm "$APP/Contents/MacOS/larviterm"
cp assets/Larviterm.icns "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Larviterm</string>
  <key>CFBundleDisplayName</key><string>Larviterm</string>
  <key>CFBundleIdentifier</key><string>com.larvizub.larviterm</string>
  <key>CFBundleExecutable</key><string>larviterm</string>
  <key>CFBundleIconFile</key><string>Larviterm</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleDevelopmentRegion</key><string>es</string>
  <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <!-- Los programas de los paneles piden permisos a través de la app. -->
  <key>NSDesktopFolderUsageDescription</key><string>Un programa en la terminal quiere acceder al Escritorio.</string>
  <key>NSDocumentsFolderUsageDescription</key><string>Un programa en la terminal quiere acceder a Documentos.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Un programa en la terminal quiere acceder a Descargas.</string>
  <key>NSAppleEventsUsageDescription</key><string>Un programa en la terminal quiere controlar otra app.</string>
  <key>NSMicrophoneUsageDescription</key><string>Un programa en la terminal quiere usar el micrófono.</string>
  <key>NSCameraUsageDescription</key><string>Un programa en la terminal quiere usar la cámara.</string>
</dict>
</plist>
PLIST
plutil -lint -s "$APP/Contents/Info.plist"
codesign --force --sign - "$APP"
echo "Lista: $PWD/$APP ($(du -sh "$APP" | cut -f1 | tr -d ' '))"
