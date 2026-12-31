#!/bin/sh
# Builds WPInternals.app: the SwiftUI app for Apple silicon and Intel, with
# wpi-backend and wpi in Contents/Helpers and its icon, signed ad hoc.
#
#   macos/bundle.sh <wpi-backend> <wpi> <output folder>
#
# CODESIGN_IDENTITY names a certificate of the keychain to sign with instead.
# macOS then keeps Full Disk Access for the next builds; an ad hoc signature
# loses it with every build.
#
# Run it on a Mac with Xcode or the command line tools. The two Rust programs
# are built before; for a release they should be universal too (lipo).
set -eu

if [ "$#" -ne 3 ]; then
    echo "usage: $0 <wpi-backend> <wpi> <output folder>" >&2
    exit 2
fi

backend=$1
cli=$2
output=$3
here=$(cd "$(dirname "$0")" && pwd)

for program in "$backend" "$cli"; do
    if [ ! -x "$program" ]; then
        echo "$program is not an executable file" >&2
        exit 1
    fi
done

# The version of the workspace, such as 0.1.0-alpha.4. macOS wants only
# numbers in the bundle versions, so those get 0.1.0.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/../Cargo.toml" | head -n 1)
if [ -z "$version" ]; then
    echo "no version in $here/../Cargo.toml" >&2
    exit 1
fi
short_version=$(printf '%s' "$version" | sed 's/[^0-9.].*$//')

# One build for each architecture, then both in one file. Up to SwiftPM 6.3 a
# single build with both `--arch` options goes through the build system of
# Xcode instead of the one that `swift build` and `swift test` use, and that
# one is reported to refuse the language mode 5 of the app target. Each binary
# is copied before the next build, because newer versions of SwiftPM put every
# architecture into the same folder.
#
# The build system of SwiftPM 6.4 writes the oldest macOS of the package into
# the program as the SDK it was built with. macOS then draws the app the way
# that version did, without the design of macOS 26, so the SDK is put right.
sdk=$(xcrun --sdk macosx --show-sdk-version)
mkdir -p "$output"
for arch in arm64 x86_64; do
    (cd "$here" && swift build -c release --arch "$arch" --product WPInternals)
    binaries=$(cd "$here" && swift build -c release --arch "$arch" --show-bin-path)
    vtool -set-build-version macos 14.0 "$sdk" -replace -output "$output/WPInternals-$arch" "$binaries/WPInternals"
done

app="$output/WPInternals.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/WPInternals" "$output/WPInternals-arm64" "$output/WPInternals-x86_64"
rm "$output/WPInternals-arm64" "$output/WPInternals-x86_64"
cp "$backend" "$app/Contents/Helpers/wpi-backend"
cp "$cli" "$app/Contents/Helpers/wpi"
# tools/app_icons.py makes the icon from the logo.
cp "$here/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
chmod 755 "$app/Contents/MacOS/WPInternals" "$app/Contents/Helpers/wpi-backend" "$app/Contents/Helpers/wpi"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>io.github.balcsida.wpi</string>
    <key>CFBundleName</key>
    <string>WPInternals</string>
    <key>CFBundleDisplayName</key>
    <string>Windows Phone Internals</string>
    <key>CFBundleExecutable</key>
    <string>WPInternals</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleShortVersionString</key>
    <string>$short_version</string>
    <key>CFBundleVersion</key>
    <string>$short_version</string>
    <key>CFBundleGetInfoString</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist"

# The helpers first, then the app that holds them.
identity=${CODESIGN_IDENTITY:--}
codesign --force --sign "$identity" "$app/Contents/Helpers/wpi-backend"
codesign --force --sign "$identity" "$app/Contents/Helpers/wpi"
codesign --force --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
echo "$app ($version)"
