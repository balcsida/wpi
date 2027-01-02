# annotated thumb-2 listing: lst.py <pe> <pdb> <out>
import sys,struct,pefile,capstone,bisect,re
from capstone.arm import *
def pdbsyms(p):
    b=open(p,'rb').read(); bs,_,_,db,_,ma=struct.unpack_from('<6I',b,32)
    nb=lambda n:(n+bs-1)//bs
    dbl=struct.unpack_from('<%dI'%nb(db),b,ma*bs); d=b''.join(b[x*bs:x*bs+bs] for x in dbl)
    n=struct.unpack_from('<I',d)[0]; sz=struct.unpack_from('<%dI'%n,d,4); o=4+4*n; st=[]
    for s in sz:
        s=0 if s==0xffffffff else s; k=nb(s); bl=struct.unpack_from('<%dI'%k,d,o); o+=4*k
        st.append(b''.join(b[x*bs:x*bs+bs] for x in bl)[:s])
    h=st[3]; sr=struct.unpack_from('<H',h,20)[0]
    mod,sec,smap,src,ts,mfc,odh,ec=struct.unpack_from('<8I',h,24)
    od=64+mod+sec+smap+src+ts+ec; ods=struct.unpack_from('<%dH'%(odh//2),h,od)
    sh=st[ods[5]]; va=[struct.unpack_from('<I',sh,40*i+12)[0] for i in range(len(sh)//40)]
    omap=ods[3]!=0xffff
    if omap:
        om=st[ods[4]] if False else st[ods[4]]
        oh=st[ods[10]]; va=[struct.unpack_from('<I',oh,40*i+12)[0] for i in range(len(oh)//40)]
        om=st[ods[4]]; O=[struct.unpack_from('<II',om,8*i) for i in range(len(om)//8)]; K=[x[0] for x in O]
    r=st[sr]; i=0; out=[]
    while i<len(r)-4:
        l,t=struct.unpack_from('<HH',r,i)
        if t==0x110e:
            fl,off,seg=struct.unpack_from('<IIH',r,i+4); nm=r[i+14:i+2+l].split(b'\0')[0].decode('latin1')
            if 1<=seg<=len(va):
                v=va[seg-1]+off
                if omap:
                    q=bisect.bisect_right(K,v)-1; v=O[q][1]+v-O[q][0] if O[q][1] else None
                if v is not None: out.append((v,fl,nm))
        i+=l+2
    print('omap',omap,len(out),file=sys.stderr); return out
if __name__=='__main__':
    pe=pefile.PE(sys.argv[1]); im=pe.get_memory_mapped_image(); base=pe.OPTIONAL_HEADER.ImageBase
    S=pdbsyms(sys.argv[2]); N={}; F={}
    for v,fl,n in S:
        N.setdefault(v&~1 if fl&2 else v,n)
        if fl&2: F[v&~1]=n
    pd=pe.OPTIONAL_HEADER.DATA_DIRECTORY[3]
    for i in range(pd.VirtualAddress,pd.VirtualAddress+pd.Size,8):
        a=struct.unpack_from('<I',im,i)[0]
        if a: a&=~1; F.setdefault(a,'sub_%x'%a); N.setdefault(a,'sub_%x'%a)
    starts=sorted(F); ends=pe.sections[0].VirtualAddress+pe.sections[0].Misc_VirtualSize
    ns=sorted(N)
    def name(rva):
        if rva in N: return N[rva]
        k=bisect.bisect_right(ns,rva)-1
        return '%s+0x%x'%(N[ns[k]],rva-ns[k]) if k>=0 and rva-ns[k]<0x400 else hex(rva)
    def desc(v):
        r=v-base
        if not 0x1000<=r<len(im): return None
        s=''
        w=im[r&~1:(r&~1)+400]
        m=re.match(rb'(?:[\x20-\x7e]\0){2,}',w)
        if m: s=' L"%s"'%m.group().decode('utf-16le')
        else:
            m=re.match(rb'[\x20-\x7e]{5,}',w)
            if m: s=' "%s"'%m.group().decode()
        return name(r&~1 if (r&~1) in F else r)+s
    md=capstone.Cs(capstone.CS_ARCH_ARM,capstone.CS_MODE_THUMB); md.detail=True
    f=open(sys.argv[3],'w'); xr={}
    for a in starts:
        k=bisect.bisect_right(starts,a); e=starts[k] if k<len(starts) else a+0x1000
        sec=[s for s in pe.sections if s.VirtualAddress<=a<s.VirtualAddress+s.Misc_VirtualSize]
        if not sec: continue
        e=min(e,sec[0].VirtualAddress+sec[0].Misc_VirtualSize)
        todo=[a]; seen={}
        while todo:
            p=todo.pop()
            while a<=p<e and p not in seen:
                x=next(md.disasm(im[p:p+4],p,1),None)
                if not x: seen[p]=(None,'.short %04x'%struct.unpack_from('<H',im,p)[0]); break
                seen[p]=(x,'')
                if x.mnemonic.split('.')[0] in('tbb','tbh'):
                    # jump table follows; bound from preceding cmp
                    lim=None
                    for q in range(p-2,p-24,-2):
                        if q in seen and seen[q][0] and seen[q][0].mnemonic.startswith('cmp') and '#' in seen[q][0].op_str: lim=int(seen[q][0].op_str.split('#')[1],0); break
                    if lim is not None and lim<300:
                        t=p+4; h=x.mnemonic.startswith('tbh')
                        for j in range(lim+1): todo.append(p+4+2*(struct.unpack_from('<H',im,t+2*j)[0] if h else im[t+j]))
                    break
                if x.mnemonic[0]=='b' and x.mnemonic.split('.')[0] not in('bl','blx','bic','bics','bfi','bfc','bkpt','bx') or x.mnemonic in('cbz','cbnz'):
                    t=x.operands[-1].imm
                    if a<=t<e: todo.append(t)
                    if x.mnemonic in('b','b.w'): break
                if x.mnemonic in('bx','udf') or (x.mnemonic.startswith('pop') and 'pc' in x.op_str) or (x.mnemonic.startswith('ldr') and x.op_str.startswith('pc')):
                    # shortcut: predicated returns inside IT blocks stop too; fall through anyway when more code follows
                    q=[seen.get(p-o) for o in(2,4)]
                    if not any(z and z[0] and z[0].mnemonic.startswith('it') for z in q): break
                p+=x.size
        f.write('\n=== %s @ %x (va %x)\n'%(F[a],a,base+a)); mw={}; prev=None
        for p in sorted(seen):
            x,c=seen[p]
            if prev is not None and p!=prev: f.write('        ...\n')
            if x is None: f.write('%8x  %s\n'%(p,c)); prev=p+2; continue
            m=x.mnemonic; ops=x.operands; prev=p+x.size
            if m in('bl','blx','b','b.w') and ops and ops[0].type==ARM_OP_IMM:
                t=ops[0].imm
                if not a<=t<e or m=='bl': c=name(t); xr.setdefault(t,set()).add(F[a])
            elif m.startswith('movw') and ops[1].type==ARM_OP_IMM: mw[ops[0].reg]=ops[1].imm
            elif m.startswith('movt') and ops[0].reg in mw:
                v=mw.pop(ops[0].reg)|ops[1].imm<<16; c=desc(v) or hex(v)
            elif m.startswith('ldr') and len(ops)>1 and ops[1].type==ARM_OP_MEM and ops[1].mem.base==ARM_REG_PC:
                l=((p+4)&~3)+ops[1].mem.disp
                v=struct.unpack_from('<I',im,l)[0]; c='='+hex(v)+' '+(desc(v) or '')
            f.write('%8x  %-8s %-32s%s\n'%(p,m,x.op_str,'; '+c if c else ''))
    f.write('\n### XREFS\n')
    for t in sorted(xr): f.write('%s <- %s\n'%(name(t),', '.join(sorted(xr[t]))))
