# minimal read-only regf walker for BCD stores
import sys,struct
names={0x15000007:'truncatememory',0x1500000E:'avoidlowmemory',0x16000048:'nointegritychecks',0x16000049:'testsigning',0x22000023:'bcdfilepath',0x12000002:'path',0x12000004:'description',0x23000003:'default',0x24000001:'displayorder',0x21000001:'osdevice',0x11000001:'device',0x14000006:'inherit',0x24000002:'bootsequence',0x26000202:'?'}
b=open(sys.argv[1],'rb').read()
cell=lambda o:0x1000+o+4
def nk(o):
    c=cell(o); nl=struct.unpack_from('<H',b,c+0x48)[0]; fl=struct.unpack_from('<H',b,c+2)[0]
    n=b[c+0x4c:c+0x4c+nl]; return c,(n.decode('latin1') if fl&0x20 else n.decode('utf-16le'))
def subs(c):
    if struct.unpack_from('<I',b,c+0x14)[0]==0: return
    def lst(o):
        l=cell(o); s=b[l:l+2]; n=struct.unpack_from('<H',b,l+2)[0]
        for i in range(n):
            if s in(b'lf',b'lh'): yield struct.unpack_from('<I',b,l+4+8*i)[0]
            elif s==b'li': yield struct.unpack_from('<I',b,l+4+4*i)[0]
            else: yield from lst(struct.unpack_from('<I',b,l+4+4*i)[0])
    yield from lst(struct.unpack_from('<I',b,c+0x1c)[0])
def vals(c):
    n,l=struct.unpack_from('<II',b,c+0x24)
    for i in range(n):
        v=cell(struct.unpack_from('<I',b,cell(l)+4*i)[0]); nl,dl,do,t=struct.unpack_from('<HIII',b,v+2)
        d=b[v+8:v+8+(dl&0x7fffffff)] if dl&0x80000000 else b[cell(do):cell(do)+dl]
        yield b[v+0x14:v+0x14+nl].decode('latin1'),t,d
root,_=nk(struct.unpack_from('<I',b,0x24)[0])
import uuid,re
names.update({0x16000010:'bootdebug',0x22000002:'systemroot',0x12000005:'locale',0x25000004:'timeout',0x15000007:'truncatememory',0x26000022:'winpe',0x25000020:'nx',0x260000b0:'ems',0x16000040:'advancedoptions',0x26000010:'detecthal',0x250000c2:'bootmenupolicy',0x21000026:'?21000026',0x35000001:'ramdiskimageoffset',0x31000003:'ramdisksdidevice',0x32000004:'ramdisksdipath',0x22000011:'kernel',0x22000012:'dbgtransport',0x26000021:'pae',0x16000009:'recoveryenabled',0x1600000f:'?',0x14000008:'badmemorylist?',0x14000006:'inherit',0x23000006:'resumeobject',0x26000024:'hal?',0x12000030:'loadoptions',0x26000091:'?',0x16000060:'isolatedcontext',0x25000021:'pae'})
def device(d):
    o=['raw '+d.hex()]
    o.append('    addl-options GUID '+str(uuid.UUID(bytes_le=d[:16])))
    def dev(x,ind):
        t,fl,sz,_=struct.unpack_from('<4I',x,0)
        o.append(f'{ind}device type={t} flags={fl:#x} size={sz}')
        body=x[16:sz]
        if t==6 and len(body)>=0x38:
            o.append(f'{ind} partition id/offset={body[:16].hex()} disk-dev-type={struct.unpack_from("<I",body,16)[0]} style={struct.unpack_from("<I",body,20)[0]}(0=GPT,1=MBR) disk sig/guid={body[24:40].hex()}')
        for m in re.finditer(rb'(?:[ -~]\0){3,}',body): o.append(f'{ind} str@{m.start():#x} {m.group().decode("utf-16le")!r}')
    dev(d[16:],'    ')
    return '\n        '.join(o)
for o in subs(root):
    c,n=nk(o)
    if n!='Objects': continue
    for g in subs(c):
        gc,gn=nk(g); print(gn)
        for k in subs(gc):
            kc,kn=nk(k)
            if kn=='Description':
                print('   type',[hex(struct.unpack('<I',d[:4])[0]) for _,_,d in vals(kc)])
            else:
                for e in subs(kc):
                    ec,en=nk(e)
                    for _,t,d in vals(ec):
                        i=int(en,16)
                        if (i>>24)&0xf==1: s=device(d)
                        elif t in(1,7): s=repr(d.decode('utf-16le','replace').rstrip('\0'))
                        else: s=d.hex()
                        print('     ',en,names.get(i,'?'),f'(regtype {t})',s)
