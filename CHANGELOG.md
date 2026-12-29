# Changelog

What changed in each release, newest first. The notes of the releases before these are on the [releases page](https://github.com/balcsida/wpi/releases).

## Unreleased

### Added

- `wpi-tui`, a terminal interface built with ratatui, for Windows, Linux and macOS.
- The macOS app asks for administrator rights when it starts and guides you to Full Disk Access.
- Downloads use the proxy of the system settings, also with a PAC script, and trust the certificates of the system. On Linux a PAC script needs JavaScriptCoreGTK.
- The apps share how a custom flash went and look up the profiles that others shared. Sharing can be turned off on the Download page.
- The shared profiles that were confirmed are in the built-in list.
- `macos/run.sh` builds and starts the macOS app. `bundle.sh` signs it with the certificate in `CODESIGN_IDENTITY`.
- `install.sh` in the Linux archive installs the programs and the udev rule.

### Fixed

- Unlock and root access on phones with Bootloader Spec A, found on a Lumia 820.
- A half-done unlock is finished, and the tool tells when a Spec A phone was unlocked before.
- A boot ROM that speaks Sahara is asked in Sahara in emergency download mode.
- On Linux, a phone that udev has not granted yet is opened again a bit later.
- A file that an earlier run patched in part is finished.
- Raw disks are flushed on macOS.
- The custom ROM flash takes an archive of `backup-archive`. The original refuses its own backup archives.
- The Getting started text no longer links to the Windows Device Recovery Tool. The link of the original is dead.
- The relock says so when it could not put the patched files back. Windows may not start then.
- Turning Root Access off no longer reports success when a file could not be put back.
- The help of `--mounted` says which folder it wants, and two errors say what to do: a file that Windows stores compressed, and a phone that cannot leave mass storage mode.

### Removed

- `wpi-gui`, the egui app. The native apps took its place.
