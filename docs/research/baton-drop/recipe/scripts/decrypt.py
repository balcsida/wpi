# decrypt a clear-key BitLocker AES-CBC (0x8002, no diffuser) volume; CommonCrypto does AES
import sys,struct,ctypes
cc=ctypes.CDLL('/usr/lib/libSystem.B.dylib')
def aes(op,mode,key,data,iv=None):  # op 0 enc 1 dec; mode 0 cbc, 2 ecb(option bit)
    out=ctypes.create_string_buffer(len(data)); n=ctypes.c_size_t()
    r=cc.CCCrypt(op,0,mode,key,ctypes.c_size_t(len(key)),iv,data,ctypes.c_size_t(len(data)),out,ctypes.c_size_t(len(data)),ctypes.byref(n))
    assert r==0; return out.raw
def ccm(key,blob):
    nonce,enc=blob[:12],blob[12:]
    ks=b''.join(aes(0,2,key,b'\x02'+nonce+i.to_bytes(3,'big')) for i in range((len(enc)+15)//16))
    p=bytes(a^b for a,b in zip(enc,ks))
    d=p[16:]; assert struct.unpack_from('<H',d)[0]==len(d),'bad key'
    return d
f=open(sys.argv[1],'rb').read(); P=int(sys.argv[2],0); v=f[P:]
o=struct.unpack_from('<Q',v,176)[0]
ds=v[o+64:o+64+struct.unpack_from('<I',v,o+64)[0]]
def ents(b,s,e):
    while s+8<=e:
        sz,et,vt,_=struct.unpack_from('<4H',b,s)
        if sz<8: break
        yield et,vt,b[s+8:s+sz]; s+=sz
top=list(ents(ds,48,len(ds)))
vmkd=[d for et,vt,d in top if vt==8][0]
n=list(ents(vmkd,28,len(vmkd)))
clear=[d[4:] for _,vt,d in n if vt==1][0]
vmk=ccm(clear,[d for _,vt,d in n if vt==5][0])[12:]
fvd=ccm(vmk,[d for et,vt,d in top if et==3][0]); fvek=fvd[12:]
method=struct.unpack_from('<I',ds,36)[0]; assert method&0xffff==0x8002
key=fvek[:16]
vh,vhsz=[struct.unpack_from('<2Q',d) for et,vt,d in top if vt==0xf][0]
size=struct.unpack_from('<Q',v,o+16)[0]
def dec(phys,n):
    out=bytearray()
    for s in range(phys,phys+n,512):
        iv=aes(0,2,key,s.to_bytes(16,'little'))
        out+=aes(1,0,key,v[s:s+512],iv)
    return out
out=bytearray(size)
# skip never-written (all zero) ciphertext sectors
for s in range(vhsz,size,512):
    if v[s:s+512]!=bytes(512): out[s:s+512]=dec(s,512)
out[:vhsz]=dec(vh,vhsz)
for off in struct.unpack_from('<3Q',v,176): out[off:off+0x10000]=bytes(0x10000)
out[vh:vh+vhsz]=bytes(vhsz)
open(sys.argv[3],'wb').write(out)
