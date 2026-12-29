#!/usr/bin/env python3
"""Set B keep-list for the Baton Drop payload trim (authoritative source:
re-950xl's winload.efi analysis, research/winload-rt/notes.md).

Set B = the 17 "core" files winload loads before the payload call, PLUS the
17 Start=0 drivers whose ErrorControl is 3 (fatal if missing) and the 4
extra files those drivers import. The other 15 Start=0 drivers have
ErrorControl != 3, so a missing file is tolerated (c000000f ignored); they
are left out. This keeps the SYSTEM hive exactly as shipped -- no hive edit
-- which set A would have required (and which was only INFERRED to work).

Matching is by basename (case-insensitive): the exact on-disk directory of
some kernel-import hosts was not recorded, and a basename set plus the
byte-total assertion in the build is more robust than guessed paths. The
build asserts the match is exactly 37 files / 14,551,178 bytes, which is
re-950xl's independently-counted figure for set B; any collision or miss
changes that number and fails loudly.
"""
import os

# 17 core files (re-950xl set A).
CORE = {
    'winload.efi', 'system', 'ntoskrnl.exe', 'hal.dll', 'mcupdate.dll',
    'kd.dll', 'apisetschema.dll', 'pshed.dll', 'bootvid.dll', 'ci.dll',
    'msrpc.sys', 'werkernel.sys', 'tm.sys', 'clfs.sys',
    'c_1252.nls', 'c_437.nls', 'l_intl.nls',
}
# 16 ErrorControl=3 boot drivers (clfs.sys already in CORE) + 4 imports.
EC3_DRIVERS = {
    'volsnap.sys', 'ksecdd.sys', 'acpiex.sys', 'partmgr.sys', 'pci.sys',
    'pdc.sys', 'vdrvroot.sys', 'acpi.sys', 'cng.sys', 'ksecpkg.sys',
    'fltmgr.sys', 'ndis.sys', 'fvevol.sys', 'mountmgr.sys', 'volmgr.sys',
    'volmgrx.sys',
}
DRIVER_IMPORTS = {'wmilib.sys', 'wpprecorder.sys', 'wdfldr.sys', 'netio.sys'}

SETB = {n.lower() for n in (CORE | EC3_DRIVERS | DRIVER_IMPORTS)}
assert len(SETB) == 37, f"expected 37 basenames, built {len(SETB)}"


def keep(path):
    return os.path.basename(path.replace('\\', '/')).lower() in SETB
