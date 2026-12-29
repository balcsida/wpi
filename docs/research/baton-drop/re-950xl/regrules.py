import sys,struct
b=open(sys.argv[1],'rb').read(); cu=struct.unpack_from('<H',b,22)[0]; o=24+16*cu
opt,nb,nr=struct.unpack_from('<IHH',b,o); o+=8; r=o+12*nb; base=r+16*nr
def s(x):
    l=struct.unpack_from('<H',b,base+x)[0]; return b[base+x+2:base+x+2+l].decode('utf-16le','replace')
def v(x):
    p=base+x; t=struct.unpack_from('<H',b,p)[0]; k=t&0x1f; f=t&~0x1f; e=(' cond%#x'%f if f else '')
    if k==0: d=repr(s(x+2))
    elif k==2: d='dword? '+b[p+2:p+18].hex()
    elif k==0xa: n=struct.unpack_from('<H',b,p+2)[0]; d='bin[%d] %s'%(n,b[p+4:p+4+n].hex())
    else: d=b[p+2:p+34].hex()
    return 'type%d%s %s'%(k,e,d)
for i in range(nr):
    h,k,n,x=struct.unpack_from('<4I',b,r+16*i); print('%08x'%h,s(k),'|',s(n),'|',v(x))
