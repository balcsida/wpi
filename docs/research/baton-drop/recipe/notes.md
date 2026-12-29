# Baton Drop PoC static dumps (nothing executed). Scripts in scripts/; decrypted FAT images in dec*/, contents in inner*/

## BCD arm/efi/microsoft/boot/bcd
{9dea862c-5cdd-4e70-acc1-f32b344d4795}
   type ['0x10100002']
      11000001 device (regtype 3) raw 00000000000000000000000000000000050000000000000048000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=5 flags=0x0 size=72
      12000002 path (regtype 1) '\\bootmgr.efi'
      1500000e avoidlowmemory (regtype 3) 000000a000000000
      16000020 ? (regtype 3) 01
      23000003 default (regtype 1) '{aab22f4e-bf5d-11ed-abfd-9061ae21903b}'
{aab22f4e-bf5d-11ed-abfd-9061ae21903b}
   type ['0x10200003']
      11000001 device (regtype 3) raw 000000000000000000000000000000000600000000000000820000000000000000000100000000000000000000000000060000000100000099a4d7eb00000000000000000000000000000000000000004a0000000000000005000000010000003600000005000000050000000000000010000000000000005c007000610079006c006f00610064002e007600680064000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=6 flags=0x0 size=130
             partition id/offset=00000100000000000000000000000000 disk-dev-type=6 style=1(0=GPT,1=MBR) disk sig/guid=99a4d7eb000000000000000000000000
             str@0x58 '\\payload.vhd'
      12000002 path (regtype 1) '\\windows\\system32\\boot\\winload.efi'
      12000004 description (regtype 1) 'baton drop'
      15000007 truncatememory (regtype 3) 000000a000000000
      1500000e avoidlowmemory (regtype 3) 0010000000000000
      16000049 testsigning (regtype 3) 01
      21000001 osdevice (regtype 3) raw 000000000000000000000000000000000600000000000000820000000000000000000100000000000000000000000000060000000100000099a4d7eb00000000000000000000000000000000000000004a0000000000000005000000010000003600000005000000050000000000000010000000000000005c007000610079006c006f00610064002e007600680064000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=6 flags=0x0 size=130
             partition id/offset=00000100000000000000000000000000 disk-dev-type=6 style=1(0=GPT,1=MBR) disk sig/guid=99a4d7eb000000000000000000000000
             str@0x58 '\\payload.vhd'
      22000002 systemroot (regtype 1) '\\windows'
      260000b0 ems (regtype 3) 01

## BCD iso_win8/EFI/Microsoft/Boot/BCD
{0ce4991b-e6b3-4b16-b23c-5e0d9250e5d9}
   type ['0x20100000']
      16000020 ? (regtype 3) 01
{4636856e-540f-4170-a130-a84776f4c654}
   type ['0x20100000']
      15000011 ? (regtype 3) 00
      15000013 ? (regtype 3) 01
      15000014 ? (regtype 3) 00c201
{527f84fc-036e-11ec-abb0-005056c00008}
   type ['0x10200003']
      11000001 device (regtype 3) raw 000000000000000000000000000000000600000000000000be000000000000000000010000000000000000000000000006000000010000001ee7e40700000000000000000000000000000000000000008600000000000000050000000100000072000000050000000500000000000000480000000000000072cd8593f4440641a5fd1aa7352923d500000000000000009bf33e8a4c730d4b80b53708de3f7eb0000000000000000000000000000000005c006200690074006c006f0063006b00650072002e007600680064000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=6 flags=0x0 size=190
             partition id/offset=00000100000000000000000000000000 disk-dev-type=6 style=1(0=GPT,1=MBR) disk sig/guid=1ee7e407000000000000000000000000
             str@0x90 '\\bitlocker.vhd'
      12000002 path (regtype 1) '\\hvloader.efi'
      12000004 description (regtype 1) 'baton drop!'
      12000005 locale (regtype 1) 'en-US'
      14000006 inherit (regtype 7) '{6efb52bf-1766-41db-a6b3-0ee5eff72bd7}'
      15000007 truncatememory (regtype 3) 0000001000000000
      1500000e avoidlowmemory (regtype 3) 0010000000000000
      16000048 nointegritychecks (regtype 3) 01
      16000049 testsigning (regtype 3) 01
      16000060 isolatedcontext (regtype 3) 01
      21000001 osdevice (regtype 3) raw 000000000000000000000000000000000600000000000000be000000000000000000010000000000000000000000000006000000010000001ee7e40700000000000000000000000000000000000000008600000000000000050000000100000072000000050000000500000000000000480000000000000072cd8593f4440641a5fd1aa7352923d500000000000000009bf33e8a4c730d4b80b53708de3f7eb0000000000000000000000000000000005c006200690074006c006f0063006b00650072002e007600680064000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=6 flags=0x0 size=190
             partition id/offset=00000100000000000000000000000000 disk-dev-type=6 style=1(0=GPT,1=MBR) disk sig/guid=1ee7e407000000000000000000000000
             str@0x90 '\\bitlocker.vhd'
      22000002 systemroot (regtype 1) '\\'
      260000b0 ems (regtype 3) 01
{6efb52bf-1766-41db-a6b3-0ee5eff72bd7}
   type ['0x20200003']
      14000006 inherit (regtype 7) '{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}'
{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}
   type ['0x20100000']
      14000006 inherit (regtype 7) '{4636856e-540f-4170-a130-a84776f4c654}\x00{0ce4991b-e6b3-4b16-b23c-5e0d9250e5d9}'
{9dea862c-5cdd-4e70-acc1-f32b344d4795}
   type ['0x10100002']
      12000004 description (regtype 1) 'Windows Boot Manager'
      12000005 locale (regtype 1) 'en-US'
      14000006 inherit (regtype 7) '{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}'
      1500000e avoidlowmemory (regtype 3) 0000001000000000
      24000001 displayorder (regtype 7) '{527f84fc-036e-11ec-abb0-005056c00008}'
      25000004 timeout (regtype 3) 1e

## BCD iso_rs1/bcd
{0ce4991b-e6b3-4b16-b23c-5e0d9250e5d9}
   type ['0x20100000']
      16000020 ? (regtype 3) 01
{4636856e-540f-4170-a130-a84776f4c654}
   type ['0x20100000']
      15000011 ? (regtype 3) 00
      15000013 ? (regtype 3) 01
      15000014 ? (regtype 3) 00c201
{527f84fc-036e-11ec-abb0-005056c00008}
   type ['0x10200003']
      11000001 device (regtype 3) raw 00000000000000000000000000000000050000000000000048000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=5 flags=0x0 size=72
      12000002 path (regtype 1) '\\hvloader.efi'
      12000004 description (regtype 1) 'baton drop!'
      12000005 locale (regtype 1) 'en-US'
      14000006 inherit (regtype 7) '{6efb52bf-1766-41db-a6b3-0ee5eff72bd7}'
      15000007 truncatememory (regtype 3) 0000001000000000
      1500000e avoidlowmemory (regtype 3) 0010000000000000
      16000010 bootdebug (regtype 3) 00
      16000048 nointegritychecks (regtype 3) 01
      16000049 testsigning (regtype 3) 01
      16000060 isolatedcontext (regtype 3) 01
      21000001 osdevice (regtype 3) raw 00000000000000000000000000000000050000000000000048000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000
            addl-options GUID 00000000-0000-0000-0000-000000000000
            device type=5 flags=0x0 size=72
      22000002 systemroot (regtype 1) '\\'
      260000b0 ems (regtype 3) 01
{6efb52bf-1766-41db-a6b3-0ee5eff72bd7}
   type ['0x20200003']
      14000006 inherit (regtype 7) '{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}'
{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}
   type ['0x20100000']
      14000006 inherit (regtype 7) '{4636856e-540f-4170-a130-a84776f4c654}\x00{0ce4991b-e6b3-4b16-b23c-5e0d9250e5d9}'
{9dea862c-5cdd-4e70-acc1-f32b344d4795}
   type ['0x10100002']
      12000004 description (regtype 1) 'Windows Boot Manager'
      12000005 locale (regtype 1) 'en-US'
      14000006 inherit (regtype 7) '{7ea2e1ac-2e61-4728-aaa3-896d9d0a9f0e}'
      1500000e avoidlowmemory (regtype 3) 0000001000000000
      16000010 bootdebug (regtype 3) 00
      24000001 displayorder (regtype 7) '{527f84fc-036e-11ec-abb0-005056c00008}'
      25000004 timeout (regtype 3) 1e

