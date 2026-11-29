#!/bin/bash
# builds the release binaries and packages dist/Neutronium.app and dist/Neutronium.dmg
set -euo pipefail

cd "$(dirname "$0")/.."
if ! command -v cargo >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
    source "$HOME/.cargo/env"
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
dist=dist
app=$dist/Neutronium.app

cargo build --release -p app -p cli

# icon: the svg rendered at every size macOS asks for
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
iconset=$work/Neutronium.iconset
mkdir -p "$iconset"
sips -s format png packaging/icon.svg --out "$work/icon.png" >/dev/null
for size in 16 32 128 256 512; do
    sips -z $size $size "$work/icon.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) "$work/icon.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$work/Neutronium.icns"

# bundle
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/neutronium target/release/neu target/release/nv "$app/Contents/MacOS/"
cp "$work/Neutronium.icns" "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" packaging/Info.plist > "$app/Contents/Info.plist"
codesign --force --deep -s - "$app"
codesign --verify --deep --strict "$app"

# disk image with the app and a link to /Applications
stage=$work/dmg
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$dist/Neutronium.dmg"
hdiutil create -volname Neutronium -srcfolder "$stage" -ov -format UDZO "$dist/Neutronium.dmg" >/dev/null

echo "built $app and $dist/Neutronium.dmg (version $version)"
