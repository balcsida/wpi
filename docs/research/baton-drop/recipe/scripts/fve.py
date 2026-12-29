import sys,struct,uuid
f=open(sys.argv[1],'rb').read()
P=int(sys.argv[2],0)
v=f[P:]
g=lambda b:str(uuid.UUID(bytes_le=bytes(b)))
print('VBR',v[:16].hex(),'bps',struct.unpack_from('<H',v,11)[0],'spc',v[13],'total',struct.unpack_from('<I',v,32)[0],v[71:90])
print('guid@160',g(v[160:176]),'offs',[hex(x) for x in struct.unpack_from('<3Q',v,176)])
print('guid@424',g(v[424:440]),'offs',[hex(x) for x in struct.unpack_from('<3Q',v,440)])
offs=struct.unpack_from('<3Q',v,176)
def walk(b,o,end,ind):
    while o+8<=end:
        sz,et,vt,ver=struct.unpack_from('<4H',b,o)
        if sz<8: break
        d=b[o+8:o+sz]
        print(ind+f'@{o:#x} size={sz} entry={et:#x} value={vt:#x} ver={ver}')
        if vt==8:
            prot=struct.unpack_from('<H',d,26)[0]
            print(ind+f'  VMK id={g(d[:16])} hints={struct.unpack_from("<H",d,24)[0]:#x} protection={prot:#06x}')
            walk(b,o+36,o+sz,ind+'    ')
        elif vt==1:
            kt,kf=struct.unpack_from('<HH',d,0)
            print(ind+f'  KEY type={kt:#x} flags={kf:#x} len={len(d)-4} data={d[4:].hex()}')
        elif vt==2: print(ind+'  str',d.decode('utf-16le'))
        elif vt==5:
            print(ind+f'  AESCCM nonce={d[:12].hex()} enc({len(d)-12})={d[12:].hex()[:64]}...')
        elif vt==0xf:
            print(ind+'  offset/size',[hex(x) for x in struct.unpack_from('<2Q',d)])
        else:
            print(ind+'  raw',d.hex()[:200])
        o+=sz
seen=None
for k,o in enumerate(offs):
    h=v[o:o+64]
    sig,size,ver=struct.unpack_from('<8sHH',h)
    encsz,=struct.unpack_from('<Q',h,16); nhs,=struct.unpack_from('<I',h,28)
    vh,=struct.unpack_from('<Q',h,56)
    ds,dv,dh,dc=struct.unpack_from('<4I',v,o+64)
    print(f'\nBLOCK {k} @{o:#x} {sig} size={size} ver={ver} state={h[12:16].hex()} encsize={encsz:#x} hdrsectors={nhs} volhdr@{vh:#x} dataset size={ds} ver={dv} hdr={dh} copy={dc}')
    dsb=v[o+64:o+64+ds]
    if dsb==seen: print('  dataset identical to previous'); continue
    seen=dsb
    print('  volid',g(dsb[16:32]),'nonce',struct.unpack_from('<I',dsb,32)[0],'enc method',hex(struct.unpack_from('<I',dsb,36)[0]))
    walk(dsb,dh,ds,'  ')
    a=o+64+ds
    print('  after dataset (validation):',v[a:a+128].hex())
