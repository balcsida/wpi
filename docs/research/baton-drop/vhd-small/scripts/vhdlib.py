#!/usr/bin/env python3
"""Minimal VHD (classic, not VHDX) fixed/dynamic reader+writer. Pure stdlib.
Spec: "Virtual Hard Disk Image Format Specification" (Microsoft, 2006).
"""
import struct, time, uuid, hashlib

SECTOR = 512
FOOTER_LEN = 512
BLOCK_SIZE = 2 * 1024 * 1024  # 2 MiB, the standard default block size

EPOCH_2000 = 946684800  # seconds from unix epoch to 2000-01-01


def footer_checksum(foot: bytes) -> int:
    assert len(foot) == FOOTER_LEN
    s = 0
    for i, b in enumerate(foot):
        if 64 <= i < 68:  # checksum field itself excluded
            continue
        s = (s + b) & 0xFFFFFFFF
    return (~s) & 0xFFFFFFFF


def parse_footer(foot: bytes) -> dict:
    assert foot[0:8] == b"conectix", foot[0:8]
    d = {}
    d["features"], d["ffver"] = struct.unpack_from(">II", foot, 8)
    d["data_offset"] = struct.unpack_from(">Q", foot, 16)[0]
    d["timestamp"] = struct.unpack_from(">I", foot, 24)[0]
    d["creator_app"] = foot[28:32]
    d["creator_ver"] = struct.unpack_from(">I", foot, 32)[0]
    d["creator_hostos"] = foot[36:40]
    d["original_size"] = struct.unpack_from(">Q", foot, 40)[0]
    d["current_size"] = struct.unpack_from(">Q", foot, 48)[0]
    d["geometry"] = foot[56:60]
    d["disk_type"] = struct.unpack_from(">I", foot, 60)[0]
    d["checksum"] = struct.unpack_from(">I", foot, 64)[0]
    d["unique_id"] = foot[68:84]
    d["saved_state"] = foot[84]
    calc = footer_checksum(foot)
    d["checksum_ok"] = (calc == d["checksum"])
    return d


