import pefile,glob
for f in sorted(glob.glob('bin/*.efi')):
    p=pefile.PE(f,fast_load=True); print(f,hex(p.FILE_HEADER.Machine),p.OPTIONAL_HEADER.Subsystem)
