# Shrinking the Baton Drop ARM PoC's payload.vhd

Everything below was done by static inspection and offline recomputation of
`research/recipe/arm/payload.vhd` only. Nothing was run, mounted, or copied
onto a device. Scripts are in `scripts/`; every script that writes an
artifact also re-reads and verifies it in the same run.

## Layout

- `scripts/vhdlib.py` — classic (non-VHDX) VHD fixed/dynamic reader+writer,
  pure stdlib, written from the public VHD footer/sparse-header spec.
- `scripts/fvecrypt.py` — BitLocker clear-key decrypt (ported from and
  checked byte-for-byte against `research/recipe/scripts/decrypt.py`'s
  output) plus the new inverse: `encrypt_patch`, which re-encrypts only what
  changed.
- `scripts/fat32edit.py` — minimal FAT32 directory walker + "delete one
  entry" (free its FAT chain, zero its data, mark the dirent 0xE5).
- `scripts/keeplist.py` — the provisional keep-list from the brief.
- `scripts/convert_to_dynamic.py` — Task 1.
- `scripts/trim_build.py` — Task 2 (the keep-list filter, directory/file
  compaction, re-encryption, and the dynamic VHD write, all in one script;
  takes an optional 4th argument to pick the VHD block size).

## Task 1 — fixed → dynamic, lossless

`python3 -I scripts/convert_to_dynamic.py research/recipe/arm/payload.vhd dynamic/payload.dynamic.vhd`

- 134,217,728 → 127,960,064 bytes (95.3%). Only 3 of 64 2 MiB blocks were
  already all-zero in the untouched image; BitLocker had encrypted almost
  the entire volume at creation time (free space is `AES-CBC(key, iv, 0)`,
  not zero), so simple zero-block dropping barely helps before trimming.
- **Verified**: an independent reader (`vhdlib.read_dynamic`, written
  separately from the writer) reconstructs the dynamic VHD and compares it
  byte-for-byte against the original fixed VHD's full 134,217,728-byte
  content. Exact match.

## Task 2 — trim to the keep-list, re-encrypt, compact, dynamic VHD

`python3 -I scripts/trim_build.py research/recipe/arm/payload.vhd trimmed/payload.trimmed.vhd [block_size]`

Of 665 files inside the BitLocker FAT32 volume, the provisional keep-list
(see `keeplist.py`; deviations from the brief's literal wording are called
out there — `CI.dll`, `msrpc.sys` and `apisetschema.dll` were added since
`ntoskrnl.exe`/`hal.dll` import them, and `ext-ms-win-*` names in those
imports are API-set contract names with no backing file) matches 158 files,
26,686,008 bytes.

**What the naive version does, and why it isn't enough on its own:**
deleting the other 507 files (zeroing their own clusters, freeing their FAT
entries) only got the dynamic VHD to 93.8% of the original. Two separate
problems, found by actually measuring instead of assuming:

1. The kept files and the directories needed to reach them (`Windows`,
   `Windows\system32`, `...\Boot`, `...\Boot\en-US`, `...\config`,
   `...\Drivers`, `Windows\fonts`) are scattered across the whole 125 MiB
   volume as the stock image was laid out — e.g. `Drivers` sits near the
   8 MiB mark, `Windows` itself near 69 MiB, `config` near 102 MiB. With a
   1 KiB FAT cluster, every one of the volume's 2 MiB VHD blocks ends up
   touching at least one surviving directory or file, so none of them can
   ever go fully zero no matter how small the block size.
2. Freeing a cluster's FAT entry and zeroing its plaintext is not enough to
   shrink the ciphertext: a large majority of this volume's "free" clusters
   already hold **non-zero** ciphertext in the pristine image, because
   BitLocker encrypted essentially the entire volume at creation time
   (`AES-CBC(key, iv, 0x00…) ≠ 0x00…`). My first `encrypt_patch` only
   re-encrypted a sector when its plaintext *changed*; a cluster that was
   already logically free (plaintext zero before and after) was left with
   its original, legitimately non-zero ciphertext untouched, so it could
   never collapse to a zero VHD block either.

**The fix, now in `trim_build.py`:**

1. Delete every file *and every directory* not needed to reach a kept file
   (not just files — an un-deleted, un-relocated directory like `System
   Volume Information` or `$RECYCLE.BIN` can otherwise collide with a newly
   assigned low cluster number during compaction; found this the hard way
   when relocating `Windows` onto cluster 3 silently aliased the still-live
   `System Volume Information` entry, which already happened to sit at
   cluster 3, and the final walk crashed on the resulting garbage).
2. **Compact**: capture every surviving directory's content (post-deletion)
   and every kept file's bytes, wipe the whole FAT + data region, then
   repack everything into contiguous low cluster numbers starting right
   after the root, patching each parent directory's entries to the new
   locations as it goes. Only the FAT table and data region change — the
   MBR, VBR/BPB and FVE metadata blocks are untouched.
