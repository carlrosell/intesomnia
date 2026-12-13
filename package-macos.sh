#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
source packaging/common.sh
[[ $(uname -s) == Darwin ]] || die "Run this script on macOS."

identity=${SIGN_IDENTITY:--}
notarize=${NOTARIZE:-0}
case "$notarize" in
    0) ;;
    1) [[ "$identity" != - ]] || die "Notarization requires a Developer ID Application identity." ;;
    *) die "Set NOTARIZE to 0 or 1." ;;
esac

build_release
identifier=$(jq -er '.metadata.bundle.identifier' <<<"$package")
category=$(jq -er '.metadata.bundle.category' <<<"$package")
# Keep the full Cargo version in filenames, numeric components in Apple's keys.
numeric_version=${version%%[-+]*}
base="$name-$version-macos-$arch"
archive="$base.zip"
app="$work/$name.app"
resources="$app/Contents/Resources"
exe="$app/Contents/MacOS/$name"
mkdir -p "$resources" "$app/Contents/MacOS"
install -m 755 "$binary" "$exe"
lipo "$exe" -verify_arch "$arch"
# Use the actual deployment target recorded by the linker.
minimum=$(otool -l "$exe" | awk '
    $1 == "cmd" { cmd = $2 }
    (cmd == "LC_BUILD_VERSION" && $1 == "minos") ||
    (cmd == "LC_VERSION_MIN_MACOSX" && $1 == "version") { print $2 }')
[[ "$minimum" =~ ^[0-9]+(\.[0-9]+){1,2}$ ]] || die "Cannot determine macOS deployment target."

icons="$work/$name.iconset"
mkdir "$icons"
rsvg-convert -w 1024 -h 1024 -o "$work/icon.png" assets/icon.svg
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "$size" "$size" "$work/icon.png" --out "$icons/icon_${size}x$size.png" >/dev/null
    sips -z "$double" "$double" "$work/icon.png" --out "$icons/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$resources/$name.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleDisplayName</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>$identifier</string>
  <key>CFBundleExecutable</key><string>$name</string>
  <key>CFBundleIconFile</key><string>$name.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$numeric_version</string>
  <key>CFBundleVersion</key><string>$numeric_version</string>
  <key>LSMinimumSystemVersion</key><string>$minimum</string>
  <key>LSApplicationCategoryType</key><string>$category</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

if [[ "$identity" == - ]]; then
    echo "Signing ad hoc for local testing."
    codesign --force --sign - "$app"
else
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi
codesign --verify --strict --verbose=2 "$app"

if [[ "$notarize" == 1 ]]; then
    ditto -c -k --keepParent "$app" "$work/submission.zip"
    xcrun notarytool submit "$work/submission.zip" --wait --keychain-profile "${NOTARY_PROFILE:-intesomnia}"
    xcrun stapler staple "$app"
fi

# Verify a fresh extraction of the final ZIP, including any stapled ticket.
ditto -c -k --keepParent "$app" "$work/$archive"
ditto -x -k "$work/$archive" "$work/test"
copy="$work/test/$name.app"
[[ -x "$copy/Contents/MacOS/$name" && -s "$copy/Contents/Resources/$name.icns" ]]
plutil -lint "$copy/Contents/Info.plist"
codesign --verify --strict --verbose=2 "$copy"
if [[ "$notarize" == 1 ]]; then
    xcrun stapler validate "$copy"
    spctl --assess --type execute --verbose=2 "$copy"
fi
finish "$archive"
rm -rf dist/Intesomnia.app
mv "$app" dist/
