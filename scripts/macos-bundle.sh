#!/bin/sh
# Builds dist/iridium.app and a .dmg for macOS (this Mac's architecture), signed and notarized.
#   NOTARY_PROFILE  keychain profile for notarytool (default: spacemonitor)
#   NOTARIZE=0      sign only
set -eu
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
NOTARY_PROFILE="${NOTARY_PROFILE:-spacemonitor}"
NOTARIZE="${NOTARIZE:-1}"
SIGN_ID="${SIGN_ID:-$(security find-identity -v -p codesigning | awk '/Developer ID Application/ {print $2; exit}')}"
[ -n "$SIGN_ID" ] || { echo "no Developer ID Application identity" >&2; exit 1; }
OUT=dist
APP="$OUT/iridium.app"
DMG="$OUT/iridium-$VERSION-macos-$(uname -m).dmg"

MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked

rm -rf "$APP" "$DMG"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/dhvibe "$APP/Contents/MacOS/"
cp -R assets "$APP/Contents/Resources/assets"
rm "$APP/Contents/Resources/assets/icon-macos-1024.png"
cp LICENSE NOTICE.md "$APP/Contents/Resources/"

ICONSET="$OUT/AppIcon.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
    d=$((s * 2))
    sips -z $s $s assets/icon-macos-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    sips -z $d $d assets/icon-macos-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>iridium</string>
    <key>CFBundleIdentifier</key><string>ai.duohuman.iridium</string>
    <key>CFBundleExecutable</key><string>dhvibe</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>© DuoHuman · MIT</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

codesign --force --sign "$SIGN_ID" --options runtime --timestamp "$APP"
codesign --verify --deep --strict "$APP"

# notarytool may exit 0 on a rejection, so check the status
notarize() {
    res=$(xcrun notarytool submit "$1" --keychain-profile "$NOTARY_PROFILE" --wait --output-format json) || true
    echo "$res"
    case "$res" in *'"status":"Accepted"'* | *'"status": "Accepted"'*) ;; *) echo "notarization of $1 failed" >&2; exit 1 ;; esac
}
if [ "$NOTARIZE" = 1 ]; then
    ditto -c -k --keepParent "$APP" "$OUT/notarize.zip"
    notarize "$OUT/notarize.zip"
    rm "$OUT/notarize.zip"
    xcrun stapler staple "$APP"
    spctl --assess --type execute -vv "$APP"
fi

mkdir -p "$OUT/dmg"
cp -R "$APP" "$OUT/dmg/"
ln -sfn /Applications "$OUT/dmg/Applications"
hdiutil create -volname "iridium $VERSION" -srcfolder "$OUT/dmg" -ov -format UDZO "$DMG" >/dev/null
rm -rf "$OUT/dmg"
codesign --force --sign "$SIGN_ID" --timestamp "$DMG"
if [ "$NOTARIZE" = 1 ]; then
    notarize "$DMG"
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature -vv "$DMG"
fi
echo "== $DMG"
