import struct,sys
b=open(sys.argv[1],'rb').read()
cu=struct.unpack_from('<H',b,22)[0]; o=24+16*cu
opt,nb,nr=struct.unpack_from('<IHH',b,o); o+=8; base=o+12*nb+16*nr
def s(a): l=struct.unpack_from('<H',b,base+a)[0]; return b[base+a+2:base+a+2+l].decode('utf-16le')
def oid(x):
    r=[x[0]//40,x[0]%40]; v=0
    for c in x[1:]:
        v=v<<7|c&127
        if not c&128: r.append(v); v=0
    return '.'.join(map(str,r)).replace('1.3.6.1.4.1.311','MS')
def val(name,a):
    a+=base; t=struct.unpack_from('<H',b,a)[0]&0x1f
    if t==2: return hex(struct.unpack_from('<I',b,a+2)[0])
    if t==4:
        n=struct.unpack_from('<H',b,a+6)[0]; return list(struct.unpack_from('<%dI'%n,b,a+8))
    if t==10:
        n=struct.unpack_from('<H',b,a+2)[0]; d=b[a+4:a+4+n]
        if name=='EKUs':
            c=d[0]; p=1; r=[]
            for _ in range(c): r.append(oid(d[p+1:p+1+d[p]])); p+=1+d[p]
            return r
        return d.hex()
    return 'type%d %s'%(t,b[a:a+12].hex())
import collections
K=collections.OrderedDict()
o+=12*nb
for i in range(nr):
    r,k,n,v=struct.unpack_from('<IIII',b,o+16*i); K.setdefault(s(k),{})[s(n)]=val(s(n),v)
print('options %#x'%opt)
for k,v in K.items(): print(k,v)
