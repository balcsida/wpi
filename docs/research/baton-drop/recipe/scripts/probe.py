import sys,struct
f=open(sys.argv[1],'rb').read()
print('size',len(f),'footer',f[-512:-504])
ft=f[-512:]
print('orig',struct.unpack_from('>Q',ft,40)[0],'cur',struct.unpack_from('>Q',ft,48)[0],'type',struct.unpack_from('>I',ft,60)[0])
print('mbr sig',f[510:512].hex())
for i in range(4):
    e=f[446+16*i:462+16*i]
    if any(e): print('part',i,'active',hex(e[0]),'type',hex(e[4]),'lba',struct.unpack_from('<I',e,8)[0],'n',struct.unpack_from('<I',e,12)[0])
if f[512:520]==b'EFI PART':
    lba,n,sz=struct.unpack_from('<QII',f,512+72)
    for i in range(n):
        e=f[lba*512+i*sz:lba*512+(i+1)*sz]
        if any(e[:16]): print('gpt',i,e[:16].hex(),struct.unpack_from('<QQ',e,32))
for m in (b'-FVE-FS-',b'MSWIN4.1',b'NTFS    '):
    i=f.find(m)
    while i>=0:
        print(m,hex(i)); i=f.find(m,i+1)
