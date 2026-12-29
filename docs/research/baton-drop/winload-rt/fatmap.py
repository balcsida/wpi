import struct,sys,os; sys.argv=['x']
exec(open('deps.py').read().split("for i in imps(R+'ntoskrnl.exe')")[0])
d=open('../recipe/dec/fat.img','rb').read()
res=struct.unpack_from('<H',d,14)[0]; fs=struct.unpack_from('<I',d,36)[0]; nf=d[16]; spc=d[13]; root=struct.unpack_from('<I',d,44)[0]
ds=(res+nf*fs)*512; cb=spc*512; F=res*512
def chain(c):
    r=[]
    while 2<=c<0x0ffffff7: r.append(c); c=struct.unpack_from('<I',d,F+4*c)[0]&0x0fffffff
    return r
off=lambda c: ds+(c-2)*cb
files={}; dirs=[]
def walk(c,p):
    ch=chain(c); dirs.extend(ch); b=b''.join(d[off(x):off(x)+cb] for x in ch); lfn=''
    for i in range(0,len(b),32):
        e=b[i:i+32]
        if e[0]==0: break
        if e[0]==0xe5: lfn='';continue
        if e[11]==15:
            lfn=(e[1:11]+e[14:26]+e[28:32]).decode('utf-16le','replace').split('\0')[0]+lfn; continue
        n=lfn or (e[:8].decode('latin1').strip()+('.'+e[8:11].decode('latin1').strip() if e[8:11].strip() else '')); lfn=''
        if n in('.','..') or e[11]&8: continue
        c=struct.unpack_from('<H',e,20)[0]<<16|struct.unpack_from('<H',e,26)[0]
        if e[11]&16: walk(c,p+n.lower()+'/')
        else: files[p+n.lower()]=(struct.unpack_from('<I',e,28)[0],chain(c))
walk(root,'')
print(len(files),'files',sum(v[0] for v in files.values()), 'data start',hex(ds))
core=[k for k in clos(['ntoskrnl.exe','hal.dll','kd.dll'])]+['apisetschema.dll','c_1252.nls','c_437.nls','l_intl.nls']
h=Hive(R+'config/SYSTEM'); D={}
for x in h.subs(h.get('ControlSet001\\Services')):
    v=h.vals(x)
    if v.get('start')==0: D[(os.path.basename((v.get('imagepath') or 'system32/drivers/'+h.name(x)+'.sys').replace('\\','/'))).lower()]=v.get('errorcontrol')
crit=set(clos([k for k,e in D.items() if e==3]))|set(core); allb=set(clos(list(D)))|crit
base={'windows/system32/boot/winload.efi','windows/system32/config/system'}
def path(n):
    for p in ('windows/system32/','windows/system32/drivers/'):
        if p+n in files: return p+n
    return None
meta=[(0,ds)]+[(a,a+0x10000) for a in (0x21f0000,0x2ff0000,0x3df0000)]+[(0x2200000,0x2200000+8192)]
for t,s in (('A core',set(core)),('B core+EC3',crit),('C all boot drivers',allb)):
    P=base|{path(n) for n in s if path(n)}; miss=[n for n in s if not path(n)]
    sz=sum(files[p][0] for p in P); R0=meta+[(off(c),off(c)+cb) for c in dirs]+[(off(c),off(c)+cb) for p in P for c in files[p][1]]
    r=[t,len(P),sz,'missing',miss]
    for bs in (1<<21,1<<19,1<<16):
        n=len({b for a,e in R0 for b in range((a+0x100000)//bs,(e-1+0x100000)//bs+1)}|{0}); r+=['%dK blocks'%(bs>>10),n,'%.1f MiB'%(n*bs/2**20)]
    print(*r)