3. **Re-encrypt** (`FveVolume.encrypt_patch`): write literal zero ciphertext
   for *every* sector whose edited plaintext is zero (not only ones that
   changed), since that is this format's own on-disk convention for "unused"
   and is what our (and the original image's) decryption already treats as
   zero without even running AES. The three FVE metadata blocks and the
   `vh`/`vhsz` virtualized-boot-sector range are explicitly excluded from
   this rule — those physical bytes are the real FVE header data, not
   sector-mapped volume content, and must never be touched.
4. Write the result as a dynamic VHD.

**Result**, default 2 MiB VHD block size: 134,217,728 → 37,760,512 bytes
(28.1%). The remaining non-zero 2 MiB blocks are exactly the compacted
0–28 MiB "live" region plus 3 unavoidable isolated blocks at 34, 48 and
62 MiB — one per FVE metadata block. With a smaller (non-standard) VHD
block size the floor drops further since those 3 metadata blocks are each
only 64 KiB of real content inside a 2 MiB block:

| VHD block size | file size | % of original |
|---|---|---|
| 2 MiB (standard) | 37,760,512 | 28.1% |
| 256 KiB | 28,633,600 | 21.3% |
| 128 KiB | 28,033,536 | 20.9% |
| 64 KiB | 27,816,448 | 20.7% |

Both `trimmed/payload.trimmed.vhd` (2 MiB blocks) and
`trimmed/payload.trimmed.256k-block.vhd` (256 KiB blocks) are kept on disk.
Below 256 KiB, returns diminish fast — the floor is essentially the 158
kept files' own 26.7 MB plus directory/FAT overhead plus the 3×64 KiB
metadata blocks, around 27 MiB, which **no amount of zero-block dropping
can get under**. To actually reach the 22 MiB ESP's ~23.5 MiB free, the
keep-list itself needs to shrink (the smaller it gets below ~23 MiB of real
content, the more the block-size choice starts to matter again) — that's
the other teammate's job, not something this task can fix by compaction
alone.

**Verified** by `trim_build.py` itself, every run: decrypts the written
dynamic VHD back (independent reader + independent decrypt path), re-walks
the FAT32 volume, and confirms (a) all 158 kept files are present with
byte-for-byte identical content to the pristine decryption, (b) none of the
507 dropped files appear in the listing, (c) the MBR disk signature is
unchanged.

## Task 3 — what has to stay identical

Grepped the PoC sources (`research/armv7/src/*.c`) for any reference to VHD
internals (`vhd`, `fixed`, `dynamic`, `footer`, `cookie`, `disktype`) —
**no matches**. `mcupdate.c`/`stage2.c`/`boot.c` never touch VHD parsing at
all; they call `BlDeviceOpen`/`BlImgLoadPEImageEx` on the *boot device*
(the already-mounted BitLocker/VHD volume) to load `\boot.efi` and
`\stage2.dll`. VHD and BitLocker handling happens entirely inside
`bootmgr`/`winload`, which are closed-source and outside what this task can
inspect; whether their VHD code accepts a dynamic (not just fixed) VHD is
what the other teammate is checking, not something derivable from these
sources.

From the BCD dumps (`research/recipe/notes.md`) and this task's own work:

- **Disk signature** (`0xebd7a499`/`99a4d7eb` little-endian): embedded
  inside the `device`/`osdevice` element's partition structure, read from
  the VHD's MBR at byte offset 0x1B8. Every script here copies the MBR
  verbatim — it is never touched — so it stays identical automatically.
  A from-scratch rebuild would have to keep this exact value, or rewrite
  the BCD to match a new one.
- **Fixed vs. dynamic**: not encoded in the BCD at all. The VHD type is a
  property of the VHD file's own footer, read by the boot environment's VHD
  driver when it opens the file — the BCD only names the file path
  (`\payload.vhd`) and the partition it lives on.
- **Virtual size**: also not in the BCD. Neither task here changes the
  VHD's `current_size`/`original_size` fields or the FAT32 volume's total
  sector count — only the on-disk *file* size (how much of that virtual
  size is actually stored) shrinks. That is precisely why nothing else
  needs to change to match. A true shrink of the filesystem itself (not
  attempted here) would additionally require rewriting the MBR partition
  size, the VBR's total-sector field, and the FVE dataset's size/metadata
  offsets, since those are computed relative to the volume's own size.

## Not checked / assumed

- Whether the phone's (or any) boot-time VHD/BitLocker driver actually reads
  a *dynamic* VHD, as opposed to only fixed — flagged by the brief as
  something a teammate is checking separately; nothing here depends on an
  assumption either way for *correctness* of the file format, only for
  whether it will boot.
- Whether a VHD block size other than the standard 2 MiB is accepted by
  that same boot-time driver (needed to get below ~28 MiB). Also unverified
  — the VHD "Dynamic Disk Header" format allows any block size, but only
  2 MiB is common in the wild.
- The provisional keep-list itself: no attempt was made to actually test
  whether `winload.efi` boots with exactly these 158 files; that was out of
  scope here and is the other teammate's work.
