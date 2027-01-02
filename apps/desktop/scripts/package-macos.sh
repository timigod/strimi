#!/bin/sh
# Build Strimi.app and Strimi.dmg on an Apple Silicon Mac.
#
#   scripts/package-macos.sh                          sign for this Mac only
#   scripts/package-macos.sh --sign "Developer ID Application: Name (TEAM)"
#   scripts/package-macos.sh --no-dmg                 stop after the app
#
#   scripts/package-macos.sh --sign "Developer ID Application: Name (TEAM)" --notarize-profile strimi
set -eu
cd "$(dirname "$0")/.."
identity=-
profile=
dmg=yes
while [ $# -gt 0 ]; do
  case $1 in
    --sign) [ $# -gt 1 ] || { echo "--sign needs an identity." >&2; exit 2; }; identity=$2; shift 2 ;;
    --notarize-profile) [ -n "${2:-}" ] || { echo "--notarize-profile needs a Keychain profile." >&2; exit 2; }; profile=$2; shift 2 ;;
    --no-dmg) dmg=no; shift ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done
[ -n "$identity" ] || { echo "--sign needs an identity." >&2; exit 2; }
if [ -n "$profile" ] && [ "$identity" = - ]; then
  echo "Notarization needs a Developer ID signing identity." >&2
  exit 2
fi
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
frameworks=$new/Contents/Frameworks
binary=$new/Contents/MacOS/strimi
mkdir "$frameworks"
# Blood 0.0.29 restricts rpaths in package.blood. Give clang the bundle
# layout only for this link, leaving development and Linux builds alone.
cat > "$work/clang" <<'SH'
#!/bin/sh
for flag do
  case "$flag" in
    -c|-E|-S|--version|-v) exec /usr/bin/clang "$@" ;;
  esac
done
exec /usr/bin/clang "$@" -Wl,-headerpad_max_install_names -Wl,-rpath,@executable_path/../Frameworks
SH
chmod +x "$work/clang"
BLOOD_CC="$work/clang" blood build --release -o "$binary"
node scripts/bundle-macos.mjs "$new/Contents" > "$work/libraries"
cp THIRD_PARTY_NOTICES.md "$new/Contents/Resources/"
cp "$work/libraries" "$new/Contents/Resources/BundledLibraries.txt"

# Check every output independently, even if a file escaped the dependency walk.
# The first line names the inspected file and can itself be under /Users/.
for file in "$binary" "$frameworks"/*.dylib; do
  otool -L "$file" > "$work/links"
  awk 'NR > 1 && /\/opt\/homebrew\/|\/usr\/local\/|\/Users\// { bad=1 }
       END { exit (bad || NR < 2) }' "$work/links" || {
    echo "Invalid or external library reference in ${file##*/}." >&2
    exit 1
  }
done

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

sign() {
  if [ "$identity" = - ]; then
    codesign --force --sign - "$1"
  else
    codesign --force --options runtime --timestamp --sign "$identity" "$1"
  fi
}
notarize() {
  xcrun notarytool submit "$1" --keychain-profile "$profile" --wait
  xcrun stapler staple "$2"
  xcrun stapler validate "$2"
}
while IFS= read -r name; do
  sign "$frameworks/$name"
done < "$work/libraries"
sign "$new"
codesign --verify --deep --strict "$new"
if [ -n "$profile" ]; then
  ditto -c -k --keepParent "$new" "$work/Strimi.zip"
  notarize "$work/Strimi.zip" "$new"
fi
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
  if [ -n "$profile" ]; then notarize "$out/Strimi.dmg" "$out/Strimi.dmg"; fi
  hdiutil verify -quiet "$out/Strimi.dmg"
  echo "Built $out/Strimi.dmg"
fi
