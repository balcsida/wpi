import sys,os,struct,pefile; sys.path.insert(0,'.')
from hive import Hive
R='../recipe/inner/Windows/system32/'
idx={}
for d in ('','drivers/'):
    for f in os.listdir(R+d):
        if os.path.isfile(R+d+f): idx.setdefault(f.lower(),R+d+f)
def imps(f):
    p=pefile.PE(f,fast_load=True); p.parse_data_directories([1]); return [i.dll.decode().lower() for i in getattr(p,'DIRECTORY_ENTRY_IMPORT',[])]
pe=pefile.PE(R+'apisetschema.dll',fast_load=True)
a=next(s for s in pe.sections if s.Name.startswith(b'.apiset')).get_data()
ver,size,fl,n=struct.unpack_from('<4I',a,0); print('apiset ver',ver,'count',n)
S={}
u=lambda o,l:a[o:o+l].decode('utf-16le')
for i in range(n):
    f,no,nl,ao,al,do=struct.unpack_from('<6I',a,16+24*i); vf,vc=struct.unpack_from('<2I',a,do); L=[]
    for j in range(vc):
        _,io,il,vo,vl=struct.unpack_from('<5I',a,do+8+20*j); L.append((u(io,il),u(vo,vl)))
    S[u(no,nl).lower()]=L
def host(n):
    b=n[:-4] if n.endswith('.dll') else n
    k=b[4:] if b[:4] in('api-','ext-') else None
    if k is None: return n
    if k in S: return next((v for i,v in S[k] if not i),'').lower()
    return '?'+n
M={'kdcom.dll':'kd.dll'}
def clos(roots):
    seen={};todo=[(r,'root') for r in roots]
    while todo:
        x,by=todo.pop(0); x=M.get(x,x)
        if not x or x in seen: continue
        if x not in idx: seen[x]=(None,by); continue
        seen[x]=(os.path.getsize(idx[x]),by)
        todo+= [(host(i),x) for i in imps(idx[x])]
    return seen
def show(t,s): print(t,sum(v[0] or 0 for v in s.values()));[print('  ',k,*v) for k,v in s.items()]
for i in imps(R+'ntoskrnl.exe'): print('krnl import',i,'->',host(i) or '(empty)')
core=clos(['ntoskrnl.exe','hal.dll','kd.dll']); show('CORE',core)
h=Hive(R+'config/SYSTEM'); D={}
for x in h.subs(h.get('ControlSet001\\Services')):
    v=h.vals(x)
    if v.get('start')==0: D[(os.path.basename((v.get('imagepath') or 'system32/drivers/'+h.name(x)+'.sys').replace('\\','/'))).lower()]=v.get('errorcontrol')
crit=clos([k for k,e in D.items() if e==3]); crit={k:v for k,v in crit.items() if k not in core}; show('CRITICAL',crit)
opt=clos(list(D)); opt={k:v for k,v in opt.items() if k not in core and k not in crit}; show('OTHER',opt)
