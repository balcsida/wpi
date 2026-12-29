#!/usr/bin/env python3
"""Provisional keep-list (team lead's wording) for the ARM payload.vhd trim.
Deviations from the literal wording are called out where made; see notes.md.
"""

BASE = [
    r"Windows\system32\Boot\winload.efi",
    r"Windows\system32\Boot\en-US\winload.efi.mui",
    r"Windows\system32\config\SYSTEM",
    r"Windows\system32\ntoskrnl.exe",
    r"Windows\system32\hal.dll",
    r"Windows\system32\kdcom.dll",
    r"Windows\system32\PSHED.dll",
    r"Windows\system32\mcupdate.dll",
    r"Windows\system32\BOOTVID.dll",
    # Explicit direct imports of ntoskrnl.exe / hal.dll that are real files
    # rather than API-set contract names (ext-ms-win-*, which have no backing
    # file and are resolved by the API-set redirector, not by name on disk):
    r"Windows\system32\CI.dll",
    r"Windows\system32\msrpc.sys",
    # Needed to resolve the ext-ms-win-* API-set imports above at boot time:
    r"Windows\system32\apisetschema.dll",
]

# Boot-start (Start=0) drivers, from research/recipe/notes.md's
# boot_drivers.py output for this image.
BOOT_DRIVERS = [
    'acpi.sys', 'acpiex.sys', 'cdrom.sys', 'clfs.sys', 'cng.sys', 'disk.sys',
    'EhStorClass.sys', 'EhStorTcgDrv.sys', 'fbwf.sys', 'fileinfo.sys',
    'fltMgr.sys', 'fs_rec.sys', 'fvevol.sys', 'ksecdd.sys', 'ksecpkg.sys',
    'mountmgr.sys', 'mup.sys', 'ndis.sys', 'partmgr.sys', 'pci.sys', 'pcw.sys',
    'pdc.sys', 'ramdisk.sys', 'sacdrv.sys', 'tcpip.sys', 'tpm.sys',
    'vdrvroot.sys', 'volmgr.sys', 'volmgrx.sys', 'volsnap.sys', 'Wdf01000.sys',
    'wimfsf.sys',
]


def normalize(p):
    return p.replace('\\', '/').lower().lstrip('/')


EXPLICIT = {normalize(p) for p in BASE}
EXPLICIT |= {normalize('Windows\\system32\\Drivers\\' + d) for d in BOOT_DRIVERS}


def keep(path):
    """path: forward-slash path as produced by fat32edit.Fat32.walk(), no leading slash."""
    p = normalize(path)
    if p in EXPLICIT:
        return True
    if p.endswith('.nls'):
        return True
    if p.startswith('windows/fonts/'):
        return True
    return False
