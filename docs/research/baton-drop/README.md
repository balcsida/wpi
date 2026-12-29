# Baton Drop (CVE-2022-21894) on Lumia phones — feasibility study

Can **Baton Drop** (CVE-2022-21894, the "bootmgr memory-truncation" Secure
Boot bypass) unlock a **Bootloader Spec B** Lumia, i.e. one whose UEFI Secure
Boot the current tool cannot defeat by patching signed boot files?

**Status: static analysis only. As of this writing nothing in this study has
been run on a phone or in an emulator.** Every claim below is labelled
`VERIFIED` (read in the bytes/disassembly), `INFERRED`, or `NOT CHECKED` in
the per-area notes.

## Verdict

**Buildable and testable in principle; not yet demonstrated.** The flaw is
present and unpatched in the phones' own, signed boot manager, and nothing in
that boot manager blocks the exploit. But landing it needs the public PoC's
*indirect* route (an OS-loader entry whose device is a BitLocker-protected
VHD), and the final proof needs a bench test on a throwaway phone.

The chain, and where each link was confirmed:

1. **The bug is in the phone's code (`VERIFIED`).** In both the Lumia 1520's
   and the 950 XL's `mobilestartup.efi`/boot manager, `truncatememory` /
   `avoidlowmemory` are applied during library init **before** the Secure
   Boot policy is read, and a policy that then falls in truncated memory is
   simply not found. See `re-1520/`, `re-950xl/`.
2. **A missing policy is treated as success (`VERIFIED`).** With no policy,
   `testsigning` / `nointegritychecks` are honoured unfiltered. The January
   2022 fix (child fails init when there is no policy and Secure Boot is on)
   is **absent** from these phone builds.
3. **No other barrier in the boot manager (`VERIFIED`).** No OriginalFilename
   blocklist; the security-version check never refuses a load; `avoidlowmemory`
   is honoured.
4. **The hard condition (`VERIFIED`).** The policy is only re-serialised above
   the cut-off for an OS-loader/resume entry whose `osdevice` is a BitLocker
   volume carrying Secure-Boot validation data. The stock `mobilestartup.efi`
   entry never triggers it, so the attack must go through an OS-loader entry,
   exactly as the public PoC does.
5. **The phone boot manager would accept the PoC's loader (`VERIFIED` for the
   1520).** The PoC's Windows RT `winload.efi` (6.3.9600.16384) chains to
   Microsoft Root 2010, which is `KnownRoot 6` in the phone's root table, and
   matches scenario-128 policy signer 0. It is not in `Boot.stl`. See
   `winload-rt/`, `bootmgr-accept/`.
6. **That loader runs the unsigned payload (`VERIFIED` on the PoC winload).**
   Under `testsigning` it accepts the PoC's self-signed `hal.dll` (which
   imports the patched `mcupdate.dll`), which loads `\stage2.dll` + `\boot.efi`
   from the ESP. All nine hard-coded payload offsets match the file.

## Baton Drop vs. the tool's existing unlock

The tool already unlocks Bootloader Spec B phones, so it is worth stating what
Baton Drop would and would not add. They are **different bugs**:

- **The tool's unlock (`LumiaUnlockUEFI`, `crates/wpi-unlock`) — `VERIFIED` in
  code.** It turns UEFI Secure Boot **off** by writing the phone's NV
  variables (the classic WPinternals approach), then writes an unlocked EFIESP
  and patches MainOS. The result is a persistent, full unlock, with
  `relock-phone` to undo it.
- **Baton Drop (CVE-2022-21894).** A *boot-manager* bypass: a crafted BCD makes
  `bootmgr` lose the Secure Boot policy, so one unsigned `winload` runs **per
  boot**. It does not turn Secure Boot off and does not persist beyond the
  crafted boot chain.

Both reach the locked phone the same way — the older-method **custom flash**
(`choose_method` picks it because Secure Boot is on). So on these phones Baton
Drop is an **alternative** bypass, not an improvement: the NV-variable unlock
is more complete, already shipped and tested, and its bug is no more patched
than Baton Drop's here. Baton Drop would matter only where the NV-variable
route is closed but the pre-2022 boot manager still ships — which is why its
feasibility is worth documenting even though the tool does not need it to
unlock a 930.

## Open items before/at a bench test

- **Memory cut-off** is `INFERRED` (`0x20000000` for a 2 GB MSM8974; the PoC's
  `0xA0000000` suits a tablet whose RAM starts at `0x80000000`, wrong for a
  phone whose RAM starts at 0). Validate against the target's real map and
  **probe a normal boot with only `{bootmgr} avoidlowmemory` changed first.**
- **The phone's `RevocationList` UEFI variable** can hold a newer blocklist
  than `Boot.stl`; not read.
- The reduced driver set and the dynamic VHD come from reading code only.
- A locked Spec B phone still needs a write vector to receive a modified
  EFIESP (the tool's custom-flash path), and USB flash-mode recovery must be
  confirmed on the actual phone — it is the only safety net.

## Prior art

No public report of Baton Drop used on any Lumia / Windows Phone / Windows 10
Mobile device was found. The only adjacent claim is the `batondrop_armv7`
author's note of success on the Qualcomm MSM8960 Dell XPS 10 (Windows RT). All
Lumia boot managers predate the 2022 fix. (Prior-art search was the
`bd-priorart` task; its scraped source pages are intentionally not committed.)

## Side CVEs (asked about, both no use here)

- **CVE-2026-8863** — 11 old Microsoft-signed x64 shim bootloaders; all x64,
  none 32-bit ARM. See `cve8863_parse.py`.
- **CVE-2025-3052** — DT Research x64 BIOS tooling; `poc3052/pe.py` confirms
  the only binary is PE machine `0x8664`. No ARM, no usable chain.

## Layout

| dir | what it documents |
|---|---|
| `re-1520/` | Lumia 1520 (RM-937, WP8.1) boot-manager static analysis |
| `re-950xl/` | Lumia 950 XL (RM-1085, W10M) boot-manager static analysis |
| `bootmgr-accept/` | whether the 1520 bootmgr would load & start the PoC winload |
| `winload-rt/` | the PoC's Windows RT `winload.efi` static analysis |
| `recipe/` | the public PoC's on-disk layout: BCD / PE / FVE / VHD dumps |
| `vhd-small/` | shrinking the PoC's 128 MiB `payload.vhd` to fit an ESP |
| `vhd-build/` | set-B keep-list + the flashable test-set README |

The `re-*` directory names are the research tasks that produced them.

## Build artifacts and inputs are NOT in git

Deliberately excluded (rebuild from the notes + scripts): the public PoC and
its Microsoft-signed binaries (`winload.efi`, `hal.dll`, `mcupdate.dll`,
`boot.efi`, `stage2.dll`), any `payload.vhd`, all firmware / FFUs, extracted
partition images, Microsoft PDBs, and any phone's own EFIESP dump. The scripts
use scratchpad-relative paths and expect those inputs beside them.

## Provenance

- Baton Drop PoC: <https://github.com/Wack0/CVE-2022-21894> and the ARM port
  <https://github.com/Wack0/batondrop_armv7> (built for the MSM8960 Dell XPS 10).
- Symbol names are from Microsoft's public PDBs (msdl). The analysis is
  reverse-engineering documentation of publicly disclosed, long-patched
  behaviour, for unlocking the maintainer's own devices.
