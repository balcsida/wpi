import pefile,sys,struct,glob
for f in sorted(glob.glob(sys.argv[1]+'/*.efi')):
    p=pefile.PE(f); print(f,hex(p.FILE_HEADER.Machine),'ss',p.OPTIONAL_HEADER.Subsystem,'base',hex(p.OPTIONAL_HEADER.ImageBase),'ep',hex(p.OPTIONAL_HEADER.AddressOfEntryPoint))
    print('  ',[(s.Name.rstrip(b'\0').decode(),hex(s.VirtualAddress),hex(s.Misc_VirtualSize),hex(s.PointerToRawData)) for s in p.sections])
    for d in p.DIRECTORY_ENTRY_DEBUG if hasattr(p,'DIRECTORY_ENTRY_DEBUG') else []:
        if d.struct.Type==2:
            e=d.entry; print('  ',e.PdbFileName.rstrip(b'\0').decode(), '%08X%04X%04X%s%X'%(e.Signature_Data1,e.Signature_Data2,e.Signature_Data3,b[24-8:24].hex().upper() if (b:=p.get_data(d.struct.AddressOfRawData,24)) and False else p.get_data(d.struct.AddressOfRawData+12,8).hex().upper(),e.Age))
