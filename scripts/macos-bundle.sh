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
DMG="$OUT/iridium_${VERSION}_macos_$(uname -m).dmg"

# The sound packs are release assets, not in git. auextra is third-party, see THIRD_PARTY_SOUNDS.md.
pack() { # file, release tag, sha256
    if [ ! -f "assets/$1" ]; then
        curl -fL --retry 3 -o "assets/$1.part" "https://github.com/DuoHuman/iridium/releases/download/$2/$1"
        mv "assets/$1.part" "assets/$1"
    fi
    echo "$3  assets/$1" | shasum -a 256 -c - || { echo "wrong checksum: assets/$1" >&2; exit 1; }
}
pack core.irdpak sound-pack-core-v1 af5fac4abff8c8212bf89187c80195013284fa1ede4290c1a4589f8eb5a39782
pack auextra.irdpak sound-pack-auextra-v1 4374b3bd3de141eb4f6e6f9736e8ee6549895991f6dd9045276f7d25ed2305c3

MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked

rm -rf "$APP" "$DMG"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/dhvibe "$APP/Contents/MacOS/"
# the same set as the Windows zip: loose sounds and manifests are only for development
mkdir "$APP/Contents/Resources/assets"
cp -R assets/core.irdpak assets/auextra.irdpak assets/covers assets/icon.png "$APP/Contents/Resources/assets/"
cp LICENSE NOTICE.md THIRD_PARTY_SOUNDS.md "$APP/Contents/Resources/"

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
