#!/bin/sh
# Makes Waypoint.dmg to copy to other Macs for testing. Run this on a Mac:
#
#   sh package-macos.sh
#
# It builds Waypoint.app (see build-macos.sh), then puts it in a disk image with a shortcut to
# Applications and a note on opening it the first time. The app is signed for testing only (no
# Apple Developer ID), so each Mac asks once before opening it; the note says what to click.
set -eu
cd "$(dirname "$0")"

sh build-macos.sh

version="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' Waypoint.app/Contents/Info.plist)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stage="$work/Waypoint"
mkdir "$stage"
# ditto keeps the app's signature and attributes intact; cp can break them.
ditto Waypoint.app "$stage/Waypoint.app"
ln -s /Applications "$stage/Applications"

cat > "$stage/How to open Waypoint.txt" <<'NOTE'
Waypoint (test build)

1. Drag Waypoint onto the Applications folder next to it.
2. Open Applications and double-click Waypoint.

The first time, your Mac says it can't check Waypoint for malicious software, because this test
build isn't registered with Apple. To allow it, once per Mac:

macOS 15 (Sequoia) and later:
  - Click Done on that message.
  - Open System Settings > Privacy & Security, scroll down to "Waypoint was blocked",
    and click Open Anyway. Enter your Mac's password if asked, then click Open Anyway again.

macOS 14 (Sonoma) and earlier:
  - Right-click (or Control-click) Waypoint in Applications, choose Open, then click Open.

After that, it opens with a normal double-click.

Tip: if you copy this disk image from a USB drive or a shared folder on your network, the Mac
usually doesn't ask at all. It asks for files that came from the internet, email, chat or AirDrop.

It runs on Apple Silicon and Intel Macs with macOS 11 or later.
NOTE

rm -f Waypoint.dmg
hdiutil create -quiet -volname "Waypoint $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov Waypoint.dmg
echo "Done: $(pwd)/Waypoint.dmg ($(du -h Waypoint.dmg | cut -f1 | tr -d ' '))"
