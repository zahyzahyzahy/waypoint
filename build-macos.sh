#!/bin/sh
# Builds Waypoint.app on a Mac. Run this on the Mac itself:
#
#   sh build-macos.sh
#
# It needs the Rust tools (https://rustup.rs) and Apple's command line tools
# (xcode-select --install). The finished app appears next to this script.
set -eu
cd "$(dirname "$0")"

# Builds for both Apple Silicon and Intel Macs, so one app runs on either.
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

app="Waypoint.app"
rm -rf "./$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/waypoint" \
    target/aarch64-apple-darwin/release/waypoint \
    target/x86_64-apple-darwin/release/waypoint

# Make the icon in all the sizes macOS expects.
work="$(mktemp -d)"
"$app/Contents/MacOS/waypoint" --export-icon "$work/icon.png"
mkdir "$work/Waypoint.iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$work/icon.png" --out "$work/Waypoint.iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$work/icon.png" --out "$work/Waypoint.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/Waypoint.iconset" -o "$app/Contents/Resources/Waypoint.icns"

cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Waypoint</string>
    <key>CFBundleDisplayName</key><string>Waypoint</string>
    <key>CFBundleIdentifier</key><string>local.waypoint.files</string>
    <key>CFBundleExecutable</key><string>waypoint</string>
    <key>CFBundleIconFile</key><string>Waypoint</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSDesktopFolderUsageDescription</key><string>Waypoint shows the files in your Desktop folder.</string>
    <key>NSDocumentsFolderUsageDescription</key><string>Waypoint shows the files in your Documents folder.</string>
    <key>NSDownloadsFolderUsageDescription</key><string>Waypoint shows the files in your Downloads folder.</string>
    <key>NSRemovableVolumesUsageDescription</key><string>Waypoint shows the files on removable drives.</string>
    <key>NSNetworkVolumesUsageDescription</key><string>Waypoint shows the files on network drives.</string>
    <key>NSLocalNetworkUsageDescription</key><string>Waypoint connects to shared folders on your network when you ask it to.</string>
    <key>NSAppleEventsUsageDescription</key><string>Waypoint asks Finder and the system to show file information and connect to shared folders.</string>
</dict>
</plist>
PLIST

# Apple Silicon Macs only run signed apps; this signs it for use on your own Mac.
codesign --force --deep --sign - "$app"
echo "Done: $(pwd)/$app"
