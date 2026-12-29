import sys,struct
f=open(sys.argv[1],'rb').read()
assert f[17*2048+7:17*2048+30]==b'EL TORITO SPECIFICATION'
cat=struct.unpack_from('<I',f,17*2048+71)[0]*2048
for o in range(cat+32,cat+2048,32):
    if f[o]==0x88:
        n,lba=struct.unpack_from('<HI',f,o+6); s=lba*2048
        v=f[s:s+512]; total=struct.unpack_from('<H',v,19)[0] or struct.unpack_from('<I',v,32)[0]
        print('boot image lba',lba,'count',n,'fat bytes',total*512)
        open(sys.argv[2],'wb').write(f[s:s+total*512]); break
