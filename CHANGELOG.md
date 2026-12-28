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
- The help of `backup-archive` no longer says that the archive can be flashed as a custom ROM.

### Removed

- `wpi-gui`, the egui app. The native apps took its place.
