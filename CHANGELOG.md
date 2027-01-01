# Changelog

What changed in each release, newest first. The notes of the releases before these are on the [releases page](https://github.com/balcsida/wpi/releases).

## 1.0.0-beta.2

### Added

- The log panel of the apps has an "Export..." button. It saves the log to a folder, and next to it the log files of the phone, if the phone runs Windows and hands them out. An earlier export in the same folder stays.

### Fixed

- `wpi-gtk` that was unpacked from the archive and not installed with `install.sh` no longer shows a broken picture as its icon, in the title bar on KDE and in its About dialog. It takes the icon that lies next to it in the archive, and without that file it shows no icon.
- "Enable Root Access on ROM images" in the apps uses the V1 boot patch, as the original does. It takes 13 OS versions that it refused before, such as 8.10.14234.375, leaves the BCD store alone and has no donor FFU any more. It no longer takes 10.0.10011.16384, which only the V2 patch of the command line knows. The patch was tried on the EFIESP images of two phones, and no image patched this way was flashed to a phone yet.

## 1.0.0-beta.1

### Added

- A logo, which is also the icon of `wpi-win32`, of the macOS app and of `wpi-gtk` once `install.sh` has installed it. `tools/app_icons.py` makes the icon files from `assets/logo.svg`.
- `wpi-tui`, a terminal interface built with ratatui, for Windows, Linux and macOS.
- The macOS app asks for administrator rights when it starts and guides you to Full Disk Access.
- Downloads use the proxy of the system settings, also with a PAC script, and trust the certificates of the system. On Linux a PAC script needs JavaScriptCoreGTK.
- The apps share how a custom flash went and look up the profiles that others shared. Sharing can be turned off on the Download page.
- `wpi` shares and looks up flashing profiles too. `wpi sharing off` turns the sharing off, also for the apps, and with `WPI_NO_SHARING=1` a run does neither. On Linux, `sudo wpi` has a setting of its own: turn it off with `sudo wpi sharing off`.
- The shared profiles that were confirmed are in the built-in list.
- `macos/run.sh` builds and starts the macOS app. `bundle.sh` signs it with the certificate in `CODESIGN_IDENTITY`.
- `install.sh` in the Linux archive installs the programs and the udev rule.
- `--socket` in the apps and in `wpi-tui` uses only the phone in that USB socket, as `wpi` does. `wpi devices` shows the socket of each phone.
- An unlocked phone in mass storage mode restarts when the computer asks it to, so its power button is not needed. `mobilestartup.efi` 10.0.10586.318 and 10.0.10586.494 have this patch: the file that the unlock puts on phones with Windows Phone 8.1, and the one of a Lumia 550 with Windows 10 Mobile. The original tool does not know the patched files.
- Tests on real phones: `cargo phone-tests` tours every phone that is plugged in with `wpi`, `wpi-tui` and the app of the system, `cargo phone-write-tests` takes a phone through flash, unlock, backups and relock, and `cargo phone-report` makes a table of the results.
- `wpi flash-ffu` and the Flash page of the apps flash an FFU image to a phone in Simple IO or UFP (Unified Flashing Platform) mode too. The phone is not switched to another mode for that. Tested on one real phone, an unlocked Lumia 640.
- A phone in UFP mode can be switched to mass storage mode, if its boot loader allows it.
- On Windows, `wpi` and the apps find the FFU images that the Windows Device Recovery Tool downloaded, also in a folder that was chosen in that tool, when the repository has none that fits the phone.

### Fixed

- Unlock and root access on phones with Bootloader Spec A, found on a Lumia 820.
- A half-done unlock is finished, and the tool tells when a Spec A phone was unlocked before.
- A phone that dropped off USB for a moment in mass storage mode and came back is asked to restart again. Before, the request went to the connection from before the drop and never reached the phone, and the tool asked for a restart by hand at once. Found on a Lumia 820 on macOS. This is not tried on a phone yet.
- Unlock and root access read and patch the system files that Windows 10 Mobile stores compressed. Before, they stopped at the first such file, with EFIESP already patched. Tested on a real Lumia 550: unlock, root access on and off and relock.
- A boot ROM that speaks Sahara is asked in Sahara in emergency download mode.
- On Linux, a phone that udev has not granted yet is opened again a bit later.
- A file that an earlier run patched in part is finished.
- Raw disks are flushed on macOS.
- On macOS, the disk of the phone is ejected before the phone is restarted from mass storage mode, also when you restart it by hand. Before, macOS could still have its volumes mounted and write to them. Found on a Lumia 820. Tested on a real Lumia 550, which the tool restarts by itself. With a phone that has to be restarted by hand it is not tried yet.
- On macOS, the disk of a phone that has just come up in mass storage mode is unmounted and opened again for up to 10 seconds when the system mounts one of its volumes in that moment. Before, a relock could stop with "is in use by the operating system". Found on a Lumia 550.
- The disk of a phone in mass storage mode is read and written at most 64 KiB at a time. Before, a relock on macOS could stop with "Device not configured", because the phone stopped answering at a larger read. Found on a Lumia 820, and not confirmed on the phone yet.
- The custom ROM flash takes an archive of `backup-archive`. The original refuses its own backup archives.
- The Getting started text no longer links to the Windows Device Recovery Tool. The link of the original is dead.
- The relock stops before it flashes when it could not put the patched files back. The original goes on and says that the phone is relocked.
- The relock no longer stops with "the phone does not know this command" on a phone with an old boot manager (protocol 1). It restarts such a phone to flash mode, and so does the switch from the boot manager to mass storage mode. Found on a Lumia 820; the relock of such a phone has still not finished on a real phone.
- Turning Root Access off no longer reports success when a file could not be put back.
- The help of `--mounted` says which folder it wants, and two errors say what to do: a file that Windows stores compressed, and a phone that cannot leave mass storage mode.
- A restart is held back until Windows on the phone is ready, and a phone in normal mode gets 120 seconds to leave the bus.
- The unlock of a phone with Bootloader Spec B no longer ends in a restart loop and "It is not possible to unlock the bootloader straight after flashing" when the phone was not shut down since it was flashed. The unlocked EFIESP now comes before its backup in the partition table, so the phone starts it without a saved boot entry too. Found and tested on a Lumia 550.
- The tool never takes another phone than the chosen one, and stops before it writes when another phone is a disk too.
- `wpi unlock-bootloader` and `wpi relock-phone` refuse a phone with Bootloader Spec A before they write anything. The apps unlock such a phone.
- On Windows, a phone that restarts very fast is noticed. Before, the tool waited 30 seconds and said that the phone did not leave its mode.
- `wpi-tui` takes the characters that need AltGr on Windows, such as `\` on a Hungarian keyboard.
- On Windows, the unlock, the relock and root access no longer stop with "Access is denied" while they write the disk of the phone. The tool locks and dismounts the volumes of the phone meanwhile. A program that still has a file of the phone open after 5 seconds loses it.
- After flashing a phone with an unlocked boot loader, `wpi` and the apps say to flash the same image once more if the phone comes back in flash mode.
- With several phones plugged in, the apps forget what they read from a phone when it leaves its USB port. Before, another phone in the same port could be unlocked or restored with the facts of the first one.
- The apps say when a phone in Simple IO or UFP mode cannot be switched to the mode that a task starts in, and offer what works there: starting Windows, or the Flash page for the stock FFU image. Before, the unlock and the restore started and stopped with an error.
- On macOS, a phone that has just appeared, or leaves while it is opened, no longer stops a run with "failed to create IOKit PlugInInterface". The tool tries again for 2 seconds and then goes on waiting for the phone.
- On a Mac, a phone that changes between USB 3 and USB 2 when it restarts (a Lumia 950) is found again. The tool waited for it at the port of the other speed and gave up with "no phone appeared". The two ports of a USB-C socket now have one name, such as `01:c2`.

### Removed

- `wpi-gui`, the egui app. The native apps took its place.
