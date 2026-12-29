import sys,struct,re,pefile
from capstone import *
p=pefile.PE(sys.argv[1],fast_load=True); m=p.get_memory_mapped_image(); base=p.OPTIONAL_HEADER.ImageBase
print('base',hex(base),'mach',hex(p.FILE_HEADER.Machine)); md=Cs(CS_ARCH_ARM,CS_MODE_THUMB); md.skipdata=True
def S(v):
    if 0<=v<len(m):
        r=m[v:v+90]; a=r.split(b'\0')[0]
        if len(a)>5 and all(31<c<127 or c in(10,13) for c in a): return repr(a.decode())
        u=r[:80].decode('utf-16le','ignore').split('\0')[0]
        if len(u)>3 and all(31<ord(c)<127 for c in u): return 'L'+repr(u)
    return ''
def show(a,b):
    pc=a
    for k in md.disasm(m[a:b],a):
        c=''
        x=re.match(r'\w+, #(0x[0-9a-f]+|\d+)$',k.op_str)
        if k.mnemonic.startswith('adr') and x: c=S(((k.address+4)&~3)+int(x[1],0))
        x=re.match(r'\w+, \[pc, #(0x[0-9a-f]+|\d+)\]',k.op_str)
        if x:
            v=struct.unpack_from('<I',m,((k.address+4)&~3)+int(x[1],0))[0]; c=hex(v)+' '+S(v-base)
        if k.mnemonic in('bl','blx','b','cbz','cbnz','cmp','adr','adr.w','ldr') or k.mnemonic.startswith('b'):
            print(hex(k.address),k.mnemonic,k.op_str,';',c) if c or k.mnemonic!='ldr' else None
show(int(sys.argv[2],16),int(sys.argv[3],16))
