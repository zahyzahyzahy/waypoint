#!/bin/sh
# Double-click this on your Mac. It installs what's needed, builds Waypoint, opens it, and writes a
# report you can send back. It only changes this folder, plus the free Rust tools in your home folder.
cd "$(dirname "$0")" || exit 1
report="$(pwd)/Mac test report.txt"
picture="$(pwd)/Mac test picture.png"

note() {
    echo "$1"
    echo "$1" >> "$report"
}

fail() {
    note ""
    note "It stopped here: $1"
    echo
    echo "Send this file back so it can be fixed:"
    echo "$report"
    echo
    echo "You can close this window now."
    exit 1
}

: > "$report"
note "Waypoint Mac test, $(date)"
note "macOS $(sw_vers -productVersion), $(uname -m)"
note ""

# Apple's command line tools build the app. Installing them opens a window of Apple's own.
if ! xcode-select -p >/dev/null 2>&1; then
    note "Apple's command line tools aren't installed yet."
    xcode-select --install >/dev/null 2>&1
    echo
    echo "A window from Apple should have opened. Click Install and wait for it to finish,"
    echo "then double-click this file again."
    echo
    echo "You can close this window now."
    exit 0
fi

# The Rust tools build the app too. They're free and stay in your home folder.
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
if ! command -v cargo >/dev/null 2>&1; then
    echo "This needs the free Rust tools, which go in your home folder (from https://rustup.rs)."
    printf "Install them now? Type y and press Return: "
    read -r answer
    case "$answer" in
        y|Y|yes|Yes) ;;
        *) note "Rust tools not installed, so nothing was built."; exit 0 ;;
    esac
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y >> "$report" 2>&1 || fail "installing the Rust tools"
    . "$HOME/.cargo/env"
fi
note "$(cargo --version)"

echo
echo "Building Waypoint. The first time takes a few minutes..."
if ! sh build-macos.sh >> "$report" 2>&1; then
    tail -n 40 "$report"
    fail "building the app"
fi
note "Built Waypoint.app"

# The tests here touch real files only inside a temporary folder.
echo "Running its self-checks..."
if cargo test --release > test-output.txt 2>&1; then
    note "Self-checks: $(grep 'test result' test-output.txt | head -n 1)"
else
    cat test-output.txt >> "$report"
    note "Some self-checks failed. The details are above."
fi
rm -f test-output.txt

echo "Taking a picture of it..."
"./Waypoint.app/Contents/MacOS/waypoint" --screenshot "$picture" "$HOME" >> "$report" 2>&1
if [ -f "$picture" ]; then
    note "Picture saved as: Mac test picture.png"
else
    note "No picture was saved."
fi

xattr -dr com.apple.quarantine Waypoint.app 2>/dev/null
open Waypoint.app
note "Opened Waypoint.app"

echo
echo "Waypoint should be open now. Work through 'Mac test list.md' in this folder."
echo "When you're done, send back these two files:"
echo "  Mac test report.txt"
echo "  Mac test picture.png"
echo
echo "You can close this window now."
