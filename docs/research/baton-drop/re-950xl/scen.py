import struct,pefile,sys
pe=pefile.PE('bin/bootarm.efi'); im=pe.get_memory_mapped_image(); b=pe.OPTIONAL_HEADER.ImageBase
for i in range(10):
    for off,lab in((0x8308,'scenario'),(0x8350,'signertype')):
        a=off+8*i
        l,m,p=struct.unpack_from('<HHI',im,a)
        if 0<l<200 and 0x1000<=p-b<len(im): print(lab,i,im[p-b:p-b+l].decode('utf-16le','replace'))
for rva,n in((0x5e78,12),(0x5e80,12),(0x5e8c,12)):
    l,p=struct.unpack_from('<II',im,rva)[:2]; print(hex(rva),l,hex(p),im[p-b:p-b+l].hex() if 0x1000<=p-b<len(im) else '')
