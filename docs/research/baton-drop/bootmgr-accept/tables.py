import sys,struct
sys.path.insert(0,sys.argv[1])
import retool as T
I=T.Img('bootarm')
for a in sys.argv[2:]:
    n,c=a.split(':'); 
    va=I.addr(n); print(n,hex(va))
    for i in range(int(c)):
        w=struct.unpack_from('<I',I.mem,va+4*i-I.base)[0]; print('  +%#x'%(4*i),hex(w),I.nm(w&~1) if I.inimg(w) else '')