def build_footer(original_size, current_size, disk_type, unique_id,
                  creator_app=b"wa32", creator_ver=0x00010000,
                  creator_hostos=b"Mac ", data_offset=0xFFFFFFFFFFFFFFFF,
                  timestamp=None, geometry=None):
    foot = bytearray(FOOTER_LEN)
    foot[0:8] = b"conectix"
    struct.pack_into(">II", foot, 8, 2, 0x00010000)  # features, file format version
    struct.pack_into(">Q", foot, 16, data_offset)
    struct.pack_into(">I", foot, 24, (timestamp if timestamp is not None
                                       else int(time.time()) - EPOCH_2000))
    foot[28:32] = creator_app
    struct.pack_into(">I", foot, 32, creator_ver)
    foot[36:40] = creator_hostos
    struct.pack_into(">Q", foot, 40, original_size)
    struct.pack_into(">Q", foot, 48, current_size)
    if geometry is None:
        geometry = chs_geometry(current_size // SECTOR)
    foot[56:60] = geometry
    struct.pack_into(">I", foot, 60, disk_type)
    foot[68:84] = unique_id.bytes if isinstance(unique_id, uuid.UUID) else unique_id
    foot[84] = 0
    struct.pack_into(">I", foot, 64, footer_checksum(bytes(foot)))
    return bytes(foot)


def chs_geometry(total_sectors):
    # Standard VHD CHS approximation algorithm from the spec.
    if total_sectors > 65535 * 16 * 255:
        total_sectors = 65535 * 16 * 255
    if total_sectors >= 65535 * 16 * 63:
        spt, hpc = 255, 16
    else:
        spt = 17
        cth = total_sectors // spt
        hpc = (cth + 1023) // 1024
        if hpc < 4:
            hpc = 4
        if cth >= (hpc * 1024) or hpc > 16:
            spt, hpc = 31, 16
            cth = total_sectors // spt
        if cth >= (hpc * 1024):
            spt, hpc = 63, 16
            cth = total_sectors // spt
    cyl = total_sectors // (spt * hpc)
    return struct.pack(">HBB", cyl & 0xFFFF, hpc & 0xFF, spt & 0xFF)


def read_fixed(path):
    """Read a fixed VHD, return (data_without_footer, footer_dict, raw_footer)."""
    with open(path, "rb") as f:
        raw = f.read()
    foot = raw[-FOOTER_LEN:]
    info = parse_footer(foot)
    assert info["disk_type"] == 2, f"not a fixed VHD (type={info['disk_type']})"
    data = raw[:-FOOTER_LEN]
    assert len(data) == info["current_size"], (len(data), info["current_size"])
    return data, info, foot


def write_dynamic(path, data: bytes, orig_footer_info: dict, block_size=BLOCK_SIZE,
                   unique_id=None):
    """Write `data` (the full virtual disk contents) out as a dynamic VHD,
    dropping any block that is entirely zero. Lossless for every other block.
    """
    size = len(data)
    n_blocks = (size + block_size - 1) // block_size
    if unique_id is None:
        unique_id = uuid.uuid4()

    footer = build_footer(
        original_size=orig_footer_info["original_size"],
        current_size=size,
        disk_type=3,
        unique_id=unique_id,
        creator_app=orig_footer_info["creator_app"],
        creator_ver=orig_footer_info["creator_ver"],
        creator_hostos=orig_footer_info["creator_hostos"],
        data_offset=512,  # footer copy at front points to the dynamic header right after it
        timestamp=orig_footer_info["timestamp"],
        geometry=orig_footer_info["geometry"],
    )
    footer_copy = footer  # identical copy goes at front and back for a dynamic VHD

    # Dynamic Disk Header (1024 bytes), sits right after the front footer copy.
    header_offset = FOOTER_LEN
    bat_offset = header_offset + 1024

    sector_bitmap_bytes = ((block_size // SECTOR) + 7) // 8
    sector_bitmap_sectors = (sector_bitmap_bytes + SECTOR - 1) // SECTOR
    block_on_disk_size = sector_bitmap_sectors * SECTOR + block_size

    out = bytearray()
    out += footer_copy
    header = bytearray(1024)
    header[0:8] = b"cxsparse"
    struct.pack_into(">Q", header, 8, 0xFFFFFFFFFFFFFFFF)  # data offset (none)
    struct.pack_into(">Q", header, 16, bat_offset)
    struct.pack_into(">I", header, 24, 0x00010000)  # header version
    struct.pack_into(">I", header, 28, n_blocks)     # max table entries
    struct.pack_into(">I", header, 32, block_size)
    # bytes 36:40 checksum, 40:56 parent unique id (zero), 56:60 parent timestamp,
    # 60:64 reserved, 64:576 parent unicode name, 576:1024 locator entries -- all zero/unused
    hcs = 0
    for i, b in enumerate(header):
        if 36 <= i < 40:
            continue
        hcs = (hcs + b) & 0xFFFFFFFF
    struct.pack_into(">I", header, 36, (~hcs) & 0xFFFFFFFF)
    out += header

    bat = bytearray(n_blocks * 4)
    struct.pack_into(f">{n_blocks}I", bat, 0, *([0xFFFFFFFF] * n_blocks))

    bat_len_sectors = (len(bat) + SECTOR - 1) // SECTOR
    data_start = bat_offset + bat_len_sectors * SECTOR
    # pad out to data_start
    pad = data_start - (len(out))
    out += bytes(SECTOR) * bat_len_sectors  # placeholder, filled after we know BAT; see below
    assert len(out) == data_start

    cur_sector = data_start // SECTOR
    block_chunks = []
    full_bitmap = bytes([0xFF]) * (block_size // SECTOR // 8) if (block_size // SECTOR) % 8 == 0 \
        else None
    for i in range(n_blocks):
        chunk = data[i * block_size:(i + 1) * block_size]
        if len(chunk) < block_size:
            chunk = chunk + bytes(block_size - len(chunk))
        if chunk == bytes(block_size):
            continue  # leave BAT entry as 0xFFFFFFFF (unused)
        struct.pack_into(">I", bat, i * 4, cur_sector)
        nbits = block_size // SECTOR
        bitmap = bytearray(sector_bitmap_sectors * SECTOR)
        for bi in range(nbits):
            bitmap[bi // 8] |= (0x80 >> (bi % 8))
        block_chunks.append(bytes(bitmap) + chunk)
        cur_sector += block_on_disk_size // SECTOR

    out[bat_offset - 0:bat_offset - 0]  # no-op, keep lints quiet
    out2 = bytearray(out[:bat_offset])
    out2 += bat
    out2 += bytes(bat_len_sectors * SECTOR - len(bat))
    for bc in block_chunks:
        out2 += bc
    out2 += footer_copy

    with open(path, "wb") as f:
        f.write(out2)
    return {
        "n_blocks": n_blocks,
        "blocks_written": len(block_chunks),
        "block_size": block_size,
        "file_size": len(out2),
    }


def read_dynamic(path):
    """Independent reader: walks the BAT and reconstructs the full virtual disk."""
    with open(path, "rb") as f:
        raw = f.read()
    foot = raw[-FOOTER_LEN:]
    info = parse_footer(foot)
    assert info["disk_type"] == 3, f"not a dynamic VHD (type={info['disk_type']})"
    front_foot = raw[0:FOOTER_LEN]
    assert front_foot == foot, "front/back footer copies differ"
    header = raw[512:512 + 1024]
    assert header[0:8] == b"cxsparse"
    table_offset = struct.unpack_from(">Q", header, 16)[0]
    max_entries = struct.unpack_from(">I", header, 28)[0]
    block_size = struct.unpack_from(">I", header, 32)[0]
    size = info["current_size"]
    n_blocks = (size + block_size - 1) // block_size
    assert n_blocks <= max_entries

    sector_bitmap_bytes = ((block_size // SECTOR) + 7) // 8
    sector_bitmap_sectors = (sector_bitmap_bytes + SECTOR - 1) // SECTOR

    out = bytearray(size)
    bat = raw[table_offset:table_offset + max_entries * 4]
    for i in range(n_blocks):
        entry = struct.unpack_from(">I", bat, i * 4)[0]
        if entry == 0xFFFFFFFF:
            continue  # block absent -> zero, already the default
        block_off = entry * SECTOR + sector_bitmap_sectors * SECTOR
        chunk = raw[block_off:block_off + block_size]
        start = i * block_size
        end = min(start + block_size, size)
        out[start:end] = chunk[:end - start]
    return bytes(out), info
