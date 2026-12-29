# RE notes, Lumia 950 XL boot binaries
- Symbols: all six PDBs are on msdl (bootmgfw/bootmgr/mobilestartup/ffuloader/resetphone) -> sym/. Annotated listings -> lst/*.lst (lst.py). `./fn.sh <file> <Function>` prints one function.
- Addresses are RVAs (PE base 0x10000000 for bootarm/bootmgfw, 0x400000 for others).
## Q1 (mobilestartup.efi) VERIFIED
InitializeLibrary 0x239e8: 0x23aa2 bl BlpMmInitialize (39f80) -> 39fd8 MmPaInitialize (38560) -> 38684 BlpMmInitializeConstraints (384d8): reads 0x1500000e -> PapMinimumPhysicalPage (only if <4GB; no VBS check), then 0x15000007 -> MmPaTruncateMemory (38860) -> MmMdTruncateDescriptors on 5 MDLs.
Later 0x23bda bl BlSecureBootInitialize (2e214) -> BlpPdQueryData(GUID 6f832993-5185-4000-985e-1646fd6eba78). NOT_FOUND c0000225 -> r4=0 -> returns SUCCESS (2e270-2e276).
Order: BlpFwInitialize, BlpArchInitialize, BlpMmInitialize, ..., BlpIoInitialize, BlUtl, BlSecureBootInitialize, SipInitializePhase0, BlBdInitialize, BlpSiInitialize
- Truncated descriptors go to MmMdlTruncatedMemory; BlpPdQueryDataList (2ce08) asks BlMmGetMemoryMap with flags 0x115 (persistent|reserved|unmapped-alloc|mapped-alloc), no 0x80 (truncated), no 0x40/0x200 (firmware map) => truncated type 0xE0000004 regions invisible.
## Q2 (mobilestartup.efi) partly
- BlGetBootOptionBoolean 2316c: BCD filter callback only called if global table ptr (0x4ba6a4) != 0; set only by BlSecureBootSetActivePolicy (2e7a8). No policy => raw BCD value returned.
- BlImgQueryCodeIntegrityBootOptions 27f70 reads 0x16000048/49 through that; no BlSecureBootIsEnabled check there.
- ImgpVerifyMinimalCodeIntegrityInitialization 28c68: testsigning set -> BlImgAcceptedRootKeys 0x2007f/0x2047f instead of 0x1c2e. policy absent -> BlSecureBootArePolicyOptionsSet returns 0.
- mobilestartup ManageSecureBootPolicyInternal (71cf8, called from MobileStartupMain 2ae2): reads UEFI var CurrentPolicy; missing/invalid -> LoadAndApplyNewPolicy (71be0) = embedded RT_RCDATA policy resource -> parse, write CurrentPolicy, SetActivePolicy, *BlFwReboot* (71cc2). Valid + same version -> nothing activated, returns.  So no fallback activation for normal case.
- BlImgLoadBootApplication 79d40: child's 0x16000048 (raw) -> load flags 0x8070 dropped (79e4c-52). Then 79f04..79f36: if active policy && BlFveQueryDynamicOsDeviceFlags bit0 && bit2 && !(BlpSbdiStateFlags & 4) -> StateFlags|=4, BlSecureBootPackageActivePolicyForKernel (2eb0c). <- re-serialise path
## Q3 (bootarm.efi) 
- BmSecureBootInitializeMachinePolicy 1a3e8 (called from BmMain 14510): BmpSecureBootInitializeCurrentPolicy 1a2b0: UEFI var CurrentPolicy -> parse -> BlSecureBootSetActivePolicy; if var missing/invalid & SecureBoot on: default policy from own resource (BlResourceFindDataFromImage 1a3a4), else c0430001. Then BmpSecureBootApplySupplementalPolicy. End: 1a518 bl BlSecureBootPackageActivePolicyForKernel 49c60 = first serialisation (BlPdDestroyData + BlpPdSaveData guid 6f832993-..).
- BlImgLoadBootApplication: 478ce-47900: activePolicy!=0 && BlFveQueryDynamicOsDeviceFlags(osdevice) & 1 && &4 && !(BlpSbdiStateFlags&4) -> set 4, package again.
- BlFveQueryDynamicOsDeviceFlags 20790: 1 = device has FVE data; 2 = devdata+0x10 (validation info datum) present; 4 = FveDatumValidationInfoIsForSecureBoot; 8 = dataset count type 0x11
## Q4 (bootarm.efi) VERIFIED
BmMain 143a0 order: 1444c BlInitializeLibrary(first) -> 144a4 BmOpenDataStore -> 144ca BmGetOptionList(own object id) -> 144da BlAppendBootOptions -> 14510 BmSecureBootInitializeMachinePolicy (policy load + 1st serialisation) -> 14576 BlInitializeLibrary again with flags|=6 -> 3f0fa BlMmRemoveBadMemory, 3f0fe BlpMmInitializeConstraints (avoidlowmemory+truncatememory from own BCD object take effect NOW).
- EfiInitpCreateApplicationEntry 1e5d4 -> AhCreateLoadOptionsList 4b6d0: firmware LoadOptions text "MAXMEM=", "AVOIDLOWMEMORY=", "BCDOBJECT=" also converted into options -> active already at first init.
- BlpPdSaveData 48648 -> MmPapAllocatePhysicalPagesInRange(type e0000004). BlPdDestroyData 48000 only walks this app's own list (0x100bcd50).
- BlpPdQueryData: >1 match => c00000bd.
### BitLocker condition (bootarm) VERIFIED
- FvebpUseKey 23d54: VMK datum flags halfword (vmk+0xa) bit 0 tested (23d60/23d66). clear -> validation datum pointer = 0. set -> FveValidateInformation (metadata hash sealed by VMK) must pass, then FveDatasetGetNext(ds, 4, 7) datum -> stored devdata+0x10 (23e9c).
- FveDatumValidationInfoIsForSecureBoot 6eef0: datum value type 0x11 -> data size 0x28 && first u16 == 3; other type -> data size == 0.
- BlFveSecureBootUnlockBootDevice 212f4: osdevice (0x21000001) only considered when entry flags & 0x2004 (or &0x100 resume).
- FvebpUseKey is reached from cached/simple(clear)-key path, TPM path, PIN etc. (FvebpGetKeyNoUI 22950); it tests only VMK flag bit0, not the protector type. TrEE binding check (23b00) only matters if TPM unseal failed with c0280018.
- BmOpenDataStore 16194: own app entry options 0x21000022 (bcddevice) and 0x22000023 (bcdfilepath, 161de) honoured; else 0x11000001 + \BCD.
## Q5 SVN (bootarm) 
- PE resource RCDATA "SECURITYVERSIONNUMBER" (=1 in all three boot managers; mobilestartup/ffuloader have none). ImgpLoadPEImage 44dc0-44df6: reads resource of loaded image, if nonzero BlSIPolicyPerformSvnCheck(svn) (4b1c8). Result r0 is NOT tested after 44df6 (b 44e00).
- BlSIPolicyPerformSvnCheck: secure-boot-private var WindowsBootChainSvn (4 bytes); image svn < var -> c0000022, and writes failure into volatile var WindowsBootChainSvnCheckStatus; image svn > / var missing -> writes var. Self check SipDoSvnSelfCheck(1) from BlpSiInitialize -> on failure caps TPM event (BlSiRecordEnvironmentCapEvent).
## Q6
- BlResourceVerifyOriginalFilenameFromImage only when load flag 0x400000 (entry flag 0x2000): OriginalFilename must EQUAL the file name. No blocklist.
- ImgpClassifyPEBootAppImage 444ac table 0x100087c8: osloader/hiberrsm/cbproxy >=10.0.10037 ->1; memdiag/hvloader.exe/hvloader.efi ->2; only sets info bits 0x40/0x80.
## Q7
- Policy registry rules (regrules.py): CI\Signers\0 = KnownRoot 6 + EKU 1.3.6.1.4.1.311.10.3.6; signer 10/19 = TBS + EKU 311.76.5.10 ...
### Corrections / additions (final pass)
- Q5 correction: stored WindowsBootChainSvn is only written when missing/wrong size/0; a stored value >= 1 is not raised by a newer image. Failure of the load check is ignored (44df6), self check only caps measured boot.
- Q5 Boot.stl: BmFwRegisterRevocationList 1a66c (BmMain 14652): only with Secure Boot on; \boot.stl missing/invalid = ignored (1a6c4 blt, r4=0). Newer of file vs. boot-private variable "RevocationList" (time compare 1a6f8) is used, file copy written to variable (1a728). dbx also read (4a2e8). It is a HASH list: MinCryptIsFileRevoked 1c8e4 -> c0000603 in MinCrypL_CheckImageHash2 / CheckSignedFile / policy checks. BmMain aborts only on r4<0 from 442e4.
- Q6: BlImgLoadBootApplication load flags = 0x8070|0x83 (4784e). Flag 2 (446b2): Machine must be 0x1C4. Flag 0x80 (446f2-4470a): Subsystem must be 0x10. Else c000007b. bootarm.efi/bootmgfw.efi are 0x1C2/10 -> cannot be a child. bootmgr.efi, mobilestartup, ffuloader, resetphone are 0x1C4/16 -> pass.
- Entry flags (BmpPopulateBootEntryList 1686c..1698e): object type 0x1xxxxxxx, low 20 bits: 3 (osloader) -> 4; 4 (resume) -> 0x100; 6 -> 0x40; 7 -> 0x200; 8 -> 0x400; 2 -> 0x1000; anything else incl. 0xA (mobilestartup 0x1020000a) -> no flag. 0x2000 not set here.
- Q7: signers rules present => ImgpValidateSigningPolicy (459e0) replaces root mask. Policy signer 0 = KnownRoot 6 (Microsoft Root 2010) + EKU 311.10.3.6; signer 10 = TBS a26156e9.. (= Windows Phone Production PCA 2012, TBS matched by hash) + EKU 311.76.5.10; 19 = TBS 24fdc516.. (unidentified) + same EKU. Scenario 128 production = 0,10,19; test signers only if testsigning.
- bootarm vs bootmgr vs bootmgfw: normalised diff of 20 key functions: only register allocation / name truncation differences.
- Q3 addition: BlFveQueryDynamicOsDeviceFlags gets sp+0x3c = out param of BlFveSecureBootUnlockBootDevice (213da), which stays NULL unless entry flags & 0x2004 / 0x100. NULL -> flags 0 -> no second serialisation. Stock mobilestartup object 0x1020000a has none of these flags; an osloader-type object (0x10200003) has flag 4. 0x2000 origin not found.
- Q7 scenario: ImgpGetScenarioFromImageFlags 463f4: load flag 0x80 -> index 0 = CI\Scenarios\128 (table 0x10008308); production signers 0,10,19. BlImgLoadBootApplication always sets 0x80 (0x83), so every child boot app is judged by scenario 128.
- Q8: 201 registry rules = WindowsPhone\Version, CI\Signers, CI\Scenarios only. No BCD content.
## NOT CHECKED: winload.efi (no file), BcdOpenStore body, BlSecureBootCheckForFactoryReset 43798, ffuloader/resetphone BlSecureBootSetActivePolicyFromPersistedData, consumers of info bits 0x40/0x80, 41d4c/429a8 SVN callers, BlImgpApplySIPolicy 45688, firmware LoadOptions control, allocator direction with real memory map, TBS 24fdc516 identity.
