<img src="assets/logo.svg" width="120" alt="The logo of wpi: three blue tiles, with a fourth lifted open over an orange inside">

# wpi

A Rust port of [Windows Phone Internals](https://github.com/ReneLergner/WPinternals), the tool that unlocks the bootloader of Nokia and Microsoft Lumia phones, flashes them and enables root access on them.

The goal is to have it running on Windows, Linux and macOS, with its parts usable as separate Rust libraries. It is ported from the C# code of [my fork](https://github.com/balcsida/WPinternals) (branch `unified`).

![wpi-gtk on Linux showing the info of a Lumia 640 in normal mode, with the log below](docs/wpi-gtk.png)

## This is a beta

Only four real phones were unlocked with it so far. Everything else was tested on simulated phones and on firmware image files only.

| Phone | Bootloader | System | Interface | What ran |
| --- | --- | --- | --- | --- |
| Lumia 640 (RM-1077) | Spec B | Linux, Windows, macOS | `wpi`, on Windows also `wpi-tui` and `wpi-win32` | Unlock, relock, flash of a complete image, backup, mode switches |
| Lumia 820 (RM-825) | Spec A | Windows, macOS | `wpi-win32`, on macOS `wpi-tui` | Unlock on Windows, relock on macOS |
| Lumia 1520 (RM-937) | Spec B | macOS | `WPInternals.app` | Unlock, root access |
| Lumia 550 (RM-1127) | Spec B | Linux, macOS | `wpi`, on Linux also `wpi-gtk` and `wpi-tui` | Unlock, relock, flash of a complete image, backup, root access on and off, mode switches |
| Lumia 950 (RM-1104) | Spec B | macOS | `wpi` | Flash of a complete image, mode switches |

If you try it on another phone, please [open an issue](https://github.com/balcsida/wpi/issues/new/choose) and tell how it went, also when it worked.

The tool writes to the bootloader and to the partitions of a phone, so a bug can brick it. Please don't use it on a phone you care about. For real work use the original Windows Phone Internals for now.

What I know is missing or untested:

- The normal tests don't use USB. Only the tests on a real phone do, and you have to ask for them.
- Windows 10 Mobile stores most of its system files compressed. The tool could not read these on the disk of the phone itself: on Linux the unlock of the Lumia 550 stopped at `ci.dll` for that, and root access at `ntoskrnl.exe`. Now it reads them and patches them in place. That ran on one real phone, a Lumia 550 (unlock, root access on and off and relock, from macOS; Windows started after each). Files that are compressed with LZX are still not read.
- An unlock that stopped half way could not be finished on the Lumia 550: the phone did not get to mass storage mode again, not for a second unlock and not for the relock. The relock then left the patched `ci.dll` in place and Windows stopped with a blue screen. Flashing the complete image brought the phone back.
- The relock of an older phone (Bootloader Spec A) ran on one real phone, a Lumia 820 on macOS with `wpi-tui`. Two bugs stopped the first two runs before the flash, so it has not run in one go yet. The phone had to be restarted out of mass storage mode by hand, with volume down and power together.
- When the relock can't put the patched files back, it stops before it flashes. The original goes on and says that the phone is relocked, and Windows may not start after that. This part of the relock was only tried on simulated phones.
- Root access needs mass storage mode. An older phone (Bootloader Spec A) only has it when it was unlocked with an engineering SBL3. The original asks such a phone for mass storage mode anyway, and a Lumia 820 unlocked without one fell to emergency download mode from that. This tool stops before it asks.
- The unlock, relock, root access and mode switching flows are ported from the source and tested on simulated phones. Only the parts under them (payloads, image patching, flashing, backup) were compared with what the original program produces.
- The firmware download from LumiaDB is new. Emergency files, the parts of images that unlocking needs and complete images were downloaded from the real one.
- In a virtual machine a phone that runs Windows may not answer. See "When it can't read your phone".
- On macOS the unlock needs the disk of the phone in mass storage mode, and for that administrator rights and Full Disk Access. The tool checks both before it writes anything. The app asks for them; run `wpi` with `sudo`, in a terminal that has Full Disk Access.
- On macOS the Lumia 1520 could not be switched out of mass storage mode by the app. Hold its power button for about 10 seconds instead, until it vibrates. Other phones with the same mass storage mode need that too. There is a new patch for it. A Lumia 640 with that patch restarted by itself on Linux, Windows and macOS, and a Lumia 550 on macOS. On the Lumia 1520 it was never tried. See "Leaving mass storage mode".
- On macOS the unlock of a Lumia 950 did not work. In mass storage mode macOS got no disk from the phone, and after 30 seconds the phone left USB and stayed away until its power button was held. Flashing the complete image twice brought it back. This was tried once.
- Flashing MMOS is not ported. The Patcher is not ported either.
- Flashing an FFU image to a phone in Simple IO or Unified Flashing Platform (UFP) mode was tested on one real phone, an unlocked Lumia 640, and otherwise only on simulated phones. It took about 2 minutes in UFP mode and about 6 minutes in Simple IO mode. Afterwards the phone came back in flash mode. It started Windows after the same image was flashed once more there. The switch from UFP to mass storage mode ran on the same phone. It only works if the boot loader of the phone allows it, and only the power button got the phone out of mass storage mode again. Flashing in Simple IO mode works the way Microsoft's own library does it.
- When the unlock assistant reads a phone in emergency download mode, a boot ROM that speaks Sahara (a Lumia 550 has one) is asked in Sahara for the hash of its root key, the serial number of its chip and its hardware ID. The original asks every phone in the older protocol there; a Lumia 550 took no more packets after that until it was restarted. The Sahara questions never ran on a phone.
- Sharing flashing profiles is on by default in the apps, in `wpi-tui` and in `wpi`. They send how a custom flash went (phone type, platform ID, firmware versions, flashing settings and where they came from, the result, the version of the program and a random number for your PC, but no serial number, IMEI or product code) to a service that I run. To turn it off, untick it on the Download page or run `wpi sharing off`. It is one setting for all of them, and `wpi sharing` shows it. Profiles that others shared are looked up also when it is off, which sends the platform ID and the firmware versions. With `WPI_NO_SHARING=1` a run of `wpi` does neither; with `sudo` write it as `sudo WPI_NO_SHARING=1 wpi ...`. Each user has a setting of their own, so on Linux `sudo wpi` uses the one of root. Both work with the real service in the apps: a Lumia 550 has sent reports. In `wpi` they were only tried with a simulated service.
- Flashing a backup archive back as a custom ROM was only tried with the simulated phone. All images of the archive are unpacked in memory, so it needs about as much memory as the partitions are long.
- A Lumia 640 with an unlocked boot loader, flashed with `flash-ffu`, came back in flash mode every time (4 of 4 on Linux, 2 of 2 on Windows) instead of starting Windows. Flashing the same image a second time fixed it. The tool does not do that by itself; it prints a hint. No other phone was checked for this.

## What is in it

- `wpi`, a command line tool with the commands of the original: `flash-ffu`, `unlock-bootloader`, `relock-phone`, `enable-root-access`, `backup`, `switch-mode` and so on. `wpi --help` lists all of them. `unlock-bootloader` and `relock-phone` refuse a phone with the older boot loader (Bootloader Spec A); use one of the apps for it. The original names work as aliases, e.g. `flashffu`.
- `wpi-gtk`, a Linux interface built with GTK 4 and libadwaita. It draws the screens with the controls of GNOME.
- `wpi-win32`, a Windows interface built with the controls of Windows itself. It draws the same screens as `wpi-gtk` in a small program that needs nothing installed.
- `macos/`, a macOS interface built with SwiftUI. It starts `wpi-backend`, which does the work, and draws what that describes.
- `wpi-tui`, a terminal interface built with ratatui, for Windows, Linux and macOS. It draws the same screens as text, so it also works over SSH.
- The libraries below, one crate each. Their API is not stable, it can change with any release.

| Crate | What it does |
| --- | --- |
| `wpi-usb` | Finds Lumia phones on USB, tells which mode they are in and opens a connection |
| `wpi-transport` | The connection to a phone as the protocol crates see it, and test doubles for it |
| `lumia-flashapp` | Protocol of the UEFI applications of a Lumia: boot manager, flash app, phone info app |
| `lumia-ncsd` | The JSON-RPC interface of a running Lumia (normal and label mode) |
| `ms-ufp` | Unified Flashing Platform protocol of the newer Microsoft devices |
| `ms-simpleio` | Simple IO protocol of the Windows Phone bootloader, including FFU flashing |
| `qcom-edl` | Qualcomm emergency download: Sahara, Firehose and the older protocols |
| `wpi-ffu` | Reads Full Flash Update (FFU) images |
| `wpi-gpt` | Reads, edits and rebuilds GUID partition tables |
| `wpi-uefi` | Reads, patches and rebuilds the Qualcomm UEFI firmware volume |
| `wpi-qcom-image` | Qualcomm boot images: MBN and ELF, root key hashes, emergency programmers, SBL patches |
| `wpi-patch` | The patch engine: patch definitions matched to files by hash |
| `wpi-reghive` | Reads and edits registry hive files and the BCD stored in them |
| `wpi-storage` | A phone in mass storage mode: finds its disk, reads and writes partitions, patches files on NTFS in place |
| `wpi-imagepatch` | Applies the bootloader and root access patches to partition images and to the storage of a phone |
| `wpi-customflash` | Builds what the custom flash sends to the flash app |
| `wpi-unlock` | Custom flash, partition flashing, unlock, relock and root access flows |
| `wpi-backup` | Backs up the partitions of a phone to image files and archives |
| `wpi-repo` | The settings file, the repository of firmware and emergency files, the flashing profiles |
| `wpi-lumiadb` | Finds and downloads firmware on LumiaDB: complete images with resume, or only the part that unlocking needs |
| `wpi-core` | Follows a phone through its modes and switches between them |
| `wpi-bytes` | Byte helpers shared by the other crates |
| `wpi-test-oracle` | Test support for the reference data, see below |
| `wpi-phone-report` | Test support for the results of the tests on a real phone, see below |
| `wpi-cli` | The `wpi` command line tool |
| `wpi-gtk` | The Linux interface, with GTK 4 and libadwaita |
| `wpi-win32` | The Windows interface, with the common controls of Windows |
| `wpi-tui` | The terminal interface, with ratatui |

## Download

There are prebuilt archives for Windows, Linux and macOS on the [releases page](https://github.com/balcsida/wpi/releases). They are prereleases, so the warning above applies to them.

The macOS binaries are not signed with a developer certificate, so macOS blocks them after a download from the browser. To allow them, run this on the extracted folder:

```
xattr -dr com.apple.quarantine <folder>
```

The Windows programs are not signed either. Windows shows "Windows protected your PC" when one is started for the first time. Choose "More info", then "Run anyway".

## Getting firmware

The firmware images come from [LumiaDB](https://lumiadb.com), which keeps the Lumia firmware that Microsoft no longer hosts. In the apps this is the Download page. On the command line:

```
wpi lumiadb-search --product-type RM-1077
wpi download-ffu --product-type RM-1077 --product-code 059X159
wpi download-donor-ffu
```

Without `--product-type` the commands ask the phone that is plugged in. A download that was interrupted goes on where it stopped.

Downloads trust the certificates that your system trusts, including the ones you or your company added. The proxy comes from `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY`, or else from the settings of Windows, macOS, GNOME or KDE. Automatic configuration (PAC) works too. On Linux it needs JavaScriptCoreGTK installed (it comes with WebKitGTK) and a script that is served over plain HTTP; without them the connection is direct.

The interfaces fill in the product type and code from the phone. A phone tells them while Windows runs, but not in flash mode. For that case they take the type from the name the phone gives over USB, like `Lumia 640 Dual SIM (RM-1077)`, and they remember what a phone told before in `wpi-phones.txt` next to the settings, by its Public ID. The phone is never switched to another mode for it. `download-ffu --partial` fetches only the 20 to 30 MB of an image that unlocking and mass storage mode need, but you can't restore a phone from that. `download-donor-ffu` gets such a part of an image with an OS version that the unlock patches support, for phones whose own firmware is too old for them.

On Windows, FFU images that the Windows Device Recovery Tool downloaded are found too: in its default folder `%ProgramData%\Microsoft\Packages\Products`, and in the folder that you chose in its settings. The unlock, the restore and the switch to mass storage mode use one when the repository has no image that fits.

## Building

You need Rust 1.92 or newer.

```
cargo build --release
```

This gives you `target/release/wpi`, and the app of your system (see below).

Two things you can try without a phone:

```
wpi-gtk --demo
wpi show-ffu <image.ffu>
```

`--demo` starts an app with a simulated Lumia and a disk in memory, so you can look around without touching anything. Without `--demo` it talks to the phone that is plugged in.

With several phones plugged in, `--socket` tells an app or a command which one to use. `wpi devices` shows the socket of each phone:

```
wpi-gtk --socket 001:2.3
```

It then uses only the phone in that socket, and waits for it when it is away. Put the socket in quotes on Windows, where it is long and has brackets in it. Only one phone at a time can be in mass storage mode: the tool can't tell which disk belongs to which phone, so it stops with an error when there are two.

Terminal app: `wpi-tui` draws the same screens as text in a terminal, on Windows, Linux and macOS:

```
cargo run -p wpi-tui -- --demo
```

Without `--demo` it talks to the phone that is plugged in. The arrow keys move between the things that can be chosen, Tab goes to the next part of the screen, Enter chooses, PgUp and PgDn scroll the page, and `q` ends the program. While an operation runs, `q` ends the program when the operation has ended. Where the other apps open a file dialog, it asks for the path at the bottom of the screen, and Tab completes it. "Copy" hands the text to the terminal, which has to allow programs to set the clipboard (OSC 52). On Linux it showed a real Lumia 550; everything else was only tried with the simulated phone.

Linux app: `wpi-gtk` needs the development packages of GTK 4.14 and libadwaita 1.5 or newer. On Ubuntu 24.04 and Debian:

```
sudo apt install libgtk-4-dev libadwaita-1-dev
cargo run -p wpi-gtk -- --demo
```

Without `--demo` it talks to the phone that is plugged in. `packaging/linux/` has the desktop file and the AppStream file for it, and its icon is `assets/logo.svg`. On Windows and macOS `wpi-gtk` builds as a stub that says it is for Linux.

Windows app: `wpi-win32` is the same interface made of the controls of Windows (buttons, edit fields, a tree of pages), so it is small, follows the light or dark setting and the scaling of the screen, and needs nothing installed besides Windows 10 or 11:

```
cargo run -p wpi-win32 -- --demo
```

Without `--demo` it talks to the phone that is plugged in. Some tasks open the phone as a disk, which Windows allows only to an administrator: "Restart as administrator" at the bottom of the list of pages starts the program again with those rights, with the same arguments, while no operation runs. The new window opens on the page you were on. On Linux and macOS `wpi-win32` builds as a stub that says it is for Windows.

macOS app: `macos/` has an interface built with SwiftUI, for macOS 14 or newer. It unlocked a Lumia 1520. It doesn't talk to the phone itself, it starts `wpi-backend` for that, which it looks for where `WPI_BACKEND` points, next to itself, or in `Contents/Helpers` of the app. The library under it builds on Linux too, and its tests run there. You need Swift 6:

```
cargo build -p wpi-app -p wpi-cli
cd macos
swift build
swift test
sh bundle.sh ../target/debug/wpi-backend ../target/debug/wpi ../dist
```

To build the app and start it in one step, run `macos/run.sh`, or `macos/run.sh --demo` to look around without a phone.

`bundle.sh` makes `WPInternals.app` with `wpi-backend` and `wpi` inside. Start it with `open ../dist/WPInternals.app --args --demo` to look around without a phone. To unlock, the backend needs to open the disk of the phone. When the app starts without the right to do that, it shows what is missing: Full Disk Access, with the icon of the app to drag into System Settings, and administrator rights, for which macOS asks your password to start the backend as root. If you choose "Not Now", "Use Administrator Rights..." in the File menu shows the same page later, and the assistants show a button for the same when the disk may not be opened. A build that is not signed with a certificate needs Full Disk Access again after every update; set `CODESIGN_IDENTITY` to the name of a certificate to sign it. In the macOS archive of a release the app is next to the command line tools.

## Drivers and access

- Windows: it uses the drivers that the original Windows Phone Internals needs and doesn't install or replace any. It also reads and writes the same settings file and repository as the original (`%ProgramData%\WPInternals`).
- Linux: there is no kernel driver, the phone is used from user space. Copy `packaging/linux/60-wpinternals.rules` to `/etc/udev/rules.d/` so it works without root. In the Linux archive of a release, `sudo sh install.sh` does that and puts the programs, the desktop file and its icon under `/usr/local`.
- macOS: the same approach as on Linux, and no driver or rule is needed. The disk of the phone needs administrator rights and Full Disk Access (System Settings > Privacy & Security).

Everything that reads or writes the disk of a phone in mass storage mode needs administrator rights on Windows, root (or access to the disk device) on Linux, and root with Full Disk Access on macOS.

## Leaving mass storage mode

In mass storage mode most phones (USB ID 045E:9006) are only a disk, so there was no way to restart them from the computer. This tool adds a patch to `mobilestartup.efi`, the file the unlock patches anyway: the phone restarts when a USB request asks for it (a vendor request on the control pipe that starts with the bytes 40 57 50 49), or when its disk is ejected (the SCSI command START STOP UNIT with the eject bit). `switch-mode`, the unlock and the relock use it. A phone without the patch stays, and you are asked to hold the power button as before.

- Versions 10.0.10586.318 and 10.0.10586.494 of the file have the patch so far. Their machine code is the same, byte for byte, so the patch is too. A phone gets 10.0.10586.318 when the unlock takes the file from another image because its own version isn't supported, which is always the case for Windows Phone 8.1. A Lumia 550 with Windows 10 Mobile 10.0.10586.494 has the other one. The other 19 versions are patched like the original does it.
- A phone that was unlocked before gets the patch when you unlock it again, or with `wpi enable-root-access` in mass storage mode, which also enables root access. It works from the next time the phone goes to mass storage mode.
- The tool sends the USB request on Linux and macOS, which needs no administrator rights. On macOS it ejects the disk of the phone first. Windows doesn't let a program send such a request to a disk, so the tool ejects the disk there.
- Ejecting the disk in a file manager can restart the phone too.

The original Windows Phone Internals and `wpi` from before this patch (v0.1.0-alpha.4 and older) don't know this patched file. They can still relock a phone with Bootloader Spec B, because the unlock keeps a copy of the original boot files on the phone and the relock puts that copy back. Enabling root access with them fails with "Patch failed". On an older phone (Bootloader Spec A) that got the file with `wpi enable-root-access` there is no such copy. A relock with one of them leaves the patched file there without a warning, and Windows wouldn't start after it: relock such a phone with a `wpi` that has this patch. I read this in the source of both and didn't try it.

## When it can't read your phone

`wpi devices --verbose` lists the USB interfaces of the phone and marks the one the tool would use. It opens the phone to read its descriptors and sends nothing else. Please attach its output if you open an issue. In the apps the Copy button of the log panel copies the whole log. Its "Export..." button saves the log to a folder, and next to it the log files of the phone, if the phone runs Windows and hands them out. The app forgets its log when you close it, so export it before that. The logs may have the IMEI and other numbers of your phone in them, so look at them before you share them.

A running phone has several USB interfaces and only one of them answers. The tool asks the phone which one it is, and takes the last vendor-specific one if the phone doesn't tell. If that is the wrong one for your phone, you can set the number by hand with the `WPI_CARE_INTERFACE` environment variable:

```
WPI_CARE_INTERFACE=2 wpi phone-info
```

A phone that runs Windows can also stop answering altogether: every request then waits 30 seconds and fails with "the phone did not answer in time". I saw this with a Lumia 640 that was passed through to a macOS guest in UTM. MTP still worked, but the interface that the tool uses took no data, also after a restart of the phone. Unplugging the phone and plugging it in again with the virtual machine closed fixed it, so it seems that the phone stops listening when its USB connection is set up a second time, which is what handing it to a virtual machine does. Use the tool outside the virtual machine for a phone that runs Windows. The interfaces say so when it happens.

## Tests

```
cargo test --workspace
```

These tests don't need a phone. There are a bit more than 1,500 of them.

Most crates also have tests that compare the port with the original program. The scripts in `tools/oracle/` run the compiled original against scripted phones and image files and record what it does, and the tests read those records when `WPI_ORACLE_DIR` points to them. Recording needs Windows, PowerShell 7, a build of the original and a few FFU images, so the records are not in this repository. Without them these tests skip themselves.

## Tests on a real phone

```
cargo phone-tests
```

This runs a tour through `wpi`, `wpi-tui` and the app of your system on every phone that is plugged in. A tour reads the phone info, goes to flash mode, saves the partition table and goes back to normal mode. It writes nothing to the phone. It does not try unlock, relock, root access, flashing, backup or mass storage mode, because those write to the phone or can leave it stuck. For those there is another test, see "The life cycle of a phone". If an app asks you to confirm something during a tour, the tour cancels it and fails.

Plug in one phone or several. A USB hub works. The phones are handled one after the other, never at the same time, and you don't have to choose one: each tour uses `--socket` for that. If the tour of a phone fails, the others still have their turn, and the end of the output names every phone that failed. Leave the phones in their USB ports during a run.

No administrator rights are needed. A phone can take up to ten minutes to start Windows, so a full run takes a while, and longer with each phone. The logs are in `target/tmp/phone-tests/`. With several phones each has a folder in there, such as `RM-1040`, or `RM-1040-port-2.3` when two have the same type. The logs hold the IMEI and other numbers of your phone, so look at them before you share them. The results without those numbers are in files of their own, see "The results".

- Windows: the phone needs the drivers from "Drivers and access".
- Linux: install the udev rule from "Drivers and access" and run it in your desktop session, because `wpi-gtk` needs a display.
- macOS: for the app, give your terminal the Accessibility permission (System Settings > Privacy & Security). You also need Swift, see "Building". Keep the screen unlocked. The app comes to the front at the start and for the save dialog.

If you stop a run half way, the phone stays in the mode it was in. `wpi switch-mode normal` brings it back.

To run one interface alone:

```
cargo test -p wpi-cli --test phone -- --ignored --nocapture
cargo test -p wpi-tui --test phone -- --ignored --nocapture
cargo test -p wpi-gtk --test windows -- --ignored --nocapture    # Linux
cargo test -p wpi-win32 --test windows -- --ignored --nocapture  # Windows
cargo test -p wpi-app --test phone -- --ignored --nocapture      # macOS app
```

Some tours also run on the simulated phone. `cargo test --workspace` does that for `wpi-tui` and for the app on Linux (it needs a display) and Windows. `wpi` has no simulated phone. For the macOS app, build as in "Building" and run this in `macos/`, with the same permission and an unlocked screen:

```
WPI_TEST_BACKEND=$PWD/../target/debug/wpi-backend WPI_APP_TOUR=demo swift test --filter AppTourTests
```

### The life cycle of a phone

```
cargo phone-write-tests
```

**This erases every plugged-in phone whose type you list, and it can break them.** It takes them through two life cycles, first with `wpi` and then with `wpi-tui`, and on Windows through a third with `wpi-win32`. Each flashes the stock image, unlocks the boot loader, makes backups in mass storage mode, turns root access on and off if it can, and relocks the boot loader. After each step the test checks on the phone or in the files that it really worked. At the end the phone is locked and has a fresh stock Windows. An unlocked phone may need the stock image twice: when it stays in flash mode after the first flash, the test flashes it once more. `cargo phone-tests` never starts this test. On a real Lumia 640, the life cycle with `wpi` has run on Linux and Windows, and the ones with `wpi-tui` and `wpi-win32` on Windows.

With `wpi-tui` the test opens the app in a terminal of its own, presses the buttons and answers the questions as you would. It ends the app after each step, and `wpi` then reads the phone to check it. All that changes the phone is done in the app. With `wpi-win32` it does the same in a window outside the screen, so you don't see it. The apps send nothing to the service that shares flashing profiles during the test.

On a Lumia 640 each life cycle took 35 to 40 minutes, so less than two hours for all three on Windows. Expect many hours more when there is no flashing profile for the phone. **Stay with the phone.** The Lumia 640 went through without a hand on it, but a phone that can't be restarted from mass storage mode (see "Leaving mass storage mode") needs you: hold its power button for about 10 seconds. A large block of `#` signs tells you when, and which phone it is.

Several phones can be plugged in. They are handled one after the other, and one that fails does not stop the next. But only one phone at a time may be in mass storage mode, because nobody can tell which disk belongs to which phone. So before each command the test looks at all of them. If another phone is in that mode, it stops the life cycle of this one and tells you which phone to restart. If a phone is still in that mode when its life cycle ends, the whole test stops and the next phone is not touched.

Before you start:

1. Make a folder that you keep, with a folder in it for each type of phone, such as `RM-1077`. Fill that with the tool. With the phone plugged in and Windows running, `wpi devices` shows the type, and you can leave out `--product-type` and `--product-code`:

   ```
   wpi download-all --product-type RM-1077 --product-code <code> --folder <folder>/RM-1077
   ```

   This gets the complete stock image and the emergency files. The test never downloads anything. Keep exactly one complete image for each type. If the unlock doesn't know the Windows version of that image, the test says so, and you need a second one, the donor:

   ```
   wpi download-donor-ffu --folder <folder>/RM-1077
   ```

   Root access works only when the patches know the Windows of the stock image. Before the first write, also in a dry run, the test tries it on a copy of that image. If it can't work, the test says so and leaves out the two steps for root access. Everything else runs.

   If you have flashing profiles, put them there as `flashing-profiles.xml`. The test writes that file again at the end, with the profiles it found. It never shares them, and it doesn't look up what others shared.
2. Keep as much space free on the disk of that folder as the phone has storage, and 10 GB more. The try of root access needs about 3 GB there for a short time. Each run saves the partition table and the backups in `RM-1077/backups/`. They hold numbers of your phone, so don't share them.
3. Charge the phones and plug them in. A USB hub works. Start Windows on every phone that is plugged in, also on those that you don't list, and wait until it is ready. Leave them in their USB ports until the end.
4. Get the rights that the unlock needs, see "Drivers and access". On macOS the test runs `wpi` and `wpi-tui` with `sudo` and can't stop for a password. It tells you which line to add for that. Remove the line after the tests.
5. Keep the computer awake, on macOS with `caffeinate -is cargo phone-write-tests`.

Do a dry run first. It reads each listed phone, prints every command with the real file names and what has to be true after it, and writes nothing to the phones:

```
export WPI_PHONE_TESTS_FIRMWARE=<folder>
export WPI_WRITE_PHONES=RM-1077
WPI_WRITE_DRY_RUN=1 cargo phone-write-tests
```

If you agree with all of it, run it without `WPI_WRITE_DRY_RUN`. `WPI_WRITE_PHONES` lists the types of phone that may be erased, separated by spaces or commas. Two plugged-in phones of a listed type are both erased. A phone that is not listed is not touched, and the test names it as skipped. An older phone (Bootloader Spec A) is only read.

If one life cycle fails, the next one does not start. To run one alone, with the same variables:

```
cargo test --release -p wpi-cli --test phone_write -- --ignored --nocapture
cargo test --release -p wpi-cli -p wpi-tui --test phone_write -- --ignored --nocapture the_terminal_app
cargo test --release -p wpi-cli -p wpi-win32 --test phone_write -- --ignored --nocapture the_windows_app  # Windows
```

#### When it stops

If a step fails after the unlock has started, the test goes on to the step that brings the phone back: it turns root access off, relocks, and flashes the stock image. Before the unlock it stops, or flashes once more if the phone is still in flash mode. It stops for good with this phone when it is gone for ten minutes or is in emergency download mode, when another phone is in its USB port, when another phone is in mass storage mode, or when the last flash fails too. The end of the output says what failed on which phone. The whole output is in `cli-life-cycle.log`, `tui-life-cycle.log` and `win32-life-cycle.log`, in `target/tmp/phone-tests/` or in the folder of the phone there.

Ctrl+C stops the test, but not the `wpi` that it started, because the phone could break if that ends in the middle. Leave the cable in until `wpi` has ended too. `wpi-tui` also finishes what it does on the phone, except on Windows, where it ends with the test, as `wpi-win32` does. But you don't see it any more, and it does not end by itself. Wait until the phone has not restarted for 15 minutes, and then end it with `pkill wpi-tui`.

Then ask `wpi devices` for the mode of the phone. With several phones plugged in, add `--socket` with its socket to the commands below:

- Normal mode: Windows runs. Look at `wpi read-gpt`, and start Windows again with `wpi switch-mode normal`. If the list has `IS_UNLOCKED`, `BACKUP_BS_NV` or `BACKUP_EFIESP`, the phone is not locked again. `wpi flash-ffu <stock image>` should lock it.
- Boot manager or flash mode: run `wpi flash-ffu <stock image>`.
- Mass storage mode: hold the power button for about 10 seconds, until the phone vibrates, and look again.
- Not listed, or emergency mode: hold the power button for about 10 seconds with the cable in, and look again. If it is still in emergency mode, stop there and don't try commands on it. Open an issue with the type of the phone and the step that failed.

### The results

Every tour leaves a small file in `target/tmp/phone-tests/results/`, also when it fails, such as `phone-test-RM-1040-linux-gtk.json`. A new run with the same type of phone, system and interface replaces it. When two plugged-in phones have the same type, the name also has the USB port, such as `phone-test-RM-1040-port-2.3-linux-gtk.json`. The port is the end of the socket that `wpi devices` shows, with the bus in front when two phones are in the same port of two buses. If a tour fails before it knows the phone, the type in the name is `unknown`. Delete such a file when you know why it failed, because no later run replaces it once the phone is known. The tours of the simulated phone and dry runs write to `results-demo/` instead. The file of a life cycle ends in `-life-cycle.json`.

These files are made to be published. They have:

- whether the test passed, its steps with their times, and the step that failed
- for a life cycle, the steps that were skipped and why, and whether someone had to press a button of the phone
- the name and type of the phone, its USB port if there were two of that type, its product code, its firmware version, and what `wpi phone-info` says about the flash app, SecureBoot and JTAG
- the system with its version, and the version and commit of the source, and whether it had changes that were not committed

They never have the IMEI, a serial number, a MAC address, the Public ID, the root key hash, the text of an error or a path of your computer. Those stay in the logs next to the folder.

```
cargo phone-report
```

This prints the results as a Markdown table, with a row for each type of phone, and one for each USB port when two had the same type. The port only tells phones apart while they stay plugged in, so delete the old results of that type when you moved them. It reads the folder above, or the folders you give it. If there are two results for the same phone, system, interface and kind of test, the later one counts. If the results are from more than one commit, or from source with changes, the first lines say so.

### For a release

The tests build and test the source that is checked out, not the files of the release. So check out the tag first, on every machine:

```
git checkout <tag>
cargo phone-tests
gh release upload <tag> target/tmp/phone-tests/results/phone-test-*.json --clobber
```

The folder keeps the results of earlier runs. Delete those of another version before you upload. When all machines are done, make the table on one of them:

```
gh release download <tag> --pattern 'phone-test-*.json' --dir <folder>
cargo phone-report <folder> > phone-tests.md
gh release upload <tag> phone-tests.md --clobber
```

## License and credits

MIT, the same as the original, see [LICENSE](LICENSE).

All credit for the research and for the original tool goes to Rene Lergner (Heathcliff74) and the contributors of Windows Phone Internals.

Thanks to [LumiaDB](https://lumiadb.com) for keeping the firmware available.
