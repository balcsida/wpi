#!/usr/bin/env python3
"""Task 2: delete every file not on the keep-list from the FVE-encrypted FAT32
volume inside research/recipe/arm/payload.vhd, re-encrypt with the same keys
and metadata, and write the result out as a dynamic VHD. Verifies by
decrypting the output again and byte-comparing every kept file against the
pristine decryption.
Usage: python3 -I trim_build.py <in-fixed.vhd> <out-dynamic.vhd>
"""
import sys, os, struct
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vhdlib, fvecrypt, fat32edit, keeplist

src, dst = sys.argv[1], sys.argv[2]
P = 0x10000  # byte offset of the MBR partition holding the BitLocker volume

data, info, foot = vhdlib.read_fixed(src)
vol = fvecrypt.FveVolume(data, P)
print(f"source: {src}  volume size={vol.size}  method={vol.method:#x}")

orig_plain = vol.decrypt_all()
fs = fat32edit.Fat32(bytearray(orig_plain))
all_files = [e for e in fs.walk() if not e['is_dir']]
kept = [e for e in all_files if keeplist.keep(e['path'])]
dropped = [e for e in all_files if not keeplist.keep(e['path'])]
print(f"files: {len(all_files)} total, {len(kept)} kept, {len(dropped)} dropped")
print(f"kept bytes: {sum(e['size'] for e in kept)}  dropped bytes: {sum(e['size'] for e in dropped)}")

# Which clusters must survive: the root dir, every ancestor directory of a
# kept file (so the tree stays walkable), and the kept files' own chains.
necessary_dirs = set()
for e in kept:
    parts = e['path'].split('/')
    for i in range(1, len(parts)):
        necessary_dirs.add('/'.join(parts[:i]))
keep_clusters = set(fs.cluster_chain(fs.root_cluster))
dir_entries = {e['path']: e for e in fs.walk() if e['is_dir']}
for p in necessary_dirs:
    e = dir_entries.get(p)
    if e:
        keep_clusters.update(fs.cluster_chain(e['first_cluster']))
for e in kept:
    keep_clusters.update(fs.cluster_chain(e['first_cluster']))

edited = bytearray(orig_plain)
fs2 = fat32edit.Fat32(edited)
# re-walk against the mutable copy so dirent/FAT addresses line up, then delete
# every dropped file AND every directory we are not keeping (e.g. "System
# Volume Information", "$RECYCLE.BIN", "inf", "apppatch", the unwanted Boot
# subfolders). Directories must be deleted too, not just left alone: the
# compaction below reuses low cluster numbers for everything it relocates,
# and an un-deleted directory entry elsewhere on the volume can already
# happen to occupy one of those same low cluster numbers, which would make
# two live directory entries alias the same cluster.
to_delete = [x for x in fs2.walk()
             if (not x['is_dir'] and not keeplist.keep(x['path']))
             or (x['is_dir'] and x['path'] not in necessary_dirs)]
for e in to_delete:
    fs2.delete(e)

# The kept files and the directories needed to reach them are scattered all
# over the 125 MiB volume (that's how the stock image was laid out), so just
# freeing/zeroing dropped files' own clusters leaves kept data touching
# almost every 2 MiB block -- a dynamic VHD can then drop almost nothing.
# Compact: capture every surviving directory's content (after the 0xE5
# deletions above) and every kept file's bytes, wipe the whole FAT + data
# region, then repack them into contiguous low cluster numbers starting
# right after the root, patching each parent's directory entries to the new
# locations as we go. This changes only the FAT table and data region
# contents -- the partition table, VBR/BPB and FVE metadata are untouched.


def parent_of(path):
    parts = path.split('/')
    return '/'.join(parts[:-1])


root_chain = fs.cluster_chain(fs.root_cluster)
dir_buf = {}


def chain_bytes(chain):
    out = bytearray()
    for cl in chain:
        a = fs2.cluster_addr(cl)
        out += edited[a:a + fs2.cluster_size]
    return out


def addr_to_chain_offset(chain, addr):
    for i, cl in enumerate(chain):
        a = fs2.cluster_addr(cl)
        if a <= addr < a + fs2.cluster_size:
            return i * fs2.cluster_size + (addr - a)
    raise ValueError(f'address {addr:#x} not within its directory\'s cluster chain')


dir_buf[''] = chain_bytes(root_chain)
for p in necessary_dirs:
    e = dir_entries[p]
    dir_buf[p] = chain_bytes(fs.cluster_chain(e['first_cluster']))

file_bytes = {e['path']: fs2.read_file(e) for e in kept}

# Wipe the whole data region and the whole FAT (both copies), keeping the two
# reserved entries (media descriptor / EOC marker) that FAT32 requires.
fat0 = bytes(edited[fs2.fat_off:fs2.fat_off + 8])
for copy in range(fs2.nfats):
    off = fs2.fat_off + copy * fs2.spf * fs2.bps
    edited[off:off + fs2.spf * fs2.bps] = bytes(fs2.spf * fs2.bps)
    edited[off:off + 8] = fat0
edited[fs2.data_off:] = bytes(len(edited) - fs2.data_off)

# Phase 1: assign contiguous new cluster chains.
next_cluster = 2
new_chain = {}