## PE
arm/boot.efi
  size=3072 machine=0x1c2 subsys=10 FileVersion=None OriginalFilename=None
  signed=False CNs=[]
  imports=[]
arm/stage2.dll
  size=4096 machine=0x1c4 subsys=1 FileVersion=None OriginalFilename=None
  signed=False CNs=[]
  imports=[]
arm/bootmgr.efi
  size=778016 machine=0x1c4 subsys=16 FileVersion='6.3.9600.20772 (winblue_ltsb_escrow.221214-1721)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010']
  imports=[]
arm/efi/boot/bootarm.efi
  size=780576 machine=0x1c2 subsys=10 FileVersion='6.3.9600.20772 (winblue_ltsb_escrow.221214-1721)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010']
  imports=[]
inner/Windows/system32/hal.dll
  size=207552 machine=0x1c4 subsys=1 FileVersion='6.3.9600.16384 (winblue_rtm.130821-1623)' OriginalFilename='hal.dll'
  signed=True CNs=['baton drop armv7']
  imports=['ntoskrnl.exe', 'kdcom.dll', 'PSHED.dll', 'mcupdate.dll']
inner/Windows/system32/mcupdate.dll
  size=4672 machine=0x1c4 subsys=1 FileVersion=None OriginalFilename=None
  signed=True CNs=['baton drop armv7']
  imports=[]
inner/Windows/system32/ntoskrnl.exe
  size=5219688 machine=0x1c4 subsys=1 FileVersion='6.3.9600.16384 (winblue_rtm.130821-1623)' OriginalFilename='ntkrnlmp.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=['ext-ms-win-ntos-werkernel-l1-1-0.dll', 'ext-ms-win-ntos-tm-l1-1-0.dll', 'PSHED.dll', 'HAL.dll', 'BOOTVID.dll', 'kdcom.dll', 'ext-ms-win-ntos-kcminitcfg-l1-1-0.dll', 'ext-ms-win-ntos-ksr-l1-1-0.dll', 'ext-ms-win-ntos-ksecurity-l1-1-1.dll', 'ext-ms-win-ntos-ksigningpolicy-l1-1-0.dll', 'ext-ms-win-fs-clfs-l1-1-0.dll', 'CI.dll', 'msrpc.sys']
inner/Windows/system32/Boot/winload.efi
  size=766024 machine=0x1c4 subsys=16 FileVersion='6.3.9600.16384 (winblue_rtm.130821-1623)' OriginalFilename='osloader.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
inner/Windows/Boot/EFI/bootmgfw.efi
  size=761704 machine=0x1c2 subsys=10 FileVersion='6.3.9600.16384 (winblue_rtm.130821-1623)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
inner/Windows/Boot/EFI/bootmgr.efi
  size=759656 machine=0x1c4 subsys=16 FileVersion='6.3.9600.16384 (winblue_rtm.130821-1623)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
et_win8_x/EFI/BOOT/bootx64.efi
  size=1354480 machine=0x8664 subsys=10 FileVersion='6.2.9200.16384 (win8_rtm.120725-1247)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
et_rs1_x/EFI/BOOT/BOOTX64.EFI
  size=762688 machine=0x8664 subsys=10 FileVersion='6.4.9833.0 (fbl_bldsvc(dlinsley).140820-1635)' OriginalFilename='cdboot.efi'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
iso_rs1/bootmgr.efi
  size=1168736 machine=0x8664 subsys=16 FileVersion='10.0.14393.0 (rs1_release.160715-1616)' OriginalFilename='bootmgr.exe'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
iso_rs1/hvloader.efi
  size=930656 machine=0x8664 subsys=16 FileVersion='10.0.10240.16384 (th1.150709-1700)' OriginalFilename='hvloader.efi'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
iso_rs1/system32/mcupdate_AuthenticAMD.dll
  size=4504 machine=0x8664 subsys=1 FileVersion=None OriginalFilename=None
  signed=True CNs=['SelfSigned']
  imports=[]
iso_rs1/system32/mcupdate_GenuineIntel.dll
  size=4504 machine=0x8664 subsys=1 FileVersion=None OriginalFilename=None
  signed=True CNs=['SelfSigned']
  imports=[]
inner_win8/hvloader.efi
  size=930656 machine=0x8664 subsys=16 FileVersion='10.0.10240.16384 (th1.150709-1700)' OriginalFilename='hvloader.efi'
  signed=True CNs=['Microsoft Windows Production PCA 2011', 'Microsoft Windows', 'Microsoft Root Certificate Authority 2010', 'Microsoft Time-Stamp Service', 'Microsoft Time-Stamp PCA 2010', 'Microsoft Time Source Master Clock']
  imports=[]
inner_win8/system32/mcupdate_AuthenticAMD.dll
  size=4504 machine=0x8664 subsys=1 FileVersion=None OriginalFilename=None
  signed=True CNs=['SelfSigned']
  imports=[]
inner_win8/system32/mcupdate_GenuineIntel.dll
  size=4504 machine=0x8664 subsys=1 FileVersion=None OriginalFilename=None
  signed=True CNs=['SelfSigned']
  imports=[]
fvetool/FveAddMetadataForPolicy.exe
  size=119296 machine=0x8664 subsys=3 FileVersion=None OriginalFilename=None
  signed=False CNs=[]
  imports=['KERNEL32.dll']
fvetool/fveapi.dll
  size=992768 machine=0x8664 subsys=2 FileVersion='10.0.19041.1151 (WinBuild.160101.0800)' OriginalFilename='FVEAPI.DLL'
  signed=False CNs=[]
  imports=['msvcrt.dll', 'ntdll.dll', 'api-ms-win-eventing-classicprovider-l1-1-0.dll', 'api-ms-win-eventing-provider-l1-1-0.dll', 'api-ms-win-core-libraryloader-l1-2-0.dll', 'api-ms-win-security-base-l1-1-0.dll', 'api-ms-win-core-synch-l1-2-0.dll', 'api-ms-win-core-profile-l1-1-0.dll', 'api-ms-win-core-processthreads-l1-1-0.dll', 'api-ms-win-core-sysinfo-l1-1-0.dll', 'api-ms-win-core-errorhandling-l1-1-0.dll', 'bcrypt.dll', 'api-ms-win-core-registry-l1-1-0.dll', 'api-ms-win-core-handle-l1-1-0.dll', 'api-ms-win-core-file-l1-1-0.dll', 'api-ms-win-core-io-l1-1-0.dll', 'api-ms-win-core-string-l1-1-0.dll', 'api-ms-win-core-synch-l1-1-0.dll', 'api-ms-win-eventing-controller-l1-1-0.dll', 'api-ms-win-core-timezone-l1-1-0.dll', 'api-ms-win-core-heap-l1-1-0.dll', 'api-ms-win-core-localization-l1-2-0.dll', 'api-ms-win-core-debug-l1-1-0.dll', 'api-ms-win-core-threadpool-l1-2-0.dll', 'api-ms-win-core-sysinfo-l1-2-0.dll', 'api-ms-win-core-file-l1-2-0.dll', 'api-ms-win-security-sddl-l1-1-0.dll', 'api-ms-win-core-heap-l2-1-0.dll', 'api-ms-win-core-memory-l1-1-0.dll', 'api-ms-win-devices-config-l1-1-1.dll', 'api-ms-win-core-datetime-l1-1-0.dll', 'api-ms-win-core-com-l1-1-0.dll', 'api-ms-win-core-path-l1-1-0.dll', 'api-ms-win-core-registry-l1-1-1.dll', 'api-ms-win-core-delayload-l1-1-1.dll', 'api-ms-win-core-delayload-l1-1-0.dll', 'api-ms-win-service-private-l1-1-0.dll', 'api-ms-win-security-lsapolicy-l1-1-0.dll', 'api-ms-win-core-apiquery-l1-1-0.dll']

