# wpi

A Rust port of [Windows Phone Internals](https://github.com/ReneLergner/WPinternals), the tool that unlocks the bootloader of Nokia and Microsoft Lumia phones, flashes them and enables root access on them.

The goal is to have it running on Windows, Linux and macOS, with its parts usable as separate Rust libraries. It is ported from the C# code of [my fork](https://github.com/balcsida/WPinternals) (branch `unified`).

## This is very-very alpha at the moment

Nothing in here has been run against a real phone yet. Everything was tested on simulated phones and on firmware image files only.

The tool writes to the bootloader and to the partitions of a phone, so a bug can brick it. Please don't use it on a phone you care about. For real work use the original Windows Phone Internals for now.

What I know is missing or untested:

- No test on real hardware, in any mode, on any operating system.
- macOS was only compiled, never run. Linux was tested in WSL, where there is no USB bus.
- Unlock and relock of the older phones (Bootloader Spec A) never ran from start to end, I had no firmware image for them.
- The unlock, relock, root access and mode switching flows are ported from the source and tested on simulated phones. Only the parts under them (payloads, image patching, flashing, backup) were compared with what the original program produces.
- Downloading firmware and flashing MMOS are not ported. The Patcher is not ported either.
- Sharing flashing profiles is not wired up, there is no HTTP client in it yet.
- A backup archive can't be flashed back as a custom ROM. The original has the same problem.

## What is in it

- `wpi`, a command line tool with the commands of the original: `flash-ffu`, `unlock-bootloader`, `relock-phone`, `enable-root-access`, `backup`, `switch-mode` and so on. `wpi --help` lists all of them. The original names work as aliases, e.g. `flashffu`.
- `wpi-gui`, a graphical interface built with [egui](https://github.com/emilk/egui).
- The libraries below, one crate each.

| Crate | What it does |
| --- | --- |
| `wpi-usb` | Finds Lumia phones on USB, tells which mode they are in and opens a connection |
| `wpi-transport` | The connection to a phone as the protocol crates see it, and test doubles for it |
| `lumia-flashapp` | Protocol of the UEFI applications of a Lumia: boot manager, flash app, phone info app |
| `lumia-ncsd` | The JSON-RPC interface of a running Lumia (normal and label mode) |
| `ms-ufp` | Unified Flashing Platform protocol of the newer Microsoft devices |
| `ms-simpleio` | Simple IO protocol of the Windows Phone bootloader |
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
| `wpi-core` | Follows a phone through its modes and switches between them |
| `wpi-bytes` | Byte helpers shared by the other crates |
| `wpi-test-oracle` | Test support for the reference data, see below |
| `wpi-cli` | The `wpi` command line tool |
| `wpi-gui` | The graphical interface |

## Download

There are prebuilt archives for Windows, Linux and macOS on the [releases page](https://github.com/balcsida/wpi/releases). They are prereleases, so the warning above applies to them.

The macOS binaries are not signed with a developer certificate, so macOS blocks them after a download from the browser. To allow them, run this on the extracted folder:

```
xattr -dr com.apple.quarantine <folder>
```

## Building

You need Rust 1.89 or newer.

```
cargo build --release
```

This gives you `target/release/wpi` and `target/release/wpi-gui`.

Two things you can try without a phone:

```
wpi-gui --demo
wpi show-ffu <image.ffu>
```

`wpi-gui --demo` starts the interface with a simulated Lumia and a disk in memory, so you can look around without touching anything. Without `--demo` it talks to the phone that is plugged in.

## Drivers and access

- Windows: it uses the drivers that the original Windows Phone Internals needs and doesn't install or replace any. It also reads and writes the same settings file and repository as the original (`%ProgramData%\WPInternals`).
- Linux: there is no kernel driver, the phone is used from user space. Copy `packaging/linux/60-wpinternals.rules` to `/etc/udev/rules.d/` so it works without root.
- macOS: the same approach as on Linux, but as I wrote above, it never ran there.

Everything that reads or writes the disk of a phone in mass storage mode needs administrator rights on Windows and root (or access to the disk device) on Linux and macOS.

## Tests

```
cargo test --workspace
```

The tests don't need a phone. There are a bit more than 1,100 of them.

Most crates also have tests that compare the port with the original program. The scripts in `tools/oracle/` run the compiled original against scripted phones and image files and record what it does, and the tests read those records when `WPI_ORACLE_DIR` points to them. Recording needs Windows, PowerShell 7, a build of the original and a few FFU images, so the records are not in this repository. Without them these tests skip themselves.

## License and credits

MIT, the same as the original, see [LICENSE](LICENSE).

All credit for the research and for the original tool goes to Rene Lergner (Heathcliff74) and the contributors of Windows Phone Internals.
