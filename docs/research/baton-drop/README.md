# Baton Drop (CVE-2022-21894) feasibility on Lumia phones

Can Baton Drop (CVE-2022-21894, the bootmgr memory-truncation Secure Boot
bypass) unlock a Bootloader Spec B Lumia, i.e. one whose UEFI Secure Boot the
current tool cannot defeat by patching signed boot files?

Status: static analysis is done, and I bench-tested it on a locked Lumia 930
(RM-1045). Delivery (custom flash) and the keyless `bootsequence` trigger work,
the chain reaches `winload`, but the Secure Boot policy-drop does not fire and
`winload` is rejected (`0xc0000221`) with Secure Boot still on. See
[On-device results](#on-device-results-lumia-930-rm-1045). Every claim is
labelled `VERIFIED` (read in the bytes/disassembly), `TESTED` (seen on the 930),
`INFERRED`, or `NOT CHECKED`.

## Verdict

It builds and it triggers, but it does not land on the 930, and it is not needed
there.

The flaw is present and unpatched in the phone's own signed boot manager, and
the static chain below holds. On the bench, delivery and trigger work and the
chain reaches `winload`, but the policy-drop does not fire: `winload` (a
pristine, correctly checksummed, signed ARM PE) is rejected with `0xc0000221`
while Secure Boot stays on. The block is downstream of the statically verified
gates, in the FVE (BitLocker) Secure Boot validation of the booted volume
(`BlFveSecureBootUnlockBootDevice`, `FvebpValidateCodeIdentityOnUnlock`), which
is phone- and volume-specific.

And it is moot in practice. The 930's flash app is open (RDC present, "Flash app
security: Disabled"), so the shipped NV-variable unlock already unlocks it.
Baton Drop stays a dead end as a practical unlock here. It would only matter on
a phone whose flash app is closed and whose boot manager predates the 2022 fix.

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
   does. On the bench this gate is satisfied and the policy still does not drop
   (see below), so the real blocker is step 6's FVE unlock validation, not this
   condition.
5. The phone boot manager would accept the PoC's loader (`VERIFIED` for the
   1520). The PoC's Windows RT `winload.efi` (6.3.9600.16384) chains to
   Microsoft Root 2010, which is `KnownRoot 6` in the phone's root table, and
   matches scenario-128 policy signer 0. It is not in `Boot.stl`. See
   `winload-rt/`, `bootmgr-accept/`.
6. That loader runs the unsigned payload (`VERIFIED` on the PoC winload). Under
   `testsigning` it accepts the PoC's self-signed `hal.dll` (which imports the
   patched `mcupdate.dll`), which loads `\stage2.dll` and `\boot.efi` from the
   ESP. All nine hard-coded payload offsets match the file.

## On-device results (Lumia 930, RM-1045)

Bench-tested on my own locked 930 (MSM8974, 2 GB; flash protocol 2.34; flash app
2.59; `SecureBoot: Enabled`, Platform and UEFI; firmware
`02540.00019.14522.26000`). Its `bootarm.efi` is byte-identical to the analysed
1520's. Everything here is `TESTED` unless noted.

- Delivery works. The older-method custom flash writes a modified EFIESP and the
  BCD + `payload.vhd` to the locked phone (Secure Boot on, so `choose_method`
  picks custom flash). The write vector is reliable, and USB flash-mode recovery
  (reflash stock EFIESP, or a full FFU) is the safety net.
- Trigger works. A keyless `{bootmgr} bootsequence` to a crafted OS-loader entry
  fires without a key press, and the chain reaches `winload`.
- But the policy-drop does not fire. `winload` is rejected with `0xc0000221`.
  The `winload` in the trimmed VHD is a pristine, correctly checksummed,
  Authenticode-signed ARM PE (`VERIFIED`), so this is boot-time Secure Boot
  validation refusing a sound image: the policy was not dropped.
- The memory cut-off is not the cause. On the 930 RAM starts at 0, OS RAM is
  `0x0FF00000` to `0x80000000`, and a cut at `0x20000000` leaves about 257 MiB
  below (winload) and about 1.5 GiB above (policy). The geometry is fine, and
  `0x20000000` and `0x40000000` failed the same way (`VERIFIED` from the UEFI
  memory map).
- The real blocker is the FVE Secure Boot validation. Gate 4's `(4,7)` marker is
  present in the PoC VHD, so the block is downstream, in
  `BlFveSecureBootUnlockBootDevice`, `FvebpValidateCodeIdentityOnUnlock` /
  `FvebpVerifyWimTrustForDevice`: the unlock of the booted BitLocker volume has
  to validate against this phone before the dynamic OS-device flags that drive
  the second (truncatable) policy serialisation are set. Satisfying it means
  rebuilding the VHD's FVE/validation data for this phone, which is a large,
  phone-specific effort.
- I couldn't read the live policy over USB while locked. Mass storage never
  settles: the phone briefly exposes the Qualcomm `QHSUSB__BULK` interface, then
  reboots back to normal, because the unsigned mass-storage boot app is not
  accepted on a locked phone. The flash app's UEFI-variable reads (`GUFV`/`GUVS`)
  are refused by this firmware (status `0x000B`, `NOKU` in boot manager), and
  `NOKT` only returns the GPT. So `UEFI_BS_NV` can't be dumped without unlocking
  first (which rewrites it), and it wasn't needed: gate 4 lives in the VHD,
  settled offline.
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

- Memory cut-off: `RESOLVED`. `0x20000000` is the correct geometry for the 930
  (RAM from 0, OS RAM `0x0FF00000` to `0x80000000`), and it was never the lever:
  `0x20000000` and `0x40000000` both reach `winload` and both fail the same way.
- FVE Secure Boot validation: the live blocker (see On-device results). Open:
  what exactly `FvebpValidateCodeIdentityOnUnlock` / `FvebpVerifyWimTrustForDevice`
  require of the booted volume on this phone, and whether a per-phone VHD could
  satisfy them.
- The phone's `RevocationList` UEFI variable: still not read. `GUFV` is refused
  by this firmware, so it can't be read over USB without unlocking.
- Delivery and USB flash-mode recovery: now `TESTED`, both work. The reduced
  driver set and the dynamic VHD are still read-from-code only.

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
  Nothing was written to the phone to produce them (reads, mode switches, and the
  recoverable custom-flash exploit only), and I left it locked and in normal
  mode.