## FVE arm
VBR eb58902d4656452d46532d0002026e18 bps 512 spc 2 total 256000 b'NO NAME    FAT32   '
guid@160 4967d63b-2e29-4ad8-8399-f6a339e3d001 offs ['0x21f0000', '0x2ff0000', '0x3df0000']
guid@424 78787878-7878-7878-7878-787878787878 offs ['0x7878787878787878', '0x7878787878787878', '0x7878787878787878']

BLOCK 0 @0x21f0000 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x7d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  volid 74521ca6-a3b2-47bb-b978-a8bcb392394f nonce 8 enc method 0x80028002
  @0x30 size=68 entry=0x7 value=0x2 ver=1
    str DESKTOP-1THGP9D G: 09/03/2023 
  @0x74 size=160 entry=0x2 value=0x8 ver=3
    VMK id=8804d1dc-c5ac-4567-a43e-fff2d8ecdf66 hints=0x0 protection=0x0000
      @0x98 size=44 entry=0x0 value=0x1 ver=1
        KEY type=0x2000 flags=0x1 len=32 data=8460212e2d54d10887e89cba07e5acf782ea4de83f89e8ba74a5b9ab55ab4350
      @0xc4 size=80 entry=0x0 value=0x5 ver=1
        AESCCM nonce=40a9a5f4c652d90102000000 enc(60)=e0c9d8b8e4444248f9d78e7bbba1aa887a32b2f53b39a7bcd4ef63323923c129...
  @0x114 size=64 entry=0x3 value=0x5 ver=1
    AESCCM nonce=80b6a8f4c652d90105000000 enc(44)=227a44fbbbfd38236e8ba904065214c8a8d1bb894265b5f2944152e9abc70d5e...
  @0x154 size=8 entry=0x4 value=0x7 ver=1
    raw 
  @0x15c size=100 entry=0xf value=0xf ver=1
    offset/size ['0x2200000', '0x2000']
  after dataset (validation): 00fe020066b7f3f55000000005000100e368c407c752d90107000000017e126cca41bca101d79d2011ed51263c234bc7f03da41519a30e060a1c3cc69102453c31c5c8daa683b21f8921eedf66dfd4e540c5946e58ebd19200000000000000000000000000000000000000000000000000000000000000000000000000000000

BLOCK 1 @0x2ff0000 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x7d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  dataset identical to previous

BLOCK 2 @0x3df0000 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x7d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  dataset identical to previous

## FVE win8
VBR eb58902d4656452d46532d000201de18 bps 512 spc 1 total 124928 b'NO NAME    FAT32   '
guid@160 4967d63b-2e29-4ad8-8399-f6a339e3d001 offs ['0x21f0000', '0x2945600', '0x309ac00']
guid@424 78787878-7878-7878-7878-787878787878 offs ['0x7878787878787878', '0x7878787878787878', '0x7878787878787878']

BLOCK 0 @0x21f0000 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x3d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  volid c022e5d9-8a55-4ec1-8f06-2c760d7d0aa8 nonce 10 enc method 0x80028002
  @0x30 size=68 entry=0x7 value=0x2 ver=1
    str DESKTOP-1THGP9D F: 30/08/2021 
  @0x74 size=160 entry=0x2 value=0x8 ver=3
    VMK id=3a92214d-bea7-4926-9aef-f01bd4e68b3c hints=0x0 protection=0x0000
      @0x98 size=44 entry=0x0 value=0x1 ver=1
        KEY type=0x2000 flags=0x1 len=32 data=e938a5038fedc6ea143ec5d4a0fe145326d6cc026650e73a1518f9231de90f36
      @0xc4 size=80 entry=0x0 value=0x5 ver=1
        AESCCM nonce=80de501dcb9dd70102000000 enc(60)=c5819024963431b7014d067eb5327e0435bd1f660c905407f6fc507bc015291d...
  @0x114 size=64 entry=0x3 value=0x5 ver=1
    AESCCM nonce=20d6541dcb9dd70105000000 enc(44)=64dafccea91e643174208346e8d214989477a28a23f576e6c09f73a7ff6cae48...
  @0x154 size=8 entry=0x4 value=0x7 ver=1
    raw 
  @0x15c size=100 entry=0xf value=0xf ver=1
    offset/size ['0x2200000', '0x2000']
  after dataset (validation): 00fe0200c9311f4450000000050001007ed90655b4a1d701090000004345c253ed54e42d742b756aed551a7e9dcf8dab58257bce7fb65644c48f104425c4264400e06cd3022bfeaee78fd4eba0c683882162fd0aeb38c4cd00000000000000000000000000000000000000000000000000000000000000000000000000000000

BLOCK 1 @0x2945600 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x3d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  dataset identical to previous

BLOCK 2 @0x309ac00 b'-FVE-FS-' size=32 ver=2 state=04000400 encsize=0x3d00000 hdrsectors=16 volhdr@0x2200000 dataset size=448 ver=1 hdr=48 copy=448
  dataset identical to previous

## ARM files (outer)
4096 arm/stage2.dll
3072 arm/boot.efi
134218240 arm/payload.vhd
778016 arm/bootmgr.efi
780576 arm/efi/boot/bootarm.efi
12288 arm/efi/microsoft/boot/bcd

