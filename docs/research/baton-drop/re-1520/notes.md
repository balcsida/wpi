# RE notes, Lumia 1520 boot files
- bootarm.efi == bootmgfw.efi in code (only time stamps, PDB GUID and version string differ). PDBs for bootmgfw.pdb (B754972211D34D2FAE71CEC604D7E6841) and bootmgr.pdb (ED1D630A...) ARE on msdl; bootarm's own GUID, mobilestartup, ffuloader, resetphone, sigcheck are not. So bootmgfw names apply to bootarm.efi at identical addresses.
- tool: ./r.sh <img> dis|sym|xref|const|str ... ; pdb/ holds PDBs, sym/ holds empty leftovers
## bootarm.efi library init (VERIFIED)
- InitializeLibrary 0x1003ce88: BlpMmInitialize @1003cf4a -> MmPaInitialize -> BlpMmInitializeConstraints (0x1004f30c, called @1004f4ba) reads 0x1500000E (sets PapMinimumPhysicalPage, only if page < 0x100000) then 0x15000007 (MmPaTruncateMemory). BlSecureBootInitialize (0x100438a0) is called later @1003d048.
- BlSecureBootInitialize: BlpPdQueryData(GUID 6f832993-5185-4000-985e-1646fd6eba78); 0xC0000225 -> returns 0 (success), no policy, no Secure Boot check, no failure.
## bootarm.efi policy (VERIFIED)
- BmMain 0x1001230c -> BmSecureBootInitializeMachinePolicy 0x10017e04 (@10012470) -> BmpSecureBootInitializeCurrentPolicy 0x10017cdc: UEFI var CurrentPolicy (BlSecureBootGetBootPrivateVariable); SB on & missing -> writes 1-byte placeholder var, then embedded resource, else 0xC0430001 fail. SB off -> file at 0x10003778. Then supplemental policy. Then BlSecureBootPackageActivePolicyForKernel 0x10044208 (@10017f88) = BlpPdSaveData(GUID above).
- BlImgLoadBootApplication 0x10041e0c re-packages @1004202a iff BlpSbdiActivePolicy != 0 && BlFveQueryDynamicOsDeviceFlags(osdevice) bit0 && bit2 && !(BlpSbdiStateFlags & 4).
- BlpPdSaveData allocs with MmPapAllocatePhysicalPagesInRange, type 0xE0000004, one per Save.
- BmMain: bootmgr's own BCD object options are appended (@1001244c BlAppendBootOptions) BEFORE BmSecureBootInitializeMachinePolicy (@10012470, saves policy first time), then BlInitializeLibrary again with flags |6 (@100124a6) -> path flag2&4 -> BlpMmInitializeConstraints @1003c2ce. So avoidlowmemory of bootmgr object takes effect after first policy save, before any app load.
- FvebpUseKey 0x10021f7c: key datum [+0xA] bit0 -> FveValidateInformation, then loads metadata datum entry-type 4 / value-type 7 into devdata+0x10. FveDatumValidationInfoIsForSecureBoot 0x1006468c: true if entry type != 0x11 and data size 0, or entry type 0x11, size 0x28, first u16 == 3. No PCR check in that function.
- BlFveSecureBootUnlockBootDevice 0x1001f504: osdevice (0x21000001) looked at only if app entry flags & 4 or & 0x2000 (@1001f586..) (0x100: filedevice 0x21000005 for resume).
## mobilestartup.efi (VERIFIED; library functions are instruction-identical to bootmgr.efi after normalising addresses, names via match.py)
- InitializeLibrary 0x4227c4: BlpMmInitialize @422886 -> MmPaInitialize 0x4330e8 -> BlpMmInitializeConstraints 0x433060 (@43320e): avoidlowmemory then truncatememory. BlSecureBootInitialize 0x42ae08 later @422984. NOT FOUND policy -> success, no SB check.
- Without policy: BCD filter callback ptr is set only by BlSecureBootSetActivePolicy; BlGetBootOptionBoolean skips the filter when ptr is 0 -> options raw.
- BlpPdQueryDataList 0x10042ea0 finds saved data by walking BlMmGetMemoryMap(flags 0x115) for descriptors of type 0xE0000004 and comparing the GUID; MmMdTruncateDescriptors 0x10052fec moves every descriptor above the cut (except type 0xF0000001) to MmMdlTruncatedMemory.
- MmPapAllocatePhysicalPagesInRange 0x10050348: default range starts at PapMinimumPhysicalPage (@10050432) -> avoidlowmemory affects the policy copy. BlpMmInitializeConstraints ignores avoidlowmemory >= 4 GiB (page >= 0x100000).
- mobilestartup 0x46c7ac (called at the end of main, @402a3e): compares UEFI CurrentPolicy with its own embedded p7b (resource 10/1, 0x3b73 bytes); missing/different -> writes variable, reboots. Reads the variable, not the in-memory policy; does not set an active policy for the running boot otherwise.
## Signing (bootarm.efi) VERIFIED unless noted
- polreg.py decodes policy registry rules: all are CI\Signers\N {KnownRoot|TBS, EKUs}, CI\Scenarios\N {ProductionSigners, TestSigners, Levels, Hash}, plus WindowsPhone\Version. No BCD content pinned.
- ImgpValidateImageHash 0x10040820: if BlImgSigners (from policy) set -> ImgpValidateSigningPolicy(scenario). Else accepted-root mask + default EKU policy.
- Root table 0x10005138 (4 x 24 bytes): id 6 flags 0x902, id 9 flags 0x104, id 0xA flags 0x1104, id 0xE flags 0x500.
- Boot apps are loaded with image flag 0x80 -> ImgpGetScenarioFromImageFlags 0x10041174 returns index 0 = CI\Scenarios\128, production signers 0,10,19. Signer 0 = KnownRoot 6 (Microsoft Root CA 2010) + EKU 1.3.6.1.4.1.311.10.3.6 (no phone restriction). Signer 10 = TBS a26156.. = Microsoft Windows Phone Production PCA 2012 + EKU .76.5.10. Subsystem must be 0x10, machine 0x1C4 (ImgpLoadPEImage 1003fa5c, 1003faa8).
- Child without policy: BlImgSigners stays 0, default root mask 0x82a/0x100, with testsigning 0x2047f/0x2057f.
## RAM (UEFI.bin, uefiplatWPBlue.cfg at file 0x1006c..; Sec.c code at VA 0x2047a0; UEFI FD loaded at 0x00200000)
- RAM base 0x00000000; map given up to 0x0FF00000 then "HLOS Mem 5". Size is read at run time from the SMEM RAM partition table, capped at 0x80000000 (2 GiB), fallback 0x20000000.
## Late checks (bootarm.efi, VERIFIED)
- FveDatumValidateCodeEx: Secure Boot validation info -> 100648e4 movs r0,#0 (success, no BCD/PCR content check there).
- Filter table 0x100c6698: written by BlSecureBootSetActivePolicy (@10043ecc); other refs are the BlGetBootOption* readers and BlDestroyLibrary.
- BlImgLoadBootApplication: flags = (nointegritychecks ? 0 : 0x8070) | 0x83, so 0x80 is always set -> scenario index 0 (128).
- Tool renamed re.py -> retool.py (it shadowed the stdlib module). sym/ holds 7 empty leftover files (rm was denied by the safety check, not retried).
- App entry flag 4 = BCD object type low 20 bits == 3, i.e. 0x10200003 OS loader (BmpPopulateBootEntryList @10014678 / 100146ac). mobilestartup's object is 0x1020000a: no flag 4, so its osdevice is not looked at. Setter of flag 0x2000 not traced.
- BlGetBootOptionInteger also calls the policy filter ([table+4] @1003c5f4); so integer elements are filterable, but no policy rule names 0x1500000E/0x15000007.
## Q5
- Stock BCD: bootmgr {9dea862c} bootsequence -> {01de5a27} mobilestartup.efi (0x1020000a), default {7619dcc9} winload.efi (0x10200003, device+osdevice = MainOS). Custom actions -> ffuloader, resetphone.
- BmOpenDataStore 0x10013d38: honours bcddevice 0x21000022 / bcdfilepath 0x22000023, default \BCD. No hash/signature check seen in BmMain/BmOpenDataStore (not exhaustive).
- Policy BCD rules (filter 0x10044034): testsigning, bootdebug, nointegritychecks suppressed for all objects; others: see summary in the report.
- Registry rules: WindowsPhone\Version, CI\Signers (0x57), CI\Scenarios. Code-integrity policy only.
## Q7 extra
- Base 0 INFERRED: Sec.c uses literal 0x389000 for the "UEFI Info Block", equal to its BaseOffset in the cfg; base/size themselves are read from SMEM (item 0x192). SMEM 0x0FA00000/2 MB, TZ/RAM EFS 0x0FC00000/3 MB, display 0x00400000/8 MB, HLOS Mem 5 from 0x0FF00000 to the end.
## Not checked
- winload.efi (not available); physical address of the first policy copy; revocation (dbx) checks; TPM/PCR side of BitLocker (FvebpEndTpmBinding); nothing run on a device.
