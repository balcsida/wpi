import sys,re,struct,os
R=sys.argv[1]
f=open(R+'/arm/payload.vhd','rb').read()
print('mbr sig',f[440:444].hex())
B=2<<20; print('nonzero 2MiB blocks',sum(1 for i in range(0,len(f)-512,B) if f[i:i+B].count(0)!=len(f[i:i+B])))
for n in ('arm/efi/boot/bootarm.efi','arm/bootmgr.efi','inner/Windows/system32/Boot/winload.efi'):
    b=open(f'{R}/{n}','rb').read()
    print(n,sorted({m.group().decode('utf-16le') for m in re.finditer(rb'(?:[ -~]\0){4,}',b) if re.search(r'(?i)bootmgr\.|bootmgfw|\.vhd|\.nls|apisetschema|boot\.stl|winsipolicy|SiPolicy',m.group().decode('utf-16le'))}))
