import sys,struct,hashlib,subprocess,os,re
p,out=sys.argv[1:3]
b=open(p,'rb').read(); pe=struct.unpack_from('<I',b,0x3c)[0]; opt=pe+24
mach=struct.unpack_from('<H',b,pe+4)[0]; ts=struct.unpack_from('<I',b,pe+8)[0]
print('size',len(b),'machine',hex(mach),'ts',hex(ts),'subsys',hex(struct.unpack_from('<H',b,opt+68)[0]),'dllchar',hex(struct.unpack_from('<H',b,opt+70)[0]))
magic=struct.unpack_from('<H',b,opt)[0]; dd=opt+(96 if magic==0x10b else 112)
va,sz=struct.unpack_from('<II',b,dd+32); print('cert',hex(va),hex(sz),'end==size',va+sz==len(b))
for h in ('sha1','sha256'):
    H=hashlib.new(h); H.update(b[:opt+64]); H.update(b[opt+68:dd+32]); H.update(b[dd+40:va]); H.update(b[va+sz:]); print('authenticode',h,H.hexdigest())
o=va;i=0
while o<va+sz:
    l,r,t=struct.unpack_from('<IHH',b,o); print('entry',i,hex(l),hex(r),hex(t)); open(f'{out}.{i}.p7','wb').write(b[o+8:o+l]); i+=1; o+=(l+7)&~7
