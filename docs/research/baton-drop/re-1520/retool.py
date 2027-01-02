#!/usr/bin/env python
"""usage: re.py <img> <cmd> args ; img = bootmgfw|bootmgr|mobilestartup|...
cmds: dis <name|addr>...  sym <regex>  xref <addr|name>  const <hex>  str <regex>"""
import sys,struct,re,os,bisect,json,pefile
from capstone import *
from capstone.arm import *
D=os.path.dirname(os.path.abspath(__file__))
def msf(path):
    b=open(path,'rb').read(); ps,_,_,dsz,_,mp=struct.unpack_from('<6I',b,32)
    n=(dsz+ps-1)//ps; np=(n*4+ps-1)//ps
    dp=struct.unpack_from('<%dI'%n,b,mp*ps)
    d=b''.join(b[p*ps:(p+1)*ps] for p in dp)[:dsz]
    ns=struct.unpack_from('<I',d)[0]; sz=struct.unpack_from('<%dI'%ns,d,4); o=4+4*ns; out=[]
    for s in sz:
        s=0 if s==0xffffffff else s; k=(s+ps-1)//ps
        out.append(b''.join(b[p*ps:(p+1)*ps] for p in struct.unpack_from('<%dI'%k,d,o))[:s]); o+=4*k
    return out
def publics(path,pe):
    s=msf(path); dbi=s[3]; symrec=struct.unpack_from('<H',dbi,20)[0]; r=s[symrec]; o=0; out={}
    while o+4<=len(r):
        l,t=struct.unpack_from('<HH',r,o)
        if t==0x110e:
            fl,off,seg=struct.unpack_from('<IIH',r,o+4); nm=r[o+14:r.index(b'\0',o+14)].decode('latin1')
            if 1<=seg<=len(pe.sections): out.setdefault(pe.OPTIONAL_HEADER.ImageBase+pe.sections[seg-1].VirtualAddress+off,nm)
        o+=l+2
    return out
