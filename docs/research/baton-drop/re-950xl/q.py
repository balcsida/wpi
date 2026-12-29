import sys,struct,pefile
pe=pefile.PE(sys.argv[1]); im=pe.get_memory_mapped_image(); b=pe.OPTIONAL_HEADER.ImageBase
def ustr(va):
    l,m,p=struct.unpack_from('<HHI',im,va-b); return im[p-b:p-b+l].decode('utf-16le')
t=int(sys.argv[2],16); n=int(sys.argv[3])
for i in range(n):
    a=t+24*i; print(hex(a),repr(ustr(a)),'minver %x %x'%struct.unpack_from('<II',im,a-b+8)[::-1],'flags',hex(struct.unpack_from('<I',im,a-b+16)[0]))
for r in pe.DIRECTORY_ENTRY_RESOURCE.entries:
    for e in r.directory.entries:
        for l in e.directory.entries: 
            d=l.data.struct; print('rsrc',r.name or r.id,e.name or e.id,hex(d.OffsetToData),d.Size, im[d.OffsetToData:d.OffsetToData+8].hex())
def ver(p):
    for fi in p.FileInfo:
        for s in fi:
            if s.Key==b'StringFileInfo':
                for st in s.StringTable: print({k.decode():v.decode() for k,v in st.entries.items()})
if hasattr(pe,'FileInfo'): ver(pe)
