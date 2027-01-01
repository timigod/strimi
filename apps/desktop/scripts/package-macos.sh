#!/bin/sh
# Build Strimi.app and Strimi.dmg on an Apple Silicon Mac.
#
#   scripts/package-macos.sh                          sign for this Mac only
#   scripts/package-macos.sh --sign "Developer ID Application: Name (TEAM)"
#   scripts/package-macos.sh --no-dmg                 stop after the app
#
# A Developer ID build still needs notarytool before other Macs open it freely.
set -eu
cd "$(dirname "$0")/.."
identity=-
dmg=yes
while [ $# -gt 0 ]; do
  case $1 in
    --sign) [ $# -gt 1 ] || { echo "--sign needs an identity." >&2; exit 2; }; identity=$2; shift 2 ;;
    --no-dmg) dmg=no; shift ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done
[ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] || { echo "Run this on an Apple Silicon Mac." >&2; exit 1; }
command -v blood >/dev/null || { echo "Add Blood to PATH first. See README.md." >&2; exit 1; }

version=${STRIMI_DESKTOP_VERSION:-0.1.0}
build=${STRIMI_DESKTOP_BUILD:-$(git rev-list --count HEAD 2>/dev/null || echo 1)}
out=artifacts/macos
app=$out/Strimi.app
work=$(mktemp -d "${TMPDIR:-/tmp}/strimi-package.XXXXXX")
trap 'rm -rf "$work"' EXIT

: "${MACOSX_DEPLOYMENT_TARGET:=$(sw_vers -productVersion | cut -d. -f1).0}"
export MACOSX_DEPLOYMENT_TARGET
new=$work/Strimi.app
mkdir -p "$out" "$new/Contents/MacOS" "$new/Contents/Resources" "$work/strimi.iconset"
blood build --release -o "$new/Contents/MacOS/strimi"

for size in 16 32 128 256 512; do
  sips -z $size $size assets/icon.png --out "$work/strimi.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double assets/icon.png --out "$work/strimi.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/strimi.iconset" -o "$new/Contents/Resources/strimi.icns"

cat > "$new/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>build.context.strimi.desktop</string>
  <key>CFBundleName</key><string>Strimi</string>
  <key>CFBundleDisplayName</key><string>Strimi</string>
  <key>CFBundleExecutable</key><string>strimi</string>
  <key>CFBundleIconFile</key><string>strimi</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$build</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
  <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSLocalNetworkUsageDescription</key><string>Strimi plays films from a server on your network.</string>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict>
</plist>
PLIST
plutil -lint "$new/Contents/Info.plist" >/dev/null

# The media engine is installed separately, so a hardened build must be allowed to load it.
if [ "$identity" = - ]; then
  codesign --force --sign - "$new"
else
  cat > "$work/strimi.entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.cs.disable-library-validation</key><true/></dict></plist>
PLIST
  codesign --force --options runtime --timestamp --entitlements "$work/strimi.entitlements" --sign "$identity" "$new"
fi
codesign --verify --strict "$new"
rm -rf "$app"
mv "$new" "$app"
echo "Built $app"

if [ "$dmg" = yes ]; then
  mkdir "$work/disk"
  cp -R "$app" "$work/disk/"
  ln -s /Applications "$work/disk/Applications"
  rm -f "$out/Strimi.dmg"
  hdiutil create -quiet -volname Strimi -srcfolder "$work/disk" -format UDZO "$out/Strimi.dmg"
  [ "$identity" = - ] || codesign --timestamp --sign "$identity" "$out/Strimi.dmg"
  hdiutil verify -quiet "$out/Strimi.dmg"
  echo "Built $out/Strimi.dmg"
fi