class Img:
    def __init__(s,name):
        s.name=name; s.pe=pefile.PE(f'{D}/bin/{name}.efi'); s.base=s.pe.OPTIONAL_HEADER.ImageBase
        s.mem=bytearray(s.pe.get_memory_mapped_image()); 
        end=max(x.VirtualAddress+x.Misc_VirtualSize for x in s.pe.sections); s.mem=bytes(s.mem.ljust(end,b'\0'))
        s.sym={}
        src={'bootarm':'bootmgfw'}.get(name,name); p=f'{D}/pdb/{src}.pdb'
        if os.path.exists(p): s.sym=publics(p,s.pe)
        j=f'{D}/names_{name}.json'
        if os.path.exists(j): s.sym.update({int(k):v for k,v in json.load(open(j)).items()})
        s.byname={v:k for k,v in s.sym.items()}
        s.funcs={}
        for x in s.pe.sections:
            if x.Name.startswith(b'.pdata'):
                for o in range(0,x.Misc_VirtualSize,8):
                    a,u=struct.unpack_from('<II',s.mem,x.VirtualAddress+o)
                    if not a: continue
                    if u&3: ln=((u>>2)&0x7ff)*2
                    else: ln=(struct.unpack_from('<I',s.mem,u)[0]&0x3ffff)*2
                    s.funcs[s.base+(a&~1)]=ln
        s.starts=sorted(s.funcs)
        s.text=[(s.base+x.VirtualAddress,s.base+x.VirtualAddress+x.Misc_VirtualSize) for x in s.pe.sections if x.Characteristics&0x20000000]
        s.md=Cs(CS_ARCH_ARM,CS_MODE_THUMB); s.md.detail=True
    def u32(s,a): return struct.unpack_from('<I',s.mem,a-s.base)[0]
    def inimg(s,a): return s.base<=a<s.base+len(s.mem)
    def fn(s,a):
        i=bisect.bisect_right(s.starts,a)-1
        if i>=0 and a<s.starts[i]+max(s.funcs[s.starts[i]],2): return s.starts[i]
    def nm(s,a):
        a0=a&~1
        for k in (a,a0):
            if k in s.sym: return s.sym[k]
        f=s.fn(a0)
        if f:
            n=s.sym.get(f,'sub_%x'%f); return n if f==a0 else '%s+0x%x'%(n,a0-f)
        return None
    def wstr(s,a):
        if not s.inimg(a): return
        o=a-s.base; m=s.mem
        e=o
        while e+1<len(m) and m[e+1]==0 and 32<=m[e]<127: e+=2
        if (e-o)>=4 and m[e:e+2]==b'\0\0': return 'L'+repr(m[o:e].decode('utf-16le'))
        e=o
        while e<len(m) and 32<=m[e]<127: e+=1
        if e-o>=4 and m[e]==0: return repr(m[o:e].decode())
    def ann(s,v):
        n=s.nm(v) if s.inimg(v) else None; t=s.wstr(v) if s.inimg(v) else None
        r=''
        if n: r+=n
        elif s.inimg(v): r+='data_%x'%v
        if t: r+=' '+t
        return r
    def insns(s,a,ln):
        """linear disasm, skipping literal pools seen from ldr pc-rel"""
        end=a+ln; lit=set(); out=[]; pc=a
        code=s.mem
        while pc<end:
            if pc in lit: pc+=4; continue
            l=list(s.md.disasm(code[pc-s.base:pc-s.base+4],pc,1))
            if not l: out.append((pc,None)); pc+=2; continue
            i=l[0]
            if i.mnemonic.startswith('ldr') and len(i.operands)>1 and i.operands[1].type==ARM_OP_MEM and i.operands[1].mem.base==ARM_REG_PC:
                lit.add(((pc+4)&~3)+i.operands[1].mem.disp)
            out.append((pc,i)); pc+=i.size
        return out
    def walk(s,a,ln=None):
        ln=ln or s.funcs.get(a) or 0x100; regs={}
        for pc,i in s.insns(a,ln):
            if i is None: yield pc,None,'.short 0x%04x'%struct.unpack_from('<H',s.mem,pc-s.base)[0],None,None; continue
            c='';val=None;tgt=None;m=i.mnemonic.split('.')[0]; ops=i.operands
            if m.startswith('movw') and len(ops)==2 and ops[1].type==ARM_OP_IMM: regs[ops[0].reg]=ops[1].imm; val=ops[1].imm
            elif m.startswith('movt') and ops[0].reg in regs: val=(regs[ops[0].reg]&0xffff)|(ops[1].imm<<16); regs[ops[0].reg]=val
            elif m.startswith('ldr') and len(ops)>1 and ops[1].type==ARM_OP_MEM and ops[1].mem.base==ARM_REG_PC:
                p=((pc+4)&~3)+ops[1].mem.disp
                if s.inimg(p): val=s.u32(p); regs[ops[0].reg]=val
            elif m in('mov','movs','mvn','mov.w') and len(ops)==2 and ops[1].type==ARM_OP_IMM: val=ops[1].imm if m!='mvn' else ~ops[1].imm&0xffffffff; regs[ops[0].reg]=val
            elif m in('bl','blx','b','cbz','cbnz') or (i.group(CS_GRP_JUMP) and ops and ops[-1].type==ARM_OP_IMM):
                if ops and ops[-1].type==ARM_OP_IMM: tgt=ops[-1].imm
            elif m.startswith('ldr') and len(ops)==2 and ops[1].type==ARM_OP_MEM and ops[1].mem.base in regs and not ops[1].mem.index:
                v=regs[ops[1].mem.base]+ops[1].mem.disp
                if s.inimg(v) and v>0x1000: c='['+(s.nm(v) or 'data_%x'%v)+']'
                regs.pop(ops[0].reg,None)
            elif m.startswith('str') and len(ops)==2 and ops[1].type==ARM_OP_MEM and ops[1].mem.base in regs:
                v=regs[ops[1].mem.base]+ops[1].mem.disp
                if s.inimg(v): c='=> ['+(s.nm(v) or 'data_%x'%v)+']'
            elif m in('add','adds') and len(ops)==3 and ops[1].type==ARM_OP_REG and ops[1].reg in regs and ops[2].type==ARM_OP_IMM:
                val=regs[ops[1].reg]+ops[2].imm; regs[ops[0].reg]=val
            else:
                if ops and ops[0].type==ARM_OP_REG and not m.startswith(('cmp','tst','str','push')): regs.pop(ops[0].reg,None)
            if m in('bl','blx'):
                for r in (ARM_REG_R0,ARM_REG_R1,ARM_REG_R2,ARM_REG_R3,ARM_REG_R12): regs.pop(r,None)
            if val is not None and val>0xffff: c='0x%x %s'%(val,s.ann(val))
            if tgt is not None:
                f=s.fn(tgt)
                c=s.nm(tgt) or '' if (m in('bl','blx') or f!=s.fn(a)) else ''
                if m in ('bl','blx') and not c: c='sub_%x'%tgt
            yield pc,i,'%s %s'%(i.mnemonic,i.op_str),c,(val if val is not None else None,tgt)
    def dis(s,a):
        print('\n== %s!%s @ 0x%x (rva 0x%x) len 0x%x'%(s.name,s.nm(a),a,a-s.base,s.funcs.get(a,0)))
        for pc,i,t,c,_ in s.walk(a): print('  %08x  %-38s%s'%(pc,t,'; '+c if c else ''))
    def refs(s,want):
        for f in s.starts:
            for pc,i,t,c,x in s.walk(f):
                if x and (x[0] is not None and want(x[0]) or x[1] is not None and want(x[1]) and (x[1] not in range(f,f+s.funcs[f]) )): yield f,pc,t,c
    def addr(s,x):
        if x in s.byname: return s.byname[x]&~1
        return int(x,16)
if __name__=='__main__':
    I=Img(sys.argv[1]); c=sys.argv[2]
    for x in sys.argv[3:]:
        if c=='dis': I.dis(I.addr(x))
        elif c=='sym':
            for a,n in sorted(I.sym.items()):
                if re.search(x,n,re.I): print(hex(a),hex(I.funcs.get(a&~1,0)),n)
        elif c=='xref':
            a=I.addr(x)
            for f,pc,t,cc in I.refs(lambda v:v in(a,a|1)): print('%s @ %x: %s ; %s'%(I.nm(f),pc,t,cc))
        elif c=='const':
            a=int(x,16)
            for f,pc,t,cc in I.refs(lambda v:v==a): print('%s @ %x: %s ; %s'%(I.nm(f),pc,t,cc))
        elif c=='str':
            for enc in('utf-16le','latin1'):
                step=2 if enc!='latin1' else 1
                pat=(rb'(?:[\x20-\x7e]\0){3,}' if step==2 else rb'[\x20-\x7e]{4,}')
                for m in re.finditer(pat,I.mem):
                    t=m.group().decode(enc)
                    if re.search(x,t,re.I): print(hex(I.base+m.start()),enc[0],t)
