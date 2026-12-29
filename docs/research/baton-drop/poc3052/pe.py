import sys,hashlib,pefile
for p in sys.argv[1:]:
    d=open(p,'rb').read(); pe=pefile.PE(data=d)
    o=int.from_bytes(d[0x3c:0x40],'little')
    print(p.split('/')[-1],len(d),'machine',hex(int.from_bytes(d[o+4:o+6],'little')),'subsys',pe.OPTIONAL_HEADER.Subsystem,'sha256',hashlib.sha256(d).hexdigest(),'authentihash',pe_auth if False else '')
    s=pe.OPTIONAL_HEADER.DATA_DIRECTORY[4]; print('certtable',s.VirtualAddress,s.Size)
    # authenticode hash
    opt=o+24; ck=opt+64; dd=opt+(112 if pe.OPTIONAL_HEADER.Magic==0x20b else 96)+32
    h=hashlib.sha256(d[:ck]+d[ck+4:dd]+d[dd+8:s.VirtualAddress or len(d)]+d[(s.VirtualAddress+s.Size) if s.Size else len(d):]).hexdigest()
    print('authenticode-sha256',h)
    if s.Size: open(sys.argv[0]+'.p7','wb').write(d[s.VirtualAddress+8:s.VirtualAddress+s.Size])
