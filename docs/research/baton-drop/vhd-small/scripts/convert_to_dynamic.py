#!/usr/bin/env python3
"""Task 1: fixed VHD -> dynamic VHD, lossless, dropping all-zero blocks.
Usage: python3 -I convert_to_dynamic.py <in.vhd> <out.vhd>
"""
import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vhdlib

src, dst = sys.argv[1], sys.argv[2]
data, info, foot = vhdlib.read_fixed(src)
print(f"source: {src}")
print(f"  size={len(data)} checksum_ok={info['checksum_ok']} disk_type={info['disk_type']}")

stats = vhdlib.write_dynamic(dst, data, info)
print(f"dynamic written: {dst}")
print(f"  virtual size={len(data)} file size={stats['file_size']} "
      f"blocks={stats['blocks_written']}/{stats['n_blocks']} "
      f"(block size={stats['block_size']})")
print(f"  shrink: {len(data)} -> {stats['file_size']} bytes "
      f"({100*stats['file_size']/len(data):.1f}% of original)")

print("verifying by independent dynamic-VHD reader against the original fixed image...")
roundtrip, rinfo = vhdlib.read_dynamic(dst)
assert rinfo['current_size'] == len(data)
if roundtrip == data:
    print("VERIFIED: every virtual sector of the dynamic VHD matches the fixed VHD exactly.")
else:
    bad = sum(1 for a, b in zip(roundtrip, data) if a != b)
    print(f"MISMATCH: {bad} differing bytes out of {len(data)}")
    sys.exit(1)
