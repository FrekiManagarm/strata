#!/usr/bin/env bash
# Wrap a built `strata` binary into Strata.app and a drag-to-install DMG.
#
#   scripts/bundle-macos.sh <strata binary> <version> <out dir> [dmg name]
#
#   cargo build --release -p strata-app
#   scripts/bundle-macos.sh target/release/strata 0.2.0 dist
#
# Writes <out dir>/Strata.app and <out dir>/<dmg name> (default
# Strata-<version>.dmg). Follows https://gpui-kit.com/docs/packaging/: a
# hand-written Info.plist, the icon from assets/brand/macos/Strata.icns, an
# ad hoc signature. That is enough to run it on the Mac that built it; a DMG
# downloaded from GitHub is quarantined and Gatekeeper asks before the first
# launch (no Developer ID signature, no notarization).
#
# The app's self-update is off inside a .app bundle (see update.rs): bundle
# users update by installing a newer DMG.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ $# -lt 3 ]]; then
  sed -n '2,4p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
fi
bin=$1 version=${2#v} out=$3 dmg=${4:-Strata-$version.dmg}

app="$out/Strata.app"
rm -rf "$app" "$out/$dmg"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/strata"
cp assets/brand/macos/Strata.icns "$app/Contents/Resources/Strata.icns"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Strata</string>
  <key>CFBundleDisplayName</key><string>Strata</string>
  <key>CFBundleIdentifier</key><string>com.frekimanagarm.strata</string>
  <key>CFBundleExecutable</key><string>strata</string>
  <key>CFBundleIconFile</key><string>Strata</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

# The DMG holds the app and an Applications link to drag it onto.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/Strata.app"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname Strata -srcfolder "$stage" -format UDZO "$out/$dmg"
codesign --force --sign - "$out/$dmg"
hdiutil verify -quiet "$out/$dmg"
echo "$out/$dmg"
