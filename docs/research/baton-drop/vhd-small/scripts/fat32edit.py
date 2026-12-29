#!/usr/bin/env python3
"""Minimal read + targeted-delete editor for a FAT32 volume image held
entirely in memory (a bytearray). Enough to: list every file with its path,
and delete a file (mark its directory entry(s) free, free its FAT cluster
chain, zero its data clusters) without needing a general-purpose writer.
"""
import struct

FAT32_EOC_MIN = 0x0FFFFFF8


class Fat32(object):
    def __init__(self, img: bytearray):
        self.img = img
        bps = struct.unpack_from('<H', img, 11)[0]
        spc = img[13]
        rsvd = struct.unpack_from('<H', img, 14)[0]
        nfats = img[16]
        spf32 = struct.unpack_from('<I', img, 36)[0]
        root_cluster = struct.unpack_from('<I', img, 44)[0]
        assert bps == 512, bps
        self.bps, self.spc, self.rsvd, self.nfats, self.spf = bps, spc, rsvd, nfats, spf32
        self.fat_off = rsvd * bps
        self.data_off = self.fat_off + nfats * spf32 * bps
        self.cluster_size = spc * bps
        self.root_cluster = root_cluster

    def cluster_addr(self, n):
        return self.data_off + (n - 2) * self.cluster_size

    def fat_get(self, n):
        return struct.unpack_from('<I', self.img, self.fat_off + n * 4)[0] & 0x0FFFFFFF

    def fat_set_free(self, n):
        for copy in range(self.nfats):
            off = self.fat_off + copy * self.spf * self.bps + n * 4
            struct.pack_into('<I', self.img, off, 0)

    def cluster_chain(self, start):
        chain = []
        n = start
        seen = set()
        while n >= 2 and n < FAT32_EOC_MIN and n not in seen:
            seen.add(n)
            chain.append(n)
            n = self.fat_get(n)
        return chain

    def _dir_sectors_of_cluster(self, cl):
        base = self.cluster_addr(cl)
        for i in range(self.spc):
            yield base + i * self.bps

    def walk(self, start_cluster=None, prefix=''):
        """Yield dicts for every non-deleted, non-'.'/'..' entry, recursing
        into subdirectories. Each dict: path, is_dir, first_cluster, size,
        dirent_addr (absolute byte offset of the short-name entry's first byte),
        lfn_addrs (list of absolute byte offsets of its LFN entries' first bytes).
        """
        cl = self.root_cluster if start_cluster is None else start_cluster
        pending_lfn = []  # list of (addr, order, name_chars) in on-disk order
        for cluster in self.cluster_chain(cl):
            for sec in self._dir_sectors_of_cluster(cluster):
                for i in range(self.bps // 32):
                    addr = sec + i * 32
                    e = self.img[addr:addr + 32]
                    first = e[0]
                    if first == 0x00:
                        pending_lfn = []
                        continue
                    attr = e[11]
                    if first == 0xE5:
                        pending_lfn = []
                        continue
                    if attr == 0x0F:  # LFN component
                        order = e[0]
                        chars = e[1:11] + e[14:26] + e[28:32]
                        name = chars.decode('utf-16le', 'replace').split('\x00')[0]
                        pending_lfn.append((addr, order, name))
                        continue
                    if attr & 0x08:  # volume label
                        pending_lfn = []
                        continue
                    name8 = e[0:8].decode('ascii', 'replace').rstrip()
                    ext = e[8:11].decode('ascii', 'replace').rstrip()
                    short = (name8 + '.' + ext) if ext else name8
                    if pending_lfn:
                        pending_lfn.sort(key=lambda t: t[1] & 0x3F)
                        longname = ''.join(t[2] for t in pending_lfn)
                        name = longname
                        lfn_addrs = [t[0] for t in pending_lfn]
                    else:
                        name = short
                        lfn_addrs = []
                    pending_lfn = []
                    if name in ('.', '..'):
                        continue
                    first_cluster = (struct.unpack_from('<H', e, 20)[0] << 16) | struct.unpack_from('<H', e, 26)[0]
                    size = struct.unpack_from('<I', e, 28)[0]
                    is_dir = bool(attr & 0x10)
                    path = prefix + '/' + name if prefix else name
                    entry = dict(path=path, is_dir=is_dir, first_cluster=first_cluster,
                                 size=size, dirent_addr=addr, lfn_addrs=lfn_addrs)
                    yield entry
                    if is_dir and first_cluster >= 2:
                        yield from self.walk(first_cluster, path)

    def read_file(self, entry):
        if entry['first_cluster'] < 2 or entry['size'] == 0:
            return b''
        out = bytearray()
        for cl in self.cluster_chain(entry['first_cluster']):
            a = self.cluster_addr(cl)
            out += self.img[a:a + self.cluster_size]
        return bytes(out[:entry['size']])

    def delete(self, entry):
        """Mark directory entries free, free the FAT chain, zero the data."""
        for addr in entry['lfn_addrs'] + [entry['dirent_addr']]:
            self.img[addr] = 0xE5
        if entry['first_cluster'] >= 2:
            chain = self.cluster_chain(entry['first_cluster'])
            for cl in chain:
                a = self.cluster_addr(cl)
                self.img[a:a + self.cluster_size] = bytes(self.cluster_size)
                self.fat_set_free(cl)
