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
# hand-written Info.plist and the icon from assets/brand/macos/Strata.icns.
#
# Signing, from the environment:
# - STRATA_SIGN_IDENTITY (e.g. "Developer ID Application: Name (TEAMID)"):
#   the app and the DMG are signed with it, with the hardened runtime and a
#   secure timestamp. Without it they get an ad hoc signature: enough on the
#   Mac that built them, but Gatekeeper blocks a downloaded copy.
# - STRATA_NOTARY_KEY (path to an App Store Connect API .p8 key),
#   STRATA_NOTARY_KEY_ID and STRATA_NOTARY_ISSUER: the DMG is also notarized
#   and the ticket stapled, so it opens without a warning, even offline.
#
# Strata.app is also shipped alone (tar.gz) so installed copies can update
# themselves (see update.rs).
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
identity=${STRATA_SIGN_IDENTITY:-}
if [[ -n $identity ]]; then
  # One executable and no nested code, so no --deep.
  codesign --force --options runtime --timestamp --sign "$identity" "$app"
else
  codesign --force --deep --sign - "$app"
fi
codesign --verify --deep --strict "$app"

# The DMG holds the app and an Applications link to drag it onto.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/Strata.app"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname Strata -srcfolder "$stage" -format UDZO "$out/$dmg"
codesign --force ${identity:+--timestamp} --sign "${identity:--}" "$out/$dmg"
hdiutil verify -quiet "$out/$dmg"

if [[ -n $identity && -n ${STRATA_NOTARY_KEY:-} ]]; then
  xcrun notarytool submit "$out/$dmg" --wait \
    --key "$STRATA_NOTARY_KEY" --key-id "$STRATA_NOTARY_KEY_ID" --issuer "$STRATA_NOTARY_ISSUER"
  xcrun stapler staple "$out/$dmg"
  xcrun stapler validate "$out/$dmg"
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  spctl --assess --type execute --verbose "$app"
  spctl --assess --type open --context context:primary-signature --verbose "$out/$dmg"
fi
echo "$out/$dmg"