## ARM VHD contents
129 ./$RECYCLE.BIN/desktop.ini
512 ./System Volume Information/FVE2.{aff97bac-a69b-45da-aba1-2cfbce434750}.1
65536 ./System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.1
65536 ./System Volume Information/FVE2.{da392a22-cae0-4f0f-9a30-b8830385d046}
76 ./System Volume Information/IndexerVolumeGuid
8192 ./System Volume Information/FVE2.{24e6f0ae-6a00-4f73-984b-75ce9942852d}
512 ./System Volume Information/FVE2.{aff97bac-a69b-45da-aba1-2cfbce434750}.2
65536 ./System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.2
65536 ./System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.3
12 ./System Volume Information/WPSettings.dat
55054 ./Windows/apppatch/drvmain.sdb
2036 ./Windows/inf/hal.inf
6262 ./Windows/inf/ehstortcgdrv.inf
1576 ./Windows/inf/c_infrared.inf
2342 ./Windows/inf/netavpnt.inf
12414 ./Windows/inf/netip6.inf
1168 ./Windows/inf/c_unknown.inf
4082 ./Windows/inf/rawsilo.inf
1120 ./Windows/inf/c_modem.inf
5266 ./Windows/inf/netavpna.inf
39720 ./Windows/inf/msmouse.inf
1194 ./Windows/inf/c_hidclass.inf
2188 ./Windows/inf/halextpl310.inf
1006 ./Windows/inf/c_memory.inf
1002 ./Windows/inf/c_sdhost.inf
12842 ./Windows/inf/disk.inf
3132 ./Windows/inf/c_hdc.inf
4880 ./Windows/inf/sdstor.inf
2104 ./Windows/inf/netsstpt.inf
4280 ./Windows/inf/cmbatt.inf
1120 ./Windows/inf/c_bluetooth.inf
3052 ./Windows/inf/uefi.inf
1070 ./Windows/inf/c_pnpprinters.inf
31484 ./Windows/inf/usbstor.inf
5110 ./Windows/inf/netsstpa.inf
964 ./Windows/inf/c_dot4print.inf
1014 ./Windows/inf/c_biometric.inf
8450 ./Windows/inf/umbus.inf
10936 ./Windows/inf/cdrom.inf
2550 ./Windows/inf/c_net.inf
75362 ./Windows/inf/input.inf
76654 ./Windows/inf/usbport.inf
1020 ./Windows/inf/c_multifunction.inf
1112 ./Windows/inf/c_legacydriver.inf
2372 ./Windows/inf/netserv.inf
4266 ./Windows/inf/basicdisplay.inf
29318 ./Windows/inf/defltbase.inf
1052 ./Windows/inf/c_battery.inf
93594 ./Windows/inf/mchgr.inf
14218 ./Windows/inf/nettun.inf
30538 ./Windows/inf/sceregvl.inf
28394 ./Windows/inf/sdbus.inf
2858 ./Windows/inf/c_firmware.inf
7324 ./Windows/inf/usbxhci.inf
1666 ./Windows/inf/volsnap.inf
1008 ./Windows/inf/c_wceusbs.inf
1110 ./Windows/inf/c_smartcardfilter.inf
3248 ./Windows/inf/basicrender.inf
92952 ./Windows/inf/errata.inf
2552 ./Windows/inf/acpitime.inf
1054 ./Windows/inf/c_computer.inf
2444 ./Windows/inf/ndisvirtualbus.inf
1032 ./Windows/inf/c_multiportserial.inf
4252 ./Windows/inf/ramdisk.inf
1336 ./Windows/inf/c_image.inf
2162 ./Windows/inf/netnb.inf
1308 ./Windows/inf/c_mediumchanger.inf
1020 ./Windows/inf/c_securitydevices.inf
1398 ./Windows/inf/c_keyboard.inf
3956 ./Windows/inf/ipmidrv.inf
3464 ./Windows/inf/vhdmp.inf
1984 ./Windows/inf/c_floppydisk.inf
26962 ./Windows/inf/ndisimplatformmp.inf
2492 ./Windows/inf/acpipagr.inf
500552 ./Windows/inf/fontsetup.inf
11066 ./Windows/inf/umpass.inf
1232 ./Windows/inf/c_printer.inf
44468 ./Windows/inf/usb.inf
3444 ./Windows/inf/mssmbios.inf
1408 ./Windows/inf/unknown.inf
2558 ./Windows/inf/c_media.inf
3664 ./Windows/inf/mtconfig.inf
2446 ./Windows/inf/c_diskdrive.inf
24780 ./Windows/inf/netax88772cs.inf
1154 ./Windows/inf/c_system.inf
26162 ./Windows/inf/rtu20w8rt.inf
1808 ./Windows/inf/c_processor.inf
2092 ./Windows/inf/c_cdrom.inf
1172 ./Windows/inf/c_netservice.inf
1680 ./Windows/inf/c_proximity.inf
1470 ./Windows/inf/c_smartcardreader.inf
57832 ./Windows/inf/keyboard.inf
1170 ./Windows/inf/c_netclient.inf
4590 ./Windows/inf/ndisimplatform.inf
1256 ./Windows/inf/c_fdc.inf
9540 ./Windows/inf/puwk.inf
3508 ./Windows/inf/swenum.inf
1106 ./Windows/inf/c_ports.inf
3716 ./Windows/inf/netmscli.inf
152918 ./Windows/inf/setupapi.offline.log
952 ./Windows/inf/c_mtd.inf
1100 ./Windows/inf/c_usb.inf
2322 ./Windows/inf/c_monitor.inf
16322 ./Windows/inf/netrast.inf
5210 ./Windows/inf/rspndr.inf
38996 ./Windows/inf/nettcpip.inf
29318 ./Windows/inf/defltwk.inf
1200 ./Windows/inf/c_volsnap.inf
24512 ./Windows/inf/netrasa.inf
3258 ./Windows/inf/c_tapedrive.inf
1172 ./Windows/inf/c_mcx.inf
1000 ./Windows/inf/c_avc.inf
3674 ./Windows/inf/volmgr.inf
62369 ./Windows/inf/apps.inf
1336 ./Windows/inf/c_nettrans.inf
4012 ./Windows/inf/ndisuio.inf
1948 ./Windows/inf/volume.inf
2640 ./Windows/inf/c_swdevice.inf
2818 ./Windows/inf/c_display.inf
4130 ./Windows/inf/acpi.inf
59706 ./Windows/inf/scsidev.inf
3140 ./Windows/inf/wmiacpi.inf
5284 ./Windows/inf/netrass.inf
1348 ./Windows/inf/c_scsiadapter.inf
1790 ./Windows/inf/c_usbdevice.inf
18426 ./Windows/inf/secrecs.inf
1140 ./Windows/inf/c_volume.inf
10614 ./Windows/inf/usbhub3.inf
2534 ./Windows/inf/battery.inf
37890 ./Windows/inf/dwup.inf
482944 ./Windows/inf/machine.inf
4240 ./Windows/inf/uaspstor.inf
10198 ./Windows/inf/hidserv.inf
4964 ./Windows/inf/hidi2c.inf
12852 ./Windows/inf/tpm.inf
2380 ./Windows/inf/mf.inf
20824 ./Windows/inf/cpu.inf
3158 ./Windows/inf/vdrvroot.inf
1546 ./Windows/inf/c_sslaccel.inf
952 ./Windows/inf/c_smartcard.inf
1002 ./Windows/inf/c_pcmcia.inf
1052 ./Windows/inf/c_extension.inf
5220 ./Windows/inf/lltdio.inf
5730 ./Windows/inf/netloop.inf
954 ./Windows/inf/c_dot4.inf
1464 ./Windows/inf/c_mouse.inf
5168 ./Windows/fonts/vgaoem.fon
185378 ./Windows/system32/C_20003.NLS
66082 ./Windows/system32/C_1026.NLS
66082 ./Windows/system32/C_1146.NLS
54120 ./Windows/system32/kdusb.dll
196642 ./Windows/system32/C_950.NLS
66082 ./Windows/system32/C_1147.NLS
222720 ./Windows/system32/C_G18030.DLL
173602 ./Windows/system32/C_20002.NLS
180258 ./Windows/system32/C_20000.NLS
66082 ./Windows/system32/C_1145.NLS
66594 ./Windows/system32/C_775.NLS
66082 ./Windows/system32/C_1144.NLS
186402 ./Windows/system32/C_20001.NLS
11776 ./Windows/system32/C_IS2022.DLL
187938 ./Windows/system32/C_20005.NLS
66082 ./Windows/system32/C_1140.NLS
16920 ./Windows/system32/HalExtPL310.dll
66082 ./Windows/system32/C_1141.NLS
180258 ./Windows/system32/C_20004.NLS
66082 ./Windows/system32/C_20833.NLS
66082 ./Windows/system32/C_1143.NLS
66082 ./Windows/system32/C_1142.NLS
207552 ./Windows/system32/hal.dll
66082 ./Windows/system32/C_21866.NLS
66594 ./Windows/system32/C_852.NLS
66082 ./Windows/system32/C_1253.NLS
66082 ./Windows/system32/C_10000.NLS
162850 ./Windows/system32/C_932.NLS
66082 ./Windows/system32/C_10029.NLS
162850 ./Windows/system32/C_10001.NLS
66082 ./Windows/system32/c_28603.nls
66082 ./Windows/system32/C_20277.NLS
66082 ./Windows/system32/C_1252.NLS
66082 ./Windows/system32/C_1250.NLS
139810 ./Windows/system32/C_20261.NLS
173602 ./Windows/system32/C_20936.NLS
177698 ./Windows/system32/C_10003.NLS
66082 ./Windows/system32/C_10017.NLS
66082 ./Windows/system32/C_500.NLS
66082 ./Windows/system32/C_20880.NLS
23400 ./Windows/system32/BOOTVID.DLL
195618 ./Windows/system32/C_10002.NLS
66082 ./Windows/system32/C_1047.NLS
66082 ./Windows/system32/C_1251.NLS
66594 ./Windows/system32/C_850.NLS
66082 ./Windows/system32/C_1255.NLS
66082 ./Windows/system32/C_10006.NLS
66082 ./Windows/system32/C_28599.NLS
66082 ./Windows/system32/C_20106.NLS
66082 ./Windows/system32/C_21027.NLS
66082 ./Windows/system32/C_20107.NLS
66082 ./Windows/system32/C_28598.NLS
66082 ./Windows/system32/C_10007.NLS
180770 ./Windows/system32/C_20932.NLS
66082 ./Windows/system32/C_1254.NLS
66082 ./Windows/system32/C_28605.NLS
66594 ./Windows/system32/C_855.NLS
66594 ./Windows/system32/C_869.NLS
66594 ./Windows/system32/C_857.NLS
66082 ./Windows/system32/C_1256.NLS
66082 ./Windows/system32/C_20273.NLS
66082 ./Windows/system32/C_20924.NLS
66082 ./Windows/system32/C_10005.NLS
66082 ./Windows/system32/C_20105.NLS
66082 ./Windows/system32/C_21025.NLS
196642 ./Windows/system32/C_936.NLS
4672 ./Windows/system32/mcupdate.dll
66082 ./Windows/system32/C_10004.NLS
66082 ./Windows/system32/C_10010.NLS
66082 ./Windows/system32/C_1257.NLS
66082 ./Windows/system32/C_20280.NLS
66082 ./Windows/system32/C_10021.NLS
66082 ./Windows/system32/C_28596.NLS
66082 ./Windows/system32/C_708.NLS
66594 ./Windows/system32/C_720.NLS
5219688 ./Windows/system32/ntoskrnl.exe
66082 ./Windows/system32/C_20108.NLS
66082 ./Windows/system32/C_28597.NLS
173602 ./Windows/system32/C_10008.NLS
66594 ./Windows/system32/C_866.NLS
66594 ./Windows/system32/C_864.NLS
66082 ./Windows/system32/C_20297.NLS
66082 ./Windows/system32/C_870.NLS
66594 ./Windows/system32/C_858.NLS
66082 ./Windows/system32/C_28595.NLS
66594 ./Windows/system32/C_737.NLS
66082 ./Windows/system32/C_28594.NLS
66082 ./Windows/system32/C_20269.NLS
66082 ./Windows/system32/C_1258.NLS
66594 ./Windows/system32/C_865.NLS
14184 ./Windows/system32/kd.dll
66594 ./Windows/system32/C_861.NLS
66082 ./Windows/system32/C_875.NLS
9926 ./Windows/system32/l_intl.nls
66082 ./Windows/system32/C_20866.NLS
66082 ./Windows/system32/C_20127.NLS
66082 ./Windows/system32/C_28591.NLS
70504 ./Windows/system32/apisetschema.dll
66082 ./Windows/system32/C_20278.NLS
66594 ./Windows/system32/C_874.NLS
66594 ./Windows/system32/C_860.NLS
66082 ./Windows/system32/C_20285.NLS
66594 ./Windows/system32/C_862.NLS
66082 ./Windows/system32/C_20905.NLS
66082 ./Windows/system32/C_28593.NLS
66082 ./Windows/system32/C_20871.NLS
66082 ./Windows/system32/C_28592.NLS
66082 ./Windows/system32/C_20290.NLS
66594 ./Windows/system32/C_863.NLS
66082 ./Windows/system32/C_20284.NLS
66082 ./Windows/system32/C_10081.NLS
66082 ./Windows/system32/C_10082.NLS
66082 ./Windows/system32/C_20424.NLS
52584 ./Windows/system32/PSHED.DLL
66594 ./Windows/system32/C_437.NLS
177698 ./Windows/system32/C_20949.NLS
66082 ./Windows/system32/C_1149.NLS
66082 ./Windows/system32/C_037.NLS
66082 ./Windows/system32/C_20420.NLS
66082 ./Windows/system32/C_1148.NLS
66082 ./Windows/system32/C_20838.NLS
66082 ./Windows/system32/C_10079.NLS
421096 ./Windows/system32/ci.dll
196642 ./Windows/system32/C_949.NLS
66082 ./Windows/system32/C_20423.NLS
189986 ./Windows/system32/C_1361.NLS
21864 ./Windows/system32/kdcom.dll
18280 ./Windows/Boot/Resources/bootres.dll
1870 ./Windows/Boot/PXE/WdsConfig.inf
647528 ./Windows/Boot/PXE/wdsmgfw.efi
36020 ./Windows/Boot/Fonts/segmono_boot.ttf
77404 ./Windows/Boot/Fonts/segoe_slboot.ttf
47452 ./Windows/Boot/Fonts/wgl4_boot.ttf
761704 ./Windows/Boot/EFI/bootmgfw.efi
4247 ./Windows/Boot/EFI/boot.stl
759656 ./Windows/Boot/EFI/bootmgr.efi
1820 ./Windows/inf/RemoteAccess/rasctrnm.h
295272 ./Windows/system32/Drivers/netio.sys
25088 ./Windows/system32/Drivers/mouhid.sys
54272 ./Windows/system32/Drivers/mpsdrv.sys
209408 ./Windows/system32/Drivers/mrxsmb10.sys
317952 ./Windows/system32/Drivers/mrxsmb.sys
288256 ./Windows/system32/Drivers/rdbss.sys
1769320 ./Windows/system32/Drivers/tcpip.sys
95600 ./Windows/system32/Drivers/EhStorTcgDrv.sys
65536 ./Windows/system32/Drivers/raspppoe.sys
57192 ./Windows/system32/Drivers/crashdmp.sys
24064 ./Windows/system32/Drivers/asyncmac.sys
77672 ./Windows/system32/Drivers/pdc.sys
99688 ./Windows/system32/Drivers/USBSTOR.SYS
24424 ./Windows/system32/Drivers/uefi.sys
66408 ./Windows/system32/Drivers/fileinfo.sys
444416 ./Windows/system32/Drivers/afd.sys
36200 ./Windows/system32/Drivers/filetrace.sys
71528 ./Windows/system32/Drivers/partmgr.sys
96104 ./Windows/system32/Drivers/usbccgp.sys
369520 ./Windows/system32/Drivers/usbport.sys
278888 ./Windows/system32/Drivers/FWPKCLNT.SYS
273768 ./Windows/system32/Drivers/volmgrx.sys
173416 ./Windows/system32/Drivers/fastfat.sys
32768 ./Windows/system32/Drivers/umbus.sys
118640 ./Windows/system32/Drivers/cdrom.sys
75624 ./Windows/system32/Drivers/disk.sys
65904 ./Windows/system32/Drivers/sdstor.sys
25600 ./Windows/system32/Drivers/CmBatt.sys
14848 ./Windows/system32/Drivers/rasacd.sys
98664 ./Windows/system32/Drivers/tm.sys
62312 ./Windows/system32/Drivers/EhStorClass.sys
82432 ./Windows/system32/Drivers/hidclass.sys
27648 ./Windows/system32/Drivers/kbdhid.sys
56688 ./Windows/system32/Drivers/SerCx.sys
27496 ./Windows/system32/Drivers/fs_rec.sys
97280 ./Windows/system32/Drivers/dfsc.sys
44544 ./Windows/system32/Drivers/watchdog.sys
41832 ./Windows/system32/Drivers/WdfLdr.sys
150888 ./Windows/system32/Drivers/ksecpkg.sys
143872 ./Windows/system32/Drivers/ndiswan.sys
7680 ./Windows/system32/Drivers/mshidkmdf.sys
57200 ./Windows/system32/Drivers/SpbCx.sys
40448 ./Windows/system32/Drivers/BasicDisplay.sys
20328 ./Windows/system32/Drivers/tbs.sys
57192 ./Windows/system32/Drivers/wimfsf.sys
34152 ./Windows/system32/Drivers/werkernel.sys
9216 ./Windows/system32/Drivers/acpitime.sys
265576 ./Windows/system32/Drivers/fltMgr.sys
13312 ./Windows/system32/Drivers/Dmpusbstor.sys
158208 ./Windows/system32/Drivers/exfat.sys
43368 ./Windows/system32/Drivers/pcw.sys
161128 ./Windows/system32/Drivers/UCX01000.SYS
148840 ./Windows/system32/Drivers/VerifierExt.sys
8704 ./Windows/system32/Drivers/mspclock.sys
34152 ./Windows/system32/Drivers/ramdisk.sys
14336 ./Windows/system32/Drivers/NdisVirtualBus.sys
23552 ./Windows/system32/Drivers/hidusb.sys
440680 ./Windows/system32/Drivers/fvevol.sys
8704 ./Windows/system32/Drivers/mspqm.sys
194928 ./Windows/system32/Drivers/sdbus.sys
28008 ./Windows/system32/Drivers/wimmount.sys
252264 ./Windows/system32/Drivers/clfs.sys
67584 ./Windows/system32/Drivers/rassstp.sys
16896 ./Windows/system32/Drivers/ws2ifsl.sys
62120 ./Windows/system32/Drivers/dumpfve.sys
248680 ./Windows/system32/Drivers/USBXHCI.SYS
302440 ./Windows/system32/Drivers/usbhub.sys
51200 ./Windows/system32/Drivers/ndproxy.sys
22376 ./Windows/system32/Drivers/WppRecorder.sys
244584 ./Windows/system32/Drivers/volsnap.sys
569192 ./Windows/system32/Drivers/Wdf01000.sys
25088 ./Windows/system32/Drivers/msfs.sys
5632 ./Windows/system32/Drivers/null.sys
28160 ./Windows/system32/Drivers/BasicRender.sys
18432 ./Windows/system32/Drivers/smclib.sys
17920 ./Windows/system32/Drivers/mcd.sys
39272 ./Windows/system32/Drivers/condrv.sys
39936 ./Windows/system32/Drivers/videoprt.sys
9216 ./Windows/system32/Drivers/acpipagr.sys
235008 ./Windows/system32/Drivers/udfs.sys
111472 ./Windows/system32/Drivers/msgpioclx.sys
314728 ./Windows/system32/Drivers/dxgmms1.sys
204288 ./Windows/system32/Drivers/netbt.sys
73072 ./Windows/system32/Drivers/usbehci.sys
57192 ./Windows/system32/Drivers/mup.sys
67584 ./Windows/system32/Drivers/wanarp.sys
47472 ./Windows/system32/Drivers/kbdclass.sys
80232 ./Windows/system32/Drivers/sacdrv.sys
78848 ./Windows/system32/Drivers/raspptp.sys
65024 ./Windows/system32/Drivers/IPMIDrv.sys
388456 ./Windows/system32/Drivers/vhdmp.sys
44032 ./Windows/system32/Drivers/npfs.sys
407016 ./Windows/system32/Drivers/cng.sys
42856 ./Windows/system32/Drivers/mouclass.sys
170856 ./Windows/system32/Drivers/msrpc.sys
1484136 ./Windows/system32/Drivers/ntfs.sys
188784 ./Windows/system32/Drivers/pci.sys
9728 ./Windows/system32/Drivers/mstee.sys
173568 ./Windows/system32/Drivers/srvnet.sys
10752 ./Windows/system32/Drivers/umpass.sys
79720 ./Windows/system32/Drivers/ksecdd.sys
198656 ./Windows/system32/Drivers/ks.sys
306176 ./Windows/system32/Drivers/srv.sys
77672 ./Windows/system32/Drivers/mountmgr.sys
1246568 ./Windows/system32/Drivers/dxgkrnl.sys
126312 ./Windows/system32/Drivers/dumpsd.sys
69632 ./Windows/system32/Drivers/cdfs.sys
31592 ./Windows/system32/Drivers/mssmbios.sys
12288 ./Windows/system32/Drivers/MTConfig.sys
26624 ./Windows/system32/Drivers/hidparse.sys
264552 ./Windows/system32/Drivers/Classpnp.sys
60776 ./Windows/system32/Drivers/volmgr.sys
737128 ./Windows/system32/Drivers/ndis.sys
49664 ./Windows/system32/Drivers/ndisuio.sys
289640 ./Windows/system32/Drivers/storport.sys
26624 ./Windows/system32/Drivers/nsiproxy.sys
80896 ./Windows/system32/Drivers/tdx.sys
79360 ./Windows/system32/Drivers/rasl2tp.sys
516608 ./Windows/system32/Drivers/srv2.sys
17264 ./Windows/system32/Drivers/swenum.sys
34664 ./Windows/system32/Drivers/vdrvroot.sys
11776 ./Windows/system32/Drivers/mskssrv.sys
3 ./Windows/system32/Drivers/MsftWdf_Kernel_01013_Inbox_Critical.Wdf
24576 ./Windows/system32/Drivers/fxppm.sys
76136 ./Windows/system32/Drivers/fbwf.sys
74752 ./Windows/system32/Drivers/bowser.sys
24936 ./Windows/system32/Drivers/usbd.sys
37376 ./Windows/system32/Drivers/netbios.sys
34152 ./Windows/system32/Drivers/battc.sys
17768 ./Windows/system32/Drivers/wmilib.sys
23552 ./Windows/system32/Drivers/tdi.sys
67432 ./Windows/system32/Drivers/acpiex.sys
31592 ./Windows/system32/Drivers/Dumpata.sys
372072 ./Windows/system32/Drivers/acpi.sys
14336 ./Windows/system32/Drivers/wmiacpi.sys
47976 ./Windows/system32/Drivers/fsdepends.sys
34664 ./Windows/system32/Drivers/Diskdump.sys
150016 ./Windows/system32/Drivers/mrxsmb20.sys
74240 ./Windows/system32/Drivers/agilevpn.sys
362352 ./Windows/system32/Drivers/USBHUB3.SYS
57200 ./Windows/system32/Drivers/uaspstor.sys
32256 ./Windows/system32/Drivers/hidi2c.sys
133488 ./Windows/system32/Drivers/tpm.sys
766024 ./Windows/system32/Boot/winload.efi
524288 ./Windows/system32/config/SAM{28f53381-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
262144 ./Windows/system32/config/BCD-Template
0 ./Windows/system32/config/DRIVERS.LOG2
0 ./Windows/system32/config/BBI.LOG1
524288 ./Windows/system32/config/SOFTWARE{28f5337d-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
0 ./Windows/system32/config/SECURITY.LOG
0 ./Windows/system32/config/DEFAULT.LOG
262144 ./Windows/system32/config/DRIVERS
524288 ./Windows/system32/config/ELAM{28f5338f-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
8192 ./Windows/system32/config/SAM
524288 ./Windows/system32/config/BBI{28f5338d-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
0 ./Windows/system32/config/COMPONENTS.LOG2
8192 ./Windows/system32/config/SAM.LOG1
524288 ./Windows/system32/config/SECURITY{28f53383-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
524288 ./Windows/system32/config/DRIVERS{36b7921c-0af5-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
0 ./Windows/system32/config/SOFTWARE.LOG
8192 ./Windows/system32/config/SECURITY
524288 ./Windows/system32/config/DRIVERS{36b7921c-0af5-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
524288 ./Windows/system32/config/SECURITY{28f53383-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
65536 ./Windows/system32/config/SAM{28f53381-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
524288 ./Windows/system32/config/BBI{28f5338d-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
0 ./Windows/system32/config/DEFAULT.LOG2
0 ./Windows/system32/config/ELAM.LOG2
164 ./Windows/system32/config/FP
524288 ./Windows/system32/config/ELAM{28f5338f-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
0 ./Windows/system32/config/COMPONENTS.LOG
8192 ./Windows/system32/config/SECURITY.LOG1
524288 ./Windows/system32/config/SOFTWARE{28f5337d-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
262144 ./Windows/system32/config/DEFAULT
0 ./Windows/system32/config/SOFTWARE.LOG2
65536 ./Windows/system32/config/DEFAULT{28f53387-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
524288 ./Windows/system32/config/SAM{28f53381-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
8192 ./Windows/system32/config/ELAM
65536 ./Windows/system32/config/SECURITY{28f53383-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
0 ./Windows/system32/config/SYSTEM.LOG2
5767168 ./Windows/system32/config/SOFTWARE
524288 ./Windows/system32/config/DEFAULT{28f53387-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
65536 ./Windows/system32/config/SYSTEM{28f5337f-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
3145728 ./Windows/system32/config/SYSTEM
524288 ./Windows/system32/config/SYSTEM{28f5337f-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
6553600 ./Windows/system32/config/COMPONENTS
65536 ./Windows/system32/config/ELAM{28f5338f-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
0 ./Windows/system32/config/BBI.LOG2
20480 ./Windows/system32/config/DRIVERS.LOG1
65536 ./Windows/system32/config/COMPONENTS{28f53385-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
0 ./Windows/system32/config/SAM.LOG2
65536 ./Windows/system32/config/DRIVERS{36b7921c-0af5-11e3-93f4-90b11c2eeea3}.TM.blf
0 ./Windows/system32/config/SYSTEM.LOG
524288 ./Windows/system32/config/COMPONENTS{28f53385-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
147456 ./Windows/system32/config/COMPONENTS.LOG1
524288 ./Windows/system32/config/COMPONENTS{28f53385-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
65536 ./Windows/system32/config/SOFTWARE{28f5337d-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
8192 ./Windows/system32/config/BBI
0 ./Windows/system32/config/ELAM.LOG1
24576 ./Windows/system32/config/DEFAULT.LOG1
65536 ./Windows/system32/config/BBI{28f5338d-0af3-11e3-93f4-90b11c2eeea3}.TM.blf
905216 ./Windows/system32/config/SOFTWARE.LOG1
0 ./Windows/system32/config/SECURITY.LOG2
524288 ./Windows/system32/config/SYSTEM{28f5337f-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
118784 ./Windows/system32/config/SYSTEM.LOG1
524288 ./Windows/system32/config/DEFAULT{28f53387-0af3-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
11624 ./Windows/Boot/Resources/en-US/bootres.dll.mui
3170304 ./Windows/Boot/DVD/EFI/boot.sdi
262144 ./Windows/Boot/DVD/EFI/BCD
32104 ./Windows/Boot/PXE/ko-KR/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/pt-BR/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/it-IT/wdsmgfw.efi.mui
34152 ./Windows/Boot/PXE/sv-SE/wdsmgfw.efi.mui
34152 ./Windows/Boot/PXE/en-US/wdsmgfw.efi.mui
31080 ./Windows/Boot/PXE/zh-HK/wdsmgfw.efi.mui
34664 ./Windows/Boot/PXE/fi-FI/wdsmgfw.efi.mui
34152 ./Windows/Boot/PXE/tr-TR/wdsmgfw.efi.mui
35688 ./Windows/Boot/PXE/fr-FR/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/de-DE/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/pl-PL/wdsmgfw.efi.mui
34152 ./Windows/Boot/PXE/da-DK/wdsmgfw.efi.mui
35688 ./Windows/Boot/PXE/el-GR/wdsmgfw.efi.mui
35184 ./Windows/Boot/PXE/es-ES/wdsmgfw.efi.mui
34664 ./Windows/Boot/PXE/ru-RU/wdsmgfw.efi.mui
35688 ./Windows/Boot/PXE/hu-HU/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/nl-NL/wdsmgfw.efi.mui
32104 ./Windows/Boot/PXE/ja-JP/wdsmgfw.efi.mui
31080 ./Windows/Boot/PXE/zh-CN/wdsmgfw.efi.mui
34664 ./Windows/Boot/PXE/cs-CZ/wdsmgfw.efi.mui
35176 ./Windows/Boot/PXE/pt-PT/wdsmgfw.efi.mui
31080 ./Windows/Boot/PXE/zh-TW/wdsmgfw.efi.mui
34152 ./Windows/Boot/PXE/nb-NO/wdsmgfw.efi.mui
76656 ./Windows/Boot/EFI/sr-Latn-RS/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/sr-Latn-RS/bootmgfw.efi.mui
75120 ./Windows/Boot/EFI/tr-TR/bootmgr.efi.mui
75120 ./Windows/Boot/EFI/tr-TR/bootmgfw.efi.mui
75624 ./Windows/Boot/EFI/lt-LT/bootmgr.efi.mui
75632 ./Windows/Boot/EFI/lt-LT/bootmgfw.efi.mui
78696 ./Windows/Boot/EFI/fr-FR/bootmgr.efi.mui
78696 ./Windows/Boot/EFI/fr-FR/bootmgfw.efi.mui
78696 ./Windows/Boot/EFI/de-DE/bootmgr.efi.mui
78696 ./Windows/Boot/EFI/de-DE/bootmgfw.efi.mui
77672 ./Windows/Boot/EFI/pl-PL/bootmgr.efi.mui
77672 ./Windows/Boot/EFI/pl-PL/bootmgfw.efi.mui
75624 ./Windows/Boot/EFI/da-DK/bootmgr.efi.mui
75624 ./Windows/Boot/EFI/da-DK/bootmgfw.efi.mui
79720 ./Windows/Boot/EFI/el-GR/bootmgr.efi.mui
79728 ./Windows/Boot/EFI/el-GR/bootmgfw.efi.mui
77168 ./Windows/Boot/EFI/es-ES/bootmgr.efi.mui
77160 ./Windows/Boot/EFI/es-ES/bootmgfw.efi.mui
76648 ./Windows/Boot/EFI/ru-RU/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/ru-RU/bootmgfw.efi.mui
75112 ./Windows/Boot/EFI/lv-LV/bootmgr.efi.mui
75112 ./Windows/Boot/EFI/lv-LV/bootmgfw.efi.mui
76656 ./Windows/Boot/EFI/sr-Latn-CS/bootmgr.efi.mui
76656 ./Windows/Boot/EFI/sr-Latn-CS/bootmgfw.efi.mui
74608 ./Windows/Boot/EFI/et-EE/bootmgr.efi.mui
74600 ./Windows/Boot/EFI/et-EE/bootmgfw.efi.mui
73584 ./Windows/Boot/EFI/en-GB/bootmgr.efi.mui
73576 ./Windows/Boot/EFI/en-GB/bootmgfw.efi.mui
78184 ./Windows/Boot/EFI/hu-HU/bootmgr.efi.mui
78192 ./Windows/Boot/EFI/hu-HU/bootmgfw.efi.mui
77672 ./Windows/Boot/EFI/nl-NL/bootmgr.efi.mui
77672 ./Windows/Boot/EFI/nl-NL/bootmgfw.efi.mui
67432 ./Windows/Boot/EFI/ja-JP/bootmgr.efi.mui
67432 ./Windows/Boot/EFI/ja-JP/bootmgfw.efi.mui
63848 ./Windows/Boot/EFI/zh-CN/bootmgr.efi.mui
63856 ./Windows/Boot/EFI/zh-CN/bootmgfw.efi.mui
75624 ./Windows/Boot/EFI/ro-RO/bootmgr.efi.mui
75632 ./Windows/Boot/EFI/ro-RO/bootmgfw.efi.mui
76136 ./Windows/Boot/EFI/sl-SI/bootmgr.efi.mui
76136 ./Windows/Boot/EFI/sl-SI/bootmgfw.efi.mui
73576 ./Windows/Boot/EFI/qps-ploc/bootmgr.efi.mui
73576 ./Windows/Boot/EFI/qps-ploc/bootmgfw.efi.mui
76136 ./Windows/Boot/EFI/cs-CZ/bootmgr.efi.mui
76136 ./Windows/Boot/EFI/cs-CZ/bootmgfw.efi.mui
76136 ./Windows/Boot/EFI/hr-HR/bootmgr.efi.mui
76136 ./Windows/Boot/EFI/hr-HR/bootmgfw.efi.mui
76648 ./Windows/Boot/EFI/pt-PT/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/pt-PT/bootmgfw.efi.mui
63856 ./Windows/Boot/EFI/zh-TW/bootmgr.efi.mui
63848 ./Windows/Boot/EFI/zh-TW/bootmgfw.efi.mui
75112 ./Windows/Boot/EFI/nb-NO/bootmgr.efi.mui
75112 ./Windows/Boot/EFI/nb-NO/bootmgfw.efi.mui
66920 ./Windows/Boot/EFI/ko-KR/bootmgr.efi.mui
66920 ./Windows/Boot/EFI/ko-KR/bootmgfw.efi.mui
76136 ./Windows/Boot/EFI/pt-BR/bootmgr.efi.mui
76136 ./Windows/Boot/EFI/pt-BR/bootmgfw.efi.mui
76648 ./Windows/Boot/EFI/it-IT/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/it-IT/bootmgfw.efi.mui
76136 ./Windows/Boot/EFI/sv-SE/bootmgr.efi.mui
76136 ./Windows/Boot/EFI/sv-SE/bootmgfw.efi.mui
73576 ./Windows/Boot/EFI/en-US/bootmgr.efi.mui
73576 ./Windows/Boot/EFI/en-US/bootmgfw.efi.mui
76656 ./Windows/Boot/EFI/uk-UA/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/uk-UA/bootmgfw.efi.mui
76648 ./Windows/Boot/EFI/sk-SK/bootmgr.efi.mui
76656 ./Windows/Boot/EFI/sk-SK/bootmgfw.efi.mui
63856 ./Windows/Boot/EFI/zh-HK/bootmgr.efi.mui
63848 ./Windows/Boot/EFI/zh-HK/bootmgfw.efi.mui
76656 ./Windows/Boot/EFI/fi-FI/bootmgr.efi.mui
76648 ./Windows/Boot/EFI/fi-FI/bootmgfw.efi.mui
77160 ./Windows/Boot/EFI/bg-BG/bootmgr.efi.mui
77160 ./Windows/Boot/EFI/bg-BG/bootmgfw.efi.mui
6918 ./Windows/inf/RemoteAccess/0000/rasctrs.ini
6918 ./Windows/inf/RemoteAccess/0409/rasctrs.ini
296742 ./Windows/inf/PERFLIB/0000/perfi.dat
296742 ./Windows/inf/PERFLIB/0000/perfh.dat
33362 ./Windows/inf/PERFLIB/0000/perfc.dat
33362 ./Windows/inf/PERFLIB/0000/perfd.dat
296742 ./Windows/inf/PERFLIB/0409/perfi.dat
296742 ./Windows/inf/PERFLIB/0409/perfh.dat
33362 ./Windows/inf/PERFLIB/0409/perfc.dat
33362 ./Windows/inf/PERFLIB/0409/perfd.dat
3683 ./Windows/system32/Drivers/etc/lmhosts.sam
1358 ./Windows/system32/Drivers/etc/protocol
407 ./Windows/system32/Drivers/etc/networks
824 ./Windows/system32/Drivers/etc/hosts
17463 ./Windows/system32/Drivers/etc/services
4096 ./Windows/system32/Drivers/en-US/spbcx.sys.mui
4608 ./Windows/system32/Drivers/en-US/kbdclass.sys.mui
21504 ./Windows/system32/Drivers/en-US/fvevol.sys.mui
2048 ./Windows/system32/Drivers/en-US/ks.sys.mui
5120 ./Windows/system32/Drivers/en-US/vdrvroot.sys.mui
2560 ./Windows/system32/Drivers/en-US/volmgrx.sys.mui
2560 ./Windows/system32/Drivers/en-US/wfplwfs.sys.mui
8192 ./Windows/system32/Drivers/en-US/EhStorTcgDrv.sys.mui
13312 ./Windows/system32/Drivers/en-US/vhdmp.sys.mui
3072 ./Windows/system32/Drivers/en-US/sdstor.sys.mui
3584 ./Windows/system32/Drivers/en-US/sercx.sys.mui
5632 ./Windows/system32/Drivers/en-US/dumpsd.sys.mui
20480 ./Windows/system32/Drivers/en-US/USBHUB3.SYS.mui
17408 ./Windows/system32/Drivers/en-US/sacdrv.sys.mui
10240 ./Windows/system32/Drivers/en-US/acpi.sys.mui
8192 ./Windows/system32/Drivers/en-US/pci.sys.mui
3072 ./Windows/system32/Drivers/en-US/umbus.sys.mui
61440 ./Windows/system32/Drivers/en-US/srv2.sys.mui
5632 ./Windows/system32/Drivers/en-US/rdbss.sys.mui
2560 ./Windows/system32/Drivers/en-US/mshidkmdf.sys.mui
14336 ./Windows/system32/Drivers/en-US/usbhub.sys.mui
2048 ./Windows/system32/Drivers/en-US/pdc.sys.mui
8192 ./Windows/system32/Drivers/en-US/tpm.sys.mui
7680 ./Windows/system32/Drivers/en-US/battc.sys.mui
5120 ./Windows/system32/Drivers/en-US/fltmgr.sys.mui
2560 ./Windows/system32/Drivers/en-US/kbdhid.sys.mui
14848 ./Windows/system32/Drivers/en-US/USBXHCI.SYS.mui
3584 ./Windows/system32/Drivers/en-US/hidi2c.sys.mui
5632 ./Windows/system32/Drivers/en-US/sdbus.sys.mui
2048 ./Windows/system32/Drivers/en-US/ws2ifsl.sys.mui
57856 ./Windows/system32/Drivers/en-US/ndis.sys.mui
2560 ./Windows/system32/Drivers/en-US/mouhid.sys.mui
3072 ./Windows/system32/Drivers/en-US/usbehci.sys.mui
3072 ./Windows/system32/Drivers/en-US/fbwf.sys.mui
12288 ./Windows/system32/Drivers/en-US/UCX01000.SYS.mui
2560 ./Windows/system32/Drivers/en-US/partmgr.sys.mui
2560 ./Windows/system32/Drivers/en-US/cdrom.sys.mui
86016 ./Windows/system32/Drivers/en-US/tcpip.sys.mui
83456 ./Windows/system32/Drivers/en-US/ntfs.sys.mui
3072 ./Windows/system32/Drivers/en-US/ndisuio.sys.mui
7680 ./Windows/system32/Drivers/en-US/fwpkclnt.sys.mui
4096 ./Windows/system32/Drivers/en-US/mouclass.sys.mui
2560 ./Windows/system32/Drivers/en-US/mountmgr.sys.mui
23552 ./Windows/system32/Drivers/en-US/volsnap.sys.mui
3072 ./Windows/system32/Drivers/en-US/mssmbios.sys.mui
2560 ./Windows/system32/Drivers/en-US/wdf01000.sys.mui
6144 ./Windows/system32/Drivers/en-US/hidclass.sys.mui
5632 ./Windows/system32/Drivers/en-US/disk.sys.mui
2560 ./Windows/system32/Drivers/en-US/MTConfig.sys.mui
55296 ./Windows/system32/Drivers/en-US/mrxsmb.sys.mui
21504 ./Windows/system32/Drivers/en-US/afd.sys.mui
26112 ./Windows/system32/Drivers/en-US/usbport.sys.mui
2560 ./Windows/system32/Drivers/en-US/NdisVirtualBus.sys.mui
2560 ./Windows/system32/Drivers/en-US/USBSTOR.SYS.mui
30056 ./Windows/system32/Boot/en-US/winload.efi.mui
0 ./Windows/system32/config/systemprofile/ntuser.dat.LOG2
65536 ./Windows/system32/config/systemprofile/ntuser.dat{a167cad7-0afe-11e3-93f4-90b11c2eeea3}.TM.blf
12288 ./Windows/system32/config/systemprofile/ntuser.dat.LOG1
524288 ./Windows/system32/config/systemprofile/ntuser.dat{a167cad7-0afe-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000002.regtrans-ms
524288 ./Windows/system32/config/systemprofile/ntuser.dat{a167cad7-0afe-11e3-93f4-90b11c2eeea3}.TMContainer00000000000000000001.regtrans-ms
262144 ./Windows/system32/config/systemprofile/ntuser.dat
1474560 ./Windows/Boot/DVD/EFI/en-US/efisys_noprompt.bin
1474560 ./Windows/Boot/DVD/EFI/en-US/efisys.bin

## win8 VHD contents
930656 inner_win8/hvloader.efi
129 inner_win8/$RECYCLE.BIN/desktop.ini
512 inner_win8/System Volume Information/FVE2.{aff97bac-a69b-45da-aba1-2cfbce434750}.1
65536 inner_win8/System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.1
65536 inner_win8/System Volume Information/FVE2.{da392a22-cae0-4f0f-9a30-b8830385d046}
76 inner_win8/System Volume Information/IndexerVolumeGuid
8192 inner_win8/System Volume Information/FVE2.{24e6f0ae-6a00-4f73-984b-75ce9942852d}
512 inner_win8/System Volume Information/FVE2.{aff97bac-a69b-45da-aba1-2cfbce434750}.2
65536 inner_win8/System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.2
65536 inner_win8/System Volume Information/FVE2.{e40ad34d-dae9-4bc7-95bd-b16218c10f72}.3
12 inner_win8/System Volume Information/WPSettings.dat
4504 inner_win8/system32/mcupdate_AuthenticAMD.dll
4504 inner_win8/system32/mcupdate_GenuineIntel.dll

## ARM boot-start drivers
32 7068576 ['acpi.sys', 'acpiex.sys', 'cdrom.sys', 'clfs.sys', 'cng.sys', 'disk.sys', 'EhStorClass.sys', 'EhStorTcgDrv.sys', 'fbwf.sys', 'fileinfo.sys', 'fltMgr.sys', 'fs_rec.sys', 'fvevol.sys', 'ksecdd.sys', 'ksecpkg.sys', 'mountmgr.sys', 'mup.sys', 'ndis.sys', 'partmgr.sys', 'pci.sys', 'pcw.sys', 'pdc.sys', 'ramdisk.sys', 'sacdrv.sys', 'tcpip.sys', 'tpm.sys', 'vdrvroot.sys', 'volmgr.sys', 'volmgrx.sys', 'volsnap.sys', 'Wdf01000.sys', 'wimfsf.sys']
