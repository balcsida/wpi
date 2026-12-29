# Baton Drop (CVE-2022-21894) bench-test set — 2 GB MSM8974 Lumia

**Nothing here has run on a device or emulator. This is a static-analysis
artifact for a *bench test on a brick-tolerant phone*, not a finished unlock.**

Target: a Snapdragon 800 (MSM8974), 2 GB Lumia — **Lumia 1520 (RM-937)** or
**Lumia 930 (RM-1045)**. The set is self-contained and phone-independent; the
only phone-specific value is the memory cut-off (see Caveat 1).

## Files and where they go on the phone's EFIESP

| ESP path | source | notes |
|---|---|---|
| `\EFI\Microsoft\Boot\BCD` | patched PoC BCD | **replaces** the phone's BCD |
| `\payload.vhd` | set-B trimmed VHD, 15,267,328 B | winload + minimal OS, BitLocker clear-key |
| `\boot.efi` | PoC final payload (THUMB) | prints + infinite loop |
| `\stage2.dll` | PoC stage2 (ARMNT) | frees firmware memory, calls boot.efi |

Keep the phone's own `bootarm.efi`, `mobilestartup.efi` and everything else.
Total added ≈ 15 MB; the 1520 ESP has ~23.5 MB free. The phone's bootmgr
(`bootarm.efi`) is the vulnerable component and is left untouched.

## How it is meant to work (the chain — all static, VERIFIED unless noted)

1. Phone firmware starts the phone's own `bootarm.efi` (bootmgr).
2. bootmgr reads our `BCD`. `{bootmgr}` sets `avoidlowmemory=0x20000000`;
   `default` → the `baton drop` loader object.
3. The loader applies `truncatememory=0x20000000` **before** reading the
   Secure Boot policy. The policy sits in truncated memory → not found →
   treated as success → `testsigning` honoured unfiltered.
4. bootmgr loads `\windows\system32\boot\winload.efi` from `\payload.vhd`
   (a BitLocker FAT32 volume with a clear key).
5. winload, under testsigning, accepts the self-signed `hal.dll`, which
   imports the patched `mcupdate.dll`.
6. `mcupdate.dll` loads `\stage2.dll` and `\boot.efi` from the ESP and jumps
   to the payload.

## Reading the result

- **Payload reached (want):** the phone **hangs** (boot.efi loops forever).
  On-screen text is *not* a reliable signal — the trimmed VHD has no font
  files, so winload's console may stay blank (re-950xl, Q5).
- **Exploit did not trigger:** bootmgr fails the loader, shows an error
  screen, then reboots or drops to firmware. Because this BCD has no normal
  boot entry, the phone will **not** boot Windows either way — this is an
  all-or-nothing test BCD (see Caveat 2).

## Writing it to the phone

Writing a modified EFIESP needs the tool's existing custom-flash path (the
same one Spec A unlock uses). On a **Spec A** phone that path already works,
so this tests the Baton Drop *mechanism* on real MSM8974 hardware even though
that phone did not need it. Getting a modified EFIESP onto a **locked Spec B**
phone is the separate bootstrap problem Baton Drop is meant to solve.

## Caveats and risks (every one from the static analysis; nothing tested)

1. **Cut-off `0x20000000` is INFERRED** for 2 GB MSM8974 (RAM base 0, OS
   memory from `0x0FF00000`; re-1520). Validate against the *target's* real
   memory map. `{bootmgr} avoidlowmemory` applies to **every** boot. **Probe
   first:** flash an EFIESP whose only change is `{bootmgr}
   avoidlowmemory=0x20000000` and confirm the phone still boots normally
   before trying the full set. Too low → not enough memory below the cut for
   winload; too high → nothing boots at all.
2. **This BCD replaces the phone's** — no normal-boot fallback. Dedicated,
   brick-tolerant phone only (the 3× Lumia 930 are ideal). Recovery =
   reflash the original EFIESP over USB. re-1520 found flash mode over USB
   appears independent of the EFIESP/BCD, **but confirm that on the actual
   phone before the first destructive flash** — it is the only safety net.
   A safer BCD that keeps normal boot (test on a hardware-key action) is the
   planned v2 and needs the target phone's own BCD/firmware.
3. **set B drops 15 of 32 boot-start drivers.** re-950xl verified those 15
   have `ErrorControl != 3`, so winload ignores them when missing; the 17
   fatal (`ErrorControl == 3`) drivers and the 4 they import are kept. That
   the boot still reaches the payload with these 15 absent is INFERRED.
4. **Blank screen** (Caveat under "Reading the result"): no fonts in the VHD.
5. winload can write the UEFI variables `Kernel_USN` / `Kernel_CopyOfUSN`
   before the payload, but only if one already exists or BCD `0x26000022` is
   set — this BCD does not set it (re-950xl, Q5).
6. EMS/serial elements (`0x16000020`, `0x260000b0`) are left in the BCD;
   harmless on a phone with no serial port.
7. The phone's `RevocationList` UEFI variable was not read; it could in
   principle revoke the PoC's winload (re-1520, not checked).

## Provenance and verification

- Built from the public PoC **Wack0/batondrop_armv7** (MSM8960 Dell XPS 10).
  `boot.efi`, `stage2.dll` and the signed `winload.efi`/`hal.dll`/
  `mcupdate.dll` inside the VHD are the PoC's, unchanged.
- **VHD** (`research/vhd-build/`): bd-recipe's verified trim+compact pipeline,
  set-B keep-list (37 files, 14,551,178 B — matches re-950xl's independent
  count). Every build self-verifies: decrypt the output, byte-compare all 37
  kept files, confirm the 628 dropped files are gone, disk signature
  unchanged.
- **BCD**: the PoC BCD with two bytes changed (`0xA0000000` → `0x20000000`
  on `{bootmgr}` avoidlowmemory and the loader's truncatememory). Verified by
  diffing the full parser dump: only those two element values differ.
- Static analysis behind each choice: `research/bootmgr-accept/notes.md`
  (1520 bootmgr), `research/winload-rt/notes.md` (PoC winload),
  `research/vhd-small/notes.md` (VHD technique).
