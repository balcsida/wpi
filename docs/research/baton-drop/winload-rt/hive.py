import struct
class Hive:
    def __init__(s,p):
        s.b=open(p,'rb').read(); s.root=struct.unpack_from('<I',s.b,36)[0]
        s.seq=struct.unpack_from('<II',s.b,4); s.len=struct.unpack_from('<I',s.b,40)[0]
    def c(s,o): return o+0x1004
    def nk(s,o):
        p=s.c(o); assert s.b[p:p+2]==b'nk'; return p
    def name(s,o):
        p=s.nk(o); n=struct.unpack_from('<H',s.b,p+72)[0]; f=struct.unpack_from('<H',s.b,p+2)[0]
        r=s.b[p+76:p+76+n]; return r.decode('latin1') if f&0x20 else r.decode('utf-16le')
    def lst(s,o):
        p=s.c(o); t=s.b[p:p+2]; n=struct.unpack_from('<H',s.b,p+2)[0]
        if t in(b'lf',b'lh'): return [struct.unpack_from('<I',s.b,p+4+8*i)[0] for i in range(n)]
        if t==b'li': return [struct.unpack_from('<I',s.b,p+4+4*i)[0] for i in range(n)]
        if t==b'ri': return [y for i in range(n) for y in s.lst(struct.unpack_from('<I',s.b,p+4+4*i)[0])]
    def subs(s,o):
        p=s.nk(o); n,_,l=struct.unpack_from('<III',s.b,p+20); return s.lst(l) if n else []
    def get(s,path,o=None):
        o=s.root if o is None else o
        for k in path.split('\\'):
            o=next((x for x in s.subs(o) if s.name(x).lower()==k.lower()),None)
            if o is None: return None
        return o
    def vals(s,o):
        p=s.nk(o); n,l=struct.unpack_from('<II',s.b,p+36); d={}
        for i in range(n):
            v=s.c(struct.unpack_from('<I',s.b,s.c(l)+4*i)[0]); nl,dl,do,t,f=struct.unpack_from('<HIIIH',s.b,v+2)
            nm=s.b[v+20:v+20+nl]; nm=nm.decode('latin1') if f&1 else nm.decode('utf-16le')
            raw=s.b[v+8:v+8+(dl&0x7fffffff)] if dl>>31 else s.b[s.c(do):s.c(do)+dl]
            d[nm.lower()]=(int.from_bytes(raw,'little') if t==4 else raw.decode('utf-16le','replace').strip('\0') if t in(1,2,7) else raw)
        return d
