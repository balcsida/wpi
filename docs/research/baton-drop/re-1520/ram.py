import re,struct,sys,glob,os
B=sys.argv[1]
b=open(B+'/UEFI.bin','rb').read(); print(len(b),b[:48].hex())
for pat in [rb'uefiplat',rb'[Mm]emory ?[Mm]ap',rb'DDR',rb'0x[0-9A-Fa-f]{8}, *0x[0-9A-Fa-f]{8}',rb'RAM ?[Pp]art',rb'SystemMemory']:
    for m in list(re.finditer(pat,b))[:6]: print(pat,hex(m.start()),b[max(0,m.start()-30):m.start()+80])
U=B+'/uefi/'
for f in sorted(os.listdir(U)):
    d=open(U+f,'rb').read()
    for w in ('utf-16le','latin1'):
        for s in ('RamPartition','MemoryMap','DDR','SystemMemory','TotalMemory','MemorySize','PhysicalMemory','RAM size','SharedIMEM'):
            n=d.count(s.encode(w))
            if n: print(f,w,s,n)
