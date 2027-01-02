import re,sys,struct
from capstone import *
b=open(sys.argv[1],'rb').read()
i=b.find(b'[MemoryMap]\r\n',0x1006c+0x100); i=b.find(b'MaxMemoryRegions',0x10000); j=b.find(b'[RegisterMap]',i)
t=b[i:i+16000].decode('latin1').replace('\r','')
cur={}
for l in t.split('\n'):
    l=l.split('#')[0].strip()
    if l.startswith('['): print(l)
    m=re.match(r'(\w+)\s*=\s*(.+)',l)
    if m:
        cur[m[1]]=m[2].strip()
        if m[1]=='AddEntry': print(cur.get('MemLabel'),cur.get('BaseOffset'),cur.get('MemorySize'),cur.get('ResourceType'),cur.get('MemoryType'),cur.get('BuildHobOption'))
        elif m[1] in('MaxMemoryRegions','MemMapVersion') or 'Mem' not in m[1] and m[1] not in('BaseOffset','ResourceType','ResourceAttribute','CacheAttributes','BuildHobOption'): print('  ',m[1],'=',m[2])
B=0x200000-0x28
md=Cs(CS_ARCH_ARM,CS_MODE_THUMB)
def show(a,n):
    pc=a
    while pc<a+n:
        l=list(md.disasm(b[pc-B:pc-B+4],pc,1))
        if not l: print(hex(pc),'.short'); pc+=2; continue
        k=l[0]; c=''
        m=re.match(r'\w+, \[pc, #(0x[0-9a-f]+|\d+)\]',k.op_str)
        if m and k.mnemonic.startswith('ldr'):
            v=struct.unpack_from('<I',b,((pc+4)&~3)+int(m[1],0)-B)[0]; c=hex(v)
        m=re.match(r'(\w+), pc, #(0x[0-9a-f]+|\d+)',k.op_str)
        if k.mnemonic.startswith('adr'):
            m=re.match(r'\w+, #(0x[0-9a-f]+|\d+)',k.op_str); v=((pc+4)&~3)+int(m[1],0); s=b[v-B:v-B+70].split(b'\0')[0]; c=repr(s)
        print(hex(pc),k.mnemonic,k.op_str,'; '+c if c else ''); pc+=k.size
print(); show(int(sys.argv[2],16),int(sys.argv[3],16))
