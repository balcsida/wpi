#!/usr/bin/env python3
"""BitLocker (FVE) clear-key volume decrypt/encrypt, sector granularity.
Mirrors research/recipe/scripts/decrypt.py exactly (read-only reference,
not modified); adds the inverse (re-encrypt) operation needed to write back
an edited plaintext image while keeping ciphertext identical wherever the
plaintext did not change.
"""
import struct, ctypes

cc = ctypes.CDLL('/usr/lib/libSystem.B.dylib')
SECTOR = 512


def aes(op, mode, key, data, iv=None):
    # op: 0=encrypt 1=decrypt ; mode: 0=CBC 2=ECB (CommonCrypto kCCOptionECBMode=2)
    out = ctypes.create_string_buffer(len(data))
    n = ctypes.c_size_t()
    r = cc.CCCrypt(op, 0, mode, key, ctypes.c_size_t(len(key)), iv,
                    data, ctypes.c_size_t(len(data)), out, ctypes.c_size_t(len(data)), ctypes.byref(n))
    assert r == 0
    return out.raw


def ccm_unwrap(key, blob):
    nonce, enc = blob[:12], blob[12:]
    ks = b''.join(aes(0, 2, key, b'\x02' + nonce + i.to_bytes(3, 'big')) for i in range((len(enc) + 15) // 16))
    p = bytes(a ^ b for a, b in zip(enc, ks))
    d = p[16:]
    assert struct.unpack_from('<H', d)[0] == len(d), 'bad key / corrupt blob'
    return d


def _entries(b, s, e):
    while s + 8 <= e:
        sz, et, vt, _ = struct.unpack_from('<4H', b, s)
        if sz < 8:
            break
        yield et, vt, b[s + 8:s + sz]
        s += sz


class FveVolume:
    """Parsed FVE metadata + derived FVEK for a clear-key volume at byte offset P
    inside file `f` (the whole disk/partition image, e.g. the fixed VHD minus footer)."""

    def __init__(self, f: bytes, P: int):
        self.f = f
        self.P = P
        v = f[P:]
        self.v = v
        o = struct.unpack_from('<Q', v, 176)[0]  # first metadata block
        self.meta_offsets = struct.unpack_from('<3Q', v, 176)
        h = v[o:o + 64]
        self.encsize = struct.unpack_from('<Q', h, 16)[0]
        ds_size = struct.unpack_from('<I', v, o + 64)[0]
        dh = struct.unpack_from('<I', v, o + 64 + 8)[0]
        ds = v[o + 64:o + 64 + ds_size]
        self.method = struct.unpack_from('<I', ds, 36)[0]
        assert self.method & 0xFFFF == 0x8002, f'unsupported encryption method {self.method:#x}'
        top = list(_entries(ds, dh, len(ds)))
        vmkd = [d for et, vt, d in top if vt == 8][0]
        nested = list(_entries(vmkd, 28, len(vmkd)))
        clear_keys = [d[4:] for _, vt, d in nested if vt == 1]
        assert clear_keys, 'no clear VMK key protector found; this volume is not clear-key'
        clear = clear_keys[0]
        ccm_blobs = [d for _, vt, d in nested if vt == 5]
        vmk = ccm_unwrap(clear, ccm_blobs[0])[12:]
        fvek_blob = [d for et, vt, d in top if et == 3][0]
        fvd = ccm_unwrap(vmk, fvek_blob)
        self.fvek = fvd[12:][:16]  # AES-128, no diffuser (method 0x8002)
        vh, vhsz = [struct.unpack_from('<2Q', d) for et, vt, d in top if vt == 0xF][0]
        self.vh, self.vhsz = vh, vhsz
        self.size = struct.unpack_from('<Q', v, o + 16)[0]  # full ciphertext region size

    def _sector_iv(self, phys_off):
        return aes(0, 2, self.fvek, phys_off.to_bytes(16, 'little'))

    def decrypt_sector(self, phys_off, ciphertext):
        return aes(1, 0, self.fvek, ciphertext, self._sector_iv(phys_off))

    def encrypt_sector(self, phys_off, plaintext):
        return aes(0, 0, self.fvek, plaintext, self._sector_iv(phys_off))

    def decrypt_all(self):
        """Return the full plaintext virtual-volume image (bytearray of self.size)."""
        v, vh, vhsz, size = self.v, self.vh, self.vhsz, self.size
        out = bytearray(size)
        for s in range(vhsz, size, SECTOR):
            if v[s:s + SECTOR] != bytes(SECTOR):
                out[s:s + SECTOR] = self.decrypt_sector(s, v[s:s + SECTOR])
        for i, s in enumerate(range(vh, vh + vhsz, SECTOR)):
            out[i * SECTOR:(i + 1) * SECTOR] = self.decrypt_sector(s, v[s:s + SECTOR])
        for off in self.meta_offsets:
            out[off:off + 0x10000] = bytes(0x10000)
        out[vh:vh + vhsz] = bytes(vhsz)  # volhdr's home address also holds no real file data
        return out

    def encrypt_patch(self, edited_plain: bytes, orig_plain: bytes) -> bytearray:
        """Return a full copy of the on-disk ciphertext (self.v, i.e. the bytes
        starting at P). Any sector whose edited plaintext is all-zero is written
        as literal zero ciphertext -- BitLocker already does this for untouched
        free space (AES-CBC of an all-zero sector is NOT normally all-zero
        ciphertext, yet a large fraction of this volume's "free" sectors already
        are: that's this format's own marker for "nothing here", which our
        decrypt_all() relies on too). We force it for every zero sector, not
        just ones that changed, because otherwise free space that was already
        zero in both the old and new plaintext is left with its *original*,
        genuinely non-zero ciphertext and never shrinks. Any other changed
        sector is re-encrypted normally. The metadata/virtualization ranges
        (meta_offsets, and physical [vh, vh+vhsz)) are real FVE header bytes,
        not sector-mapped file data -- decrypt_all() always shows zero plaintext
        there regardless of their real content, so they must never be touched."""
        assert len(edited_plain) == len(orig_plain) == self.size
        new_v = bytearray(self.v[:self.size])  # only need to cover the data region
        zero = bytes(SECTOR)
        excluded = [(self.vh, self.vh + self.vhsz)] + [(o, o + 0x10000) for o in self.meta_offsets]

        def is_excluded(s):
            return any(a <= s < b for a, b in excluded)

        for s in range(self.vhsz, self.size, SECTOR):
            if is_excluded(s):
                continue
            po = edited_plain[s:s + SECTOR]
            if po == zero:
                if new_v[s:s + SECTOR] != zero:
                    new_v[s:s + SECTOR] = zero
                continue
            bo = orig_plain[s:s + SECTOR]
            if po == bo:
                continue
            new_v[s:s + SECTOR] = self.encrypt_sector(s, po)
        # [0, vhsz) is the virtualized boot-sector region; we never edit file
        # content there, so it is always unchanged and left untouched above.
        return new_v
