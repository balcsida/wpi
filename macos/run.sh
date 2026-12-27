#!/bin/sh
# Builds WPInternals.app with its Rust helpers in target/macos and starts it.
#
#   macos/run.sh [arguments of the app, such as --demo]
#
# CODESIGN_IDENTITY works as in bundle.sh.
set -eu

cd "$(dirname "$0")/.."

# The build replaces the app, which must not happen while it works on a phone,
# and `open` would only bring the old one to the front.
if pgrep -x WPInternals >/dev/null; then
    echo "WPInternals is running, quit it first" >&2
    exit 1
fi

cargo build --locked --target-dir target -p wpi-app -p wpi-cli
sh macos/bundle.sh target/debug/wpi-backend target/debug/wpi target/macos
open target/macos/WPInternals.app --args "$@"
