#!/bin/sh
# Installs what is in the Linux archive of a release: the programs, the
# desktop file, its icon and the AppStream file under /usr/local, and the
# udev rule that lets you use the phone without root.
#
#   sudo sh install.sh
#
# Run it from the extracted archive, where the programs are next to it.
# With DESTDIR set, everything goes below that folder instead, for a package.
set -eu
cd "$(dirname "$0")"
dest=${DESTDIR:-}

install -Dm755 -t "$dest/usr/local/bin" wpi wpi-tui wpi-gtk
install -Dm644 -t "$dest/usr/local/share/applications" io.github.balcsida.wpi.desktop
install -Dm644 -t "$dest/usr/local/share/icons/hicolor/scalable/apps" io.github.balcsida.wpi.svg
install -Dm644 -t "$dest/usr/local/share/metainfo" io.github.balcsida.wpi.metainfo.xml
install -Dm644 -t "$dest/etc/udev/rules.d" 60-wpinternals.rules

# The rules of a package are loaded when it is installed.
if [ -z "$dest" ]; then
    udevadm control --reload-rules
    # A desktop that keeps a list of the icons only finds a new one in it.
    if command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -q -t -f /usr/local/share/icons/hicolor || true
    fi
    echo "Installed. Plug the phone in again."
fi
