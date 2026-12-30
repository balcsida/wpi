# Baton Drop (CVE-2022-21894) feasibility on Lumia phones

Can Baton Drop (CVE-2022-21894, the bootmgr memory-truncation Secure Boot
bypass) unlock a Bootloader Spec B Lumia, i.e. one whose UEFI Secure Boot the
current tool cannot defeat by patching signed boot files?

Status: static analysis is done, and I bench-tested it on a locked Lumia 930
(RM-1045), end to end. Delivery (custom flash) and the keyless `bootsequence`
trigger work, `winload` runs, and once I completed the boot-driver set the chain
handed off to the PoC's unsigned EFI payload: the 930 printed `baton drop into
efi payload` and halted. So Baton Drop does run unsigned EFI code past the 930's
Secure Boot. The earlier `0xc0000221` was not Secure Boot, it was my own trimmed
`payload.vhd` being corrupt (see
[On-device results](#on-device-results-lumia-930-rm-1045)); with that fixed,
`winload` loads and executes. Every claim is labelled `VERIFIED` (read in the
bytes/disassembly), `TESTED` (seen on the 930), `INFERRED`, or `NOT CHECKED`.

## Verdict

It builds, it triggers, and on the 930 it runs the whole chain: `winload`, the
boot-start drivers, and then the PoC's unsigned EFI payload, which printed `baton
drop into efi payload` and halted. My earlier reading that it does not land was
wrong, and so was the FVE-validation theory I had: the block was a bug in my own
VHD trimming, not anything on the phone.

The flaw is present and unpatched in the phone's own signed boot manager, and
the static chain below holds. On the bench, delivery and trigger work, and with a
correctly built `payload.vhd` the chain runs `winload`, loads the boot-start
driver set, and executes the PoC's unsigned EFI payload past Secure Boot. The old
`0xc0000221` came from my trimmer writing
zero-plaintext sectors as a literal zero ciphertext; the phone's bootmgr
AES-decrypts every sector, so those sectors turned to garbage inside `winload`
(and `hal`, `ntoskrnl`, the drivers) and the PE checksum failed at image load.
Fixing the trimmer (encrypt the zero live sectors for real) clears it. See
[On-device results](#on-device-results-lumia-930-rm-1045).

And it is moot in practice. The 930's flash app is open (RDC present, "Flash app
security: Disabled"), so the shipped NV-variable unlock already unlocks it.
Baton Drop stays an alternative, not an improvement, here. It would only matter
on a phone whose flash app is closed and whose boot manager predates the 2022
fix.

The chain, and where each link was confirmed:

1. The bug is in the phone's code (`VERIFIED`). In both the Lumia 1520's and the
   950 XL's `mobilestartup.efi`/boot manager, `truncatememory` and
   `avoidlowmemory` are applied during library init before the Secure Boot
   policy is read, and a policy that then falls in truncated memory is simply
   not found. See `re-1520/`, `re-950xl/`.
2. A missing policy is treated as success (`VERIFIED`). With no policy,
   `testsigning` and `nointegritychecks` are honoured unfiltered. The January
   2022 fix (child fails init when there is no policy and Secure Boot is on) is
   absent from these phone builds.
3. No other barrier in the boot manager (`VERIFIED`). No OriginalFilename
   blocklist, the security-version check never refuses a load, `avoidlowmemory`
   is honoured.
4. The hard condition (`VERIFIED`, refined on the bench). The policy is only
   re-serialised above the cut-off for an OS-loader/resume entry whose
   `osdevice` is a BitLocker volume carrying Secure Boot validation data. The
   specific trigger is a BitLocker FVE dataset entry `(entryType 4, valueType
   7)` on the booted volume, read by `FvebpUseKey` / `FveDatasetGetNext` and
   acted on by `BlFveQueryDynamicOsDeviceFlags`, so it is a property of the VHD,
   not of the phone's NV. The public PoC's `payload.vhd` carries exactly that
   entry (an empty 8-byte marker at dataset offset `0x194`, confirmed offline by
   parsing the FVE dataset). The stock `mobilestartup.efi` entry never triggers
   it, so the attack has to go through an OS-loader entry, like the public PoC
   does. On the bench this gate is satisfied and `winload` runs once the VHD is
   built correctly (see below).
5. The phone boot manager would accept the PoC's loader (`VERIFIED` for the
   1520). The PoC's Windows RT `winload.efi` (6.3.9600.16384) chains to
   Microsoft Root 2010, which is `KnownRoot 6` in the phone's root table, and
   matches scenario-128 policy signer 0. It is not in `Boot.stl`. See
   `winload-rt/`, `bootmgr-accept/`.
6. That loader runs the unsigned payload (`VERIFIED` on the PoC winload, `TESTED`
   on the 930). Under `testsigning` it accepts the PoC's self-signed `hal.dll`
   (which imports the patched `mcupdate.dll`), which loads `\stage2.dll` and
   `\boot.efi` from the ESP. All nine hard-coded payload offsets match the file.
   On the 930 the chain ran right through to this payload, which printed `baton
   drop into efi payload` and halted.

## On-device results (Lumia 930, RM-1045)

Bench-tested on my own locked 930 (MSM8974, 2 GB; flash protocol 2.34; flash app
2.59; `SecureBoot: Enabled`, Platform and UEFI; firmware
`02540.00019.14522.26000`). Its `bootarm.efi` is byte-identical to the analysed
1520's. Everything here is `TESTED` unless noted.

- Delivery works. The older-method custom flash writes a modified EFIESP (the
  BCD + `payload.vhd`) to the locked phone (Secure Boot on, so `choose_method`
  picks custom flash). The write vector is reliable, and USB flash-mode recovery
  (reflash stock EFIESP, or a full FFU) is the safety net.
- Trigger works, and it is the keyless one. A `{bootmgr} bootsequence` to a
  crafted OS-loader entry fires on a plain power-on, no key press, and the chain
  reaches `winload`. The `54000002` key-action (Volume-Down at power-on) did not
  fire for me, the phone just booted WP8.1; the `bootsequence` entry is the
  working trigger.
- The full chain runs. With a correctly built `payload.vhd`, `winload` loads and
  executes, loads the boot-start drivers, and hands off to the PoC's unsigned EFI
  payload, which printed `baton drop into efi payload` on the 930 and halted (its
  `boot.efi` is a self-authored unsigned ARM EFI app that writes that one line and
  `__wfi`-loops, `research/armv7/src/boot.c`). Getting there meant completing the
  boot-driver set: `winload` stopped in turn on each critical driver I had trimmed
  out, naming it with status `0xc000000f` ("critical system driver is missing or
  contains errors"), never a Secure Boot signature error (that would be
  `0xc0000428`). First `FsDepends.sys`, then the FAT and NTFS filesystem drivers
  (`fastfat.sys`, `ntfs.sys`) plus the one remaining critical driver the `Start=0`
  closure missed (`msgpioclx.sys`); with those in, the chain reached the payload.
  The 56-file payload's 52 PE files all pass a strict always-AES checksum.
- The old `0xc0000221` was my bug, not the phone's. My VHD trimmer (`vhd-small/`)
  wrote a literal all-zero ciphertext for every zero-plaintext sector. That is
  fine for free space, but for zero bytes inside live content (interior pages of
  a PE, directory slack, used FAT entries) it is wrong: the phone's bootmgr
  AES-decrypts every sector, and `AES-decrypt(0)` is not zero, so those sectors
  decrypt to garbage inside `winload` and the kept drivers and the PE checksum
  fails at image load. My own decryptor took the same zero shortcut, so my
  checks passed and I misread the failure as Secure Boot. A strict always-AES
  decrypt shows it: on the flashed VHD 24 of the 33 kept PE files fail their
  checksum; on a correctly re-encrypted VHD all 33 pass. Fix: encrypt the
  zero-plaintext live sectors for real and keep the shortcut only for free
  space. `VERIFIED` offline and `TESTED` on the phone.
- The memory cut-off was never the cause either. On the 930 RAM starts at 0, OS
  RAM is `0x0FF00000` to `0x80000000`, and a cut at `0x20000000` leaves about
  257 MiB below (winload) and about 1.5 GiB above (policy). `0x20000000` and
  `0x40000000` both reach `winload`; they failed the same way only because both
  carried the same corrupt VHD. `VERIFIED` from the UEFI memory map.
- The FVE Secure Boot validation theory is withdrawn. Gate 4's `(4,7)` marker is
  in the PoC VHD, the volume unlocks clear-key, and the header parses; nothing
  there blocked the boot. The real and only block was the corrupt VHD above.
- I couldn't read the live policy or `UEFI_BS_NV` over USB while locked, and did
  not need to. Mass storage never settles: the phone briefly exposes the
  Qualcomm `QHSUSB__BULK` interface, then reboots back to normal, because the
  unsigned mass-storage boot app is not accepted on a locked phone. The flash
  app's UEFI-variable reads (`GUFV`/`GUVS`) are refused by this firmware (status
  `0x000B`, `NOKU` in boot manager), and `NOKT` only returns the GPT.
- Baton Drop is unnecessary here. The phone reports an RDC
  (research-and-development certificate) present and "Flash app security:
  Disabled", so the flash app accepts unsigned writes. The shipped NV-variable
  unlock (`enable-test-signing` / `unlock-bootloader`, which writes the SB-off
  `UEFI_BS_NV` and keeps the original as `BACKUP_BS_NV`) unlocks this 930
  directly.

Environment note (macOS, Apple silicon): `system_profiler SPUSBDataType` returns
nothing on this build, use `ioreg` instead. Raw mass-storage disk reads need
root and the phone's disk to enumerate, which it doesn't, per above.

## Baton Drop vs. the tool's existing unlock

The tool already unlocks Bootloader Spec B phones, so it is worth saying what
Baton Drop would and would not add. They are different bugs:

- The tool's unlock (`LumiaUnlockUEFI`, `crates/wpi-unlock`), `VERIFIED` in code,
  and the 930's flash app accepts it (`TESTED`). It turns UEFI Secure Boot off
  by writing the phone's NV variables (the classic WPinternals approach), then
  writes an unlocked EFIESP and patches MainOS. The result is a persistent, full
  unlock, with `relock-phone` to undo it.
- Baton Drop (CVE-2022-21894). A boot-manager bypass: a crafted BCD makes
  `bootmgr` lose the Secure Boot policy, so one unsigned `winload` runs per boot.
  It does not turn Secure Boot off and does not persist beyond the crafted boot
  chain.

Both reach the locked phone the same way, the older-method custom flash
(`choose_method` picks it because Secure Boot is on). So on these phones Baton
Drop is an alternative bypass, not an improvement: the NV-variable unlock is more
complete, already shipped and tested, and its bug is no more patched than Baton
Drop's here. The bench confirmed the 930's flash app is open, so the NV route is
wide open. Baton Drop would only matter where that route is closed but the
pre-2022 boot manager still ships, which is why its feasibility is worth
documenting even though the tool does not need it to unlock a 930.

## Open items (updated after the bench test)

- Memory cut-off: `RESOLVED`, and it was never the lever. `0x20000000` is the
  correct geometry for the 930; `0x20000000` and `0x40000000` both reach
  `winload`.
- The trimmed VHD: `RESOLVED`. The literal-zero-ciphertext bug (see On-device
  results) was the real blocker. The trimmer now encrypts the zero live sectors
  for real and every kept PE checksum passes a strict always-AES decrypt.
- Boot-driver closure: `RESOLVED`. The 37-file keep-set was too small; `winload`
  wanted boot-start drivers it did not have. The `Start=0` set plus `FsDepends.sys`,
  the FAT and NTFS filesystem drivers and `msgpioclx.sys` (the one critical driver
  the `Start=0` closure missed) is complete and fits the ESP budget (56 files,
  about 19.7 MiB).
- Full policy-drop confirmation: `RESOLVED` (`TESTED`). The chain ran past
  `winload` and the drivers to the PoC's unsigned EFI payload, which printed
  `baton drop into efi payload` on the 930. Secure Boot is on and no boot ever
  returned `0xc0000428`, so the self-signed `hal.dll` / patched `mcupdate.dll`
  chain is accepted and unsigned EFI code runs past Secure Boot.
- The phone's `RevocationList` UEFI variable: still not read. `GUFV` is refused
  by this firmware, so it can't be read over USB without unlocking.
- Delivery and USB flash-mode recovery: `TESTED`, both work.

## Prior art

No public report of Baton Drop used on any Lumia / Windows Phone / Windows 10
Mobile device was found. The only adjacent claim is the `batondrop_armv7`
author's note of success on the Qualcomm MSM8960 Dell XPS 10 (Windows RT). All
Lumia boot managers predate the 2022 fix. (Prior-art search was the `bd-priorart`
task, its scraped source pages are intentionally not committed.)

## Side CVEs (asked about, both no use here)

- CVE-2026-8863: 11 old Microsoft-signed x64 shim bootloaders, all x64, none
  32-bit ARM. See `cve8863_parse.py`.
- CVE-2025-3052: DT Research x64 BIOS tooling, `poc3052/pe.py` confirms the only
  binary is PE machine `0x8664`. No ARM, no usable chain.

## Layout

| dir | what it documents |
|---|---|
| `re-1520/` | Lumia 1520 (RM-937, WP8.1) boot-manager static analysis |
| `re-950xl/` | Lumia 950 XL (RM-1085, W10M) boot-manager static analysis |
| `bootmgr-accept/` | whether the 1520 bootmgr would load and start the PoC winload |
| `winload-rt/` | the PoC's Windows RT `winload.efi` static analysis |
| `recipe/` | the public PoC's on-disk layout: BCD / PE / FVE / VHD dumps |
| `vhd-small/` | shrinking the PoC's 128 MiB `payload.vhd` to fit an ESP |
| `vhd-build/` | set-B keep-list and the flashable test-set README |

The `re-*` directory names are the research tasks that produced them.

## Build artifacts and inputs are not in git

Deliberately excluded (rebuild from the notes and scripts): the public PoC and
its Microsoft-signed binaries (`winload.efi`, `hal.dll`, `mcupdate.dll`,
`boot.efi`, `stage2.dll`), any `payload.vhd`, all firmware / FFUs, extracted
partition images, Microsoft PDBs, and any phone's own EFIESP dump. The scripts
use scratchpad-relative paths and expect those inputs beside them.

## Provenance

- Baton Drop PoC: https://github.com/Wack0/CVE-2022-21894 and the ARM port
  https://github.com/Wack0/batondrop_armv7 (built for the MSM8960 Dell XPS 10).
- Symbol names are from Microsoft's public PDBs (msdl). The analysis is
  reverse-engineering documentation of publicly disclosed, long-patched
  behaviour, for unlocking my own devices.
- On-device results are from bench testing on my own locked Lumia 930 (RM-1045).
  The only writes are recoverable custom flashes of the exploit EFIESP; a stock
  EFIESP reflash or a full FFU restores it, and the NV-variable unlock still
  works the normal way.
