"""Name functions of an unnamed image from bootmgr.efi (same ISA, machine 0x1C4) by normalised instruction hash, then by call-graph propagation. Writes names_<img>.json"""
import sys,json,collections,hashlib,os
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import re as _r
import importlib.util
sp=importlib.util.spec_from_file_location('retool',os.path.join(os.path.dirname(os.path.abspath(__file__)),'retool.py')); R=importlib.util.module_from_spec(sp); sp.loader.exec_module(R)
A=R.Img('bootmgr'); B=R.Img(sys.argv[1]); B.sym={}
def sig(I,f):
    out=[];calls=[];datas=[]
    for pc,i,t,c,x in I.walk(f):
        if i is None: out.append('?');continue
        m=i.mnemonic; ops=i.op_str; v=x[0] if x else None; tg=x[1] if x else None
        if tg is not None:
            if f<=tg<f+I.funcs[f]: out.append(m+' L%d'%((tg-pc)//8))
            else: out.append(m+' F'); calls.append(tg)
        elif '[pc' in ops:
            if v is not None and I.inimg(v): out.append(m+' D'); datas.append(v)
            else: out.append(m+' #%x'%(v or 0))
        else: out.append(m+' '+ops)
    return out,calls,datas
SA={f:sig(A,f) for f in A.starts}; SB={f:sig(B,f) for f in B.starts}
h=lambda s:hashlib.md5('\n'.join(s[0]).encode()).hexdigest()
HA=collections.defaultdict(list);HB=collections.defaultdict(list)
for f in SA: HA[h(SA[f])].append(f)
for f in SB: HB[h(SB[f])].append(f)
M={}; D={}
for k in HB:
    if len(HB[k])==1 and len(HA.get(k,[]))==1: M[HB[k][0]]=HA[k][0]
exact=len(M)
import difflib
ch=True
while ch:
    ch=False
    for b,a in list(M.items()):
        ca,cb=SA[a][1],SB[b][1]; da,db=SA[a][2],SB[b][2]
        if len(da)==len(db):
            for x,y in zip(db,da): D.setdefault(x,y)
        if len(ca)==len(cb):
            for x,y in zip(cb,ca):
                x&=~1;y&=~1
                if x in SB and y in SA and x not in M and y not in M.values():
                    r=difflib.SequenceMatcher(None,SA[y][0],SB[x][0],False).ratio()
                    if r>0.6: M[x]=y; ch=True
fuzzy={b:difflib.SequenceMatcher(None,SA[a][0],SB[b][0],False).ratio() for b,a in M.items()}
N={}
for b,a in M.items():
    n=A.sym.get(a)
    if n: N[b]=n+('' if fuzzy[b]==1 else '~%d'%int(fuzzy[b]*100))
for x,y in D.items():
    n=A.sym.get(y)
    if n and x not in N and (x&~1) not in B.funcs: N[x]=n
    elif n and (x&~1) in B.funcs: N.setdefault(x&~1,n)
json.dump({str(k):v for k,v in N.items()},open(f'{R.D}/names_{sys.argv[1]}.json','w'))
print(len(B.starts),'functions',exact,'exact',len(M),'total',len(N),'names')