def alloc(n):
    global next_cluster
    c = list(range(next_cluster, next_cluster + n))
    next_cluster += n
    return c


new_chain[''] = alloc(len(root_chain))
for p in sorted(necessary_dirs, key=lambda x: x.count('/')):
    new_chain[p] = alloc(len(fs.cluster_chain(dir_entries[p]['first_cluster'])))
for e in kept:
    n = max(1, (len(file_bytes[e['path']]) + fs2.cluster_size - 1) // fs2.cluster_size)
    new_chain[e['path']] = alloc(n)
print(f"compaction: {next_cluster - 2} clusters needed for root+{len(necessary_dirs)} dirs+{len(kept)} files "
      f"({(next_cluster - 2) * fs2.cluster_size} bytes)")

# Phase 2: patch each parent's buffered directory content to point children
# at their new first cluster, before any of it is written back to disk.


def patch_cluster_field(buf, off, cluster):
    struct.pack_into('<H', buf, off + 20, (cluster >> 16) & 0xFFFF)
    struct.pack_into('<H', buf, off + 26, cluster & 0xFFFF)


for p in necessary_dirs:
    e = dir_entries[p]
    parent = parent_of(p)
    old_chain = fs.cluster_chain(dir_entries[parent_of(p)]['first_cluster']) if parent else root_chain
    off = addr_to_chain_offset(old_chain, e['dirent_addr'])
    patch_cluster_field(dir_buf[parent], off, new_chain[p][0])
for e in kept:
    parent = parent_of(e['path'])
    old_chain = fs.cluster_chain(dir_entries[parent]['first_cluster']) if parent else root_chain
    off = addr_to_chain_offset(old_chain, e['dirent_addr'])
    patch_cluster_field(dir_buf[parent], off, new_chain[e['path']][0])

# Phase 3: write FAT chains and cluster content for every relocated item.


def write_chain(chain, content):
    for i, cl in enumerate(chain):
        nxt = chain[i + 1] if i + 1 < len(chain) else 0x0FFFFFFF
        for copy in range(fs2.nfats):
            struct.pack_into('<I', edited, fs2.fat_off + copy * fs2.spf * fs2.bps + cl * 4, nxt & 0x0FFFFFFF)
        a = fs2.cluster_addr(cl)
        chunk = content[i * fs2.cluster_size:(i + 1) * fs2.cluster_size]
        chunk = chunk + bytes(fs2.cluster_size - len(chunk))
        edited[a:a + fs2.cluster_size] = chunk


write_chain(new_chain[''], bytes(dir_buf['']))
for p in necessary_dirs:
    write_chain(new_chain[p], bytes(dir_buf[p]))
for e in kept:
    write_chain(new_chain[e['path']], file_bytes[e['path']])

print(f"data region after compaction occupies clusters 2..{next_cluster - 1} "
      f"of {(len(edited) - fs2.data_off) // fs2.cluster_size + 2} total; "
      f"everything after cluster {next_cluster - 1} is zero.")

print("re-encrypting changed sectors...")
new_ciphertext_region = vol.encrypt_patch(bytes(edited), orig_plain)

full = bytearray(data)
full[P:P + len(new_ciphertext_region)] = new_ciphertext_region
block_size = int(sys.argv[3]) if len(sys.argv) > 3 else vhdlib.BLOCK_SIZE
print(f"writing dynamic VHD: {dst}  (block size={block_size})")
stats = vhdlib.write_dynamic(dst, bytes(full), info, block_size=block_size)
print(f"  virtual size={len(full)} file size={stats['file_size']} "
      f"blocks={stats['blocks_written']}/{stats['n_blocks']}")
print(f"  shrink vs fixed original: {len(data)} -> {stats['file_size']} bytes "
      f"({100*stats['file_size']/len(data):.1f}%)")

print("verifying: re-read the dynamic VHD, decrypt it, and compare kept files byte-for-byte...")
roundtrip_full, rinfo = vhdlib.read_dynamic(dst)
assert roundtrip_full[:P] == data[:P], "pre-partition bytes (MBR) changed"
vol_check = fvecrypt.FveVolume(roundtrip_full, P)
plain_check = vol_check.decrypt_all()
fs_check = fat32edit.Fat32(bytearray(plain_check))
files_check = {e['path']: e for e in fs_check.walk() if not e['is_dir']}

ok = True
for e in kept:
    c = files_check.get(e['path'])
    if c is None:
        print(f"  MISSING after round trip: {e['path']}"); ok = False; continue
    a = fs.read_file(e)
    b = fs_check.read_file(c)
    if a != b:
        print(f"  CONTENT MISMATCH: {e['path']} ({len(a)} vs {len(b)} bytes)"); ok = False
for e in dropped:
    if e['path'] in files_check:
        print(f"  STILL PRESENT (should be deleted): {e['path']}"); ok = False

print(f"disk signature preserved: {full[0x1B8:0x1BC].hex()} == {data[0x1B8:0x1BC].hex()} "
      f"-> {full[0x1B8:0x1BC] == data[0x1B8:0x1BC]}")

if ok:
    print(f"VERIFIED: all {len(kept)} kept files round-trip byte-identical; "
          f"all {len(dropped)} dropped files are gone from the directory listing.")
else:
    sys.exit(1)
