# 1520 bootarm.efi vs. the PoC's winload.efi (static only)

File: fw/1520/files/efi/boot/bootarm.efi, image base 0x10000000.
Labels: V = VERIFIED in the bytes/code, I = INFERRED, N = NOT FOUND / not read. Nothing here was run on a phone.

## 1 Signature: accepted
- V winload.efi is intact: PE checksum OK, computed Authenticode SHA-256 533fa7b9...519b7db = digest in its signature.
- V chain: "Microsoft Windows" (EKUs CodeSigning, 1.3.6.1.4.1.311.10.3.6, 1.3.6.1.4.1.311.10.3.21) -> "Microsoft Windows Production PCA 2011" -> "Microsoft Root Certificate Authority 2010".
- V root table 0x10005138: entry 0 has id 6, that root's name and an RSA-4096 key. openssl: PCA verifies with this key, leaf verifies with the PCA. So KnownRoot 6 = Microsoft Root 2010.
- V match: root id stored @1001b874-1001b876, compared @10041222-1004122c; all signer EKUs required @10041232-10041298. Signer 0 (KnownRoot 6 + ...10.3.6) is a scenario 128 production signer.
- V expiry is not checked in this path (dates only for flight-signed certs @1001b52a-1001b580).
- V the string "WindowsPhone" is not in bootarm.efi, so WindowsPhone\Version is not enforced there.
- V Boot.stl (6 truncated hashes): neither winload's image hash nor its leaf/PCA TBS hash is in it.
- V dbx is only referenced by BlSecureBootParseSignedPolicy @10043d18.
- N hash-algorithm default with an active policy. N contents of the phone's UEFI variable RevocationList (can hold a newer list).

## 2 Device support
- V nesting partition -> virtual disk -> file -> boot device: BlpDeviceOpen 0x1002443c, VhdFileDeviceOpen 0x100289c0, FileDeviceOpen 0x100283d8, type 5 -> BlGetBootDevice @10024496.
- V boot device = device record in the input parameters (@1003cebc-1003cece). I it is the partition bootarm.efi was started from (EfiInitCreateInputParametersEx 0x1001c3d8 uses LoadedImage + DevicePath).
- V VHD types 2 fixed, 3 dynamic, 4 differencing (VhdiVerifyAndInitializeVhd 0x1002ce50). Unallocated dynamic blocks read as zeros (@1002d7b4-1002d7d0). A .vhdx parser is there too.
- V dynamic header checks 0x1002d190: "cxsparse", checksum, version 1, table offset >= 0x600, block size a power of two and multiple of 512, BAT large enough, BAT entries inside the file. Footer creator OS "Wi2k" or 0 (0x1002d31c).
- V FvebOpen 0x1001df84 opens device types 2 and 6; clear-key path FvebpGetKeyNoUI 0x100208a0 -> FveDatasetGetVmkSimple 0x100619f8. I the PoC's BitLocker metadata and FAT32 volume work (not traced in full).
- V PROBLEM: EFIESP is 32 MiB (FAT16) with 23.45 MiB free. payload.vhd is 128 MiB and about 117 MiB of it is non-zero, so converting to dynamic alone does not help.

## 3 Second policy copy: at or above avoidlowmemory
- V BlpPdSaveData 0x10042d04 passes no range, so the range is [PapMinimumPhysicalPage, 0xFFFFF] (@10050432-10050444). avoidlowmemory (1500000e) sets that minimum, rounded up to a page, ignored at >= 4 GiB (0x1004f30c).
- V the retries in MmPaAllocatePages 0x1004f89c reuse the same request. N MmMdFindSatisfyingRegion 0x1005353c not read.
- V re-init with flag 2 takes the short path (@1003c2ac-1003c2de) and skips InitializeLibrary, which holds the only code that empties list 0x100a3260 (@1003d06c-1003d074). So the first copy is still known.
- V BlSecureBootPackageActivePolicyForKernel 0x10044208 calls BlPdDestroyData first (@10044258): it unlinks and frees the first copy (@10042784). Old bytes are not wiped by BlPdDestroyData. I nothing finds them, because the descriptor is gone.
- V the second save happens once per bootmgr run (BlpSbdiStateFlags bit 2 @10042016-10042020).

## 4 Entry selection
- V order: key custom action (@10012604-10012636) -> bootsequence (@10012654-100126d8) -> BmpGetSelectedBootEntry 0x10012c64 (default, displayorder/menu).
- V type 0x10200003 is accepted in bootsequence and in custom sequences (0x10014588, both callers pass flags 0x20000000). Needs 0x11000001 and 0x12000002.
- V entry returns OK or "cancelled": next sequence entry, then default.
- V bootsequence/default entry FAILS (launched with r3=1 @100126a6): recoverysequence if 0x14000008 + 0x16000009 are set and bootmgr has no 0x16000053; else error screen. If the error stays, BmMain LEAVES the loop: it does NOT try the next entry. Then reboot (0x16000053) or return to the firmware (@100128f6-1001291e).
- V key custom action FAILS (launched with r3=0 @1001333e-10013344): no recovery, no error screen, and BmMain ignores the result (@10012636-1001263a) and goes on with the normal bootsequence.
- V a recovery sequence also launches with r3=0 and stops at its first failing entry (@10012a64-10012a72).
- V BCD writes: 24000002 is deleted only when 26000031 is false/missing (@100126ec-1001270a); stock has 1. 260000c3/c4 are deleted from the launched loader object. N other files bootmgr may write (e.g. bootstat.dat).
- I a hang or crash after winload has started is not caught by bootmgr.
- V BdsDxe calls its Nokia boot sequence (@0x19296 -> 0xa084), which starts fv1:NokiaBootMgrApp (@0xa0f0). Its strings show the USB wait, VolDown+Camera mass storage, and "Previous flashing has failed, boot to NokiaFlashApp". I it runs before bootarm.efi, so flash mode over USB does not depend on EFIESP or the BCD.

## 5 Cut-off
- I X = 0x20000000 (512 MiB): about 257 MiB of OS memory below it (from 0x0FF00000), 1.5 GiB above.
- I like for like with the PoC: 0xA0000000 = base 0x80000000 + 512 MiB on MSM8960.
- N hard-coded physical addresses in the PoC payload.
