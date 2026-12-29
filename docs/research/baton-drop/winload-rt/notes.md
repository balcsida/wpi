# winload.efi 6.3.9600.16384 ARM (PoC image). RVAs, base 0x400000. PDB winload_prod.pdb 67B2AC75ECF24C5983B4025508EFC88E1 from msdl.
## Q4 VERIFIED: all 9 offsets match symbols
981c = ICF-folded 'return 0' stub (function table slot [1] passed by OslLoadMicrocode 97aa/97ac), 21224 BlDisplayClearScreen, 20c90 BlDisplayPrintString, 117f0 BlDeviceOpen, 30ef4 BlImgLoadPEImageEx, db844 BlpBootDevice, 1020c BlpArchSwitchContext, dfa04 EfiImageHandle, dfa5c EfiST
## Q3 payload call = OslPrepareTarget 3080 bl OslLoadMicrocode 9794 -> 97e4 blx [mcupdate entry]; only after OslpLoadAllModules (305a) returned >= 0
## Q1 VERIFIED
InitializeLibrary 2e6c0: 2e782 bl BlpMmInitialize (431b8) -> MmPaInitialize 40f8c -> 410be BlpMmInitializeConstraints 40f04 (40f16 1500000E, 40f58 15000007 -> 40f70 MmPaTruncateMemory 4129c: 5 MDLs incl MmMdlReservedAllocated db180 = parent's map). Later 2e880 bl BlSecureBootSetActivePolicyFromPersistedData 36eb4: 36f08 BlpPdQueryData; c0000225 -> 36f18 movs r4,#0 -> success. 2 copies -> c00000bd (2f418) -> 2e888 fail init. Query flags 0x115 (2f466), no truncated list. No BlSecureBootIsEnabled in path.
## Q2
OslPrepareTarget 2a90/2a94 REMOVES 16000048 from own options => nointegritychecks never works in this winload; policy LoadIntegrityCheckPolicy=3. testsigning 16000049 kept.
hal.dll/ntoskrnl loaded with integrity flag 0x100 -> 707a/707e load flags |= 0x8270 -> 31b46.. validation flags: 0x40->5, 0x8000->|0x20, !0x80 -> |0x40 => 0x65.
ImgpVerifyMinimalCodeIntegrityInitialization 32278: testsigning -> BlImgAcceptedRootKeys = 0x2007f (32318-32322), else mask&0x182e (322fc).
ImgpValidateImageHash 329e0: 4 -> bic 0x28; 0x40 -> 2->0x800, 4->0x1000 => 0x21851. 0x20 -> EKU 311.10.3.6 required; flag 1 -> no catalog fallback (32b00).
Self-signed: MinCryptVerifyCertificateWithTrustedBootInfo: subject==issuer, key not in root table -> info |= 1 (8756e). 1 & 0x21851 != 0 ok (32abe). untestsigned: 1 & 0x182e = 0 -> c0000428
cert in hal.dll/mcupdate.dll: CN=baton drop armv7, self signed, EKU 3.3, 311.10.3.6, 311.10.3.21 -> matches.
### Q2 end
ImgpValidateDefaultSigningPolicy 33570: scenario (332ac) from flags 0x8270 -> 0x8000 set, 0x80/0x400 clear -> 1; only checks EKU 311.10.3.21 when BlSigningPolicy(aa864) bit0 -> cert has it. OK.
## Q1 details
MmMdTruncateDescriptors 44dc4: above cut -> MmMdlTruncatedMemory db0e0 (type F0000001 kept). BlMmGetMemoryMap 408b8: truncated list only with flag 0x80 (409ca); policy query uses 0x115.
## Q3 (tools: hive.py h1.py deps.py fatmap.py)
- SYSTEM hive clean (seq 46/46) -> logs not read (7efe..7f48). boot.stl: open failure -> success 32932-32936; bad content fails.
- OslpCheckForcedFailure = BCD 250000c0 only. bootstat.dat not in image.
- 32 Start=0 services, 17 with ErrorControl 3: volsnap ksecdd acpiex partmgr pci pdc vdrvroot acpi cng ksecpkg fltmgr clfs ndis fvevol mountmgr volmgr volmgrx
- CmpFindDrivers 7c778: empty list ok, needs Services + Control\GroupOrderList. OslLoadDrivers on an empty list returns 0 (6dc0/6df6/6f42). CmpIsLoadType 7c940: Start==0.
- Start is an inline dword, header checksum covers only the base block.
- A core 17 files 10,623,970 bytes; B + EC3 drivers 37 files 14,551,178; C all 54 files 18,360,970.
- ext-ms hosts: werkernel.sys tm.sys clfs.sys; kcminitcfg/ksr/ksecurity/ksigningpolicy empty.
- VHD type 3 (dynamic) accepted: winload 1fb44 -> 1fba2 VhdiVerifyDynamicVhd 1fd48 (block size any power of 2, multiple of 512: 1fdf0-1fe00); 950 XL bootarm same 2faf8 -> 2fb58.
- existing layout as dynamic VHD, 64K blocks: A 20.4 MiB, B 24.8, C 28.6 (2M blocks 76-80 MiB).
## Q5
- Clear key: FvebpGetKeyNoUI 140e4: keyring 1412a, else FveDatasetGetVmkSimple 1413e. No TPM needed.
- GOP: ConsoleEfiGopOpen 258b0 keeps the current mode if format BGR8 or the standard bitmask (25a6c), unless BCD 15000052/16000054. Display init result ignored 2e8a0; print with no console returns 0 (20d1c).
- PMCCNTR + EfiStall timing 36cc0: c0000245 aborts init; BCD 15000075 overrides (2e7ac).
- ESRT, SMBIOS, SPCR, WPBT, RSDT missing: tolerated. OslFwProtectSecureBootVariables d0d2/d0e6/d0f6 can write Kernel_USN / Kernel_CopyOfUSN NV variables only when one already exists (or BCD 26000022); always returns 0 (d0fa).
## Q6 leaf EKUs: code signing, 311.10.3.6, 311.10.3.21; PCA 2011 -> Root 2010 -> 950 XL signer 0 matches (INFERRED).
- Fonts: DsppLoadFontFile 218e2/218fa/2190e: BCD 1200004a or \EFI\Microsoft\Boot\Fonts on device 11000001; PoC VHD has none there. Report sent to team-lead.
