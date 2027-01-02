import sys,re,hashlib,pefile,struct
b=open(sys.argv[1],'rb').read(); p=pefile.PE(data=b,fast_load=True)
d=p.OPTIONAL_HEADER.DATA_DIRECTORY[4]; s=b[d.VirtualAddress:d.VirtualAddress+d.Size]
def tlv(x,o):
    l=x[o+1]; h=2
    if l&0x80: n=l&0x7f; l=int.from_bytes(x[o+2:o+2+n],'big'); h=2+n
    return h,l
seen=set()
for m in re.finditer(rb'\x30\x82..\x30\x82..\xa0\x03\x02\x01\x02',s,re.S):
    o=m.start(); h,l=tlv(s,o); t=o+h; h2,l2=tlv(s,t); tb=s[t:t+h2+l2]; H=hashlib.sha256(tb).hexdigest()
    if H in seen: continue
    seen.add(H); names=re.findall(rb'\x06\x03\x55\x04\x03[\x13\x0c\x1e](.)([ -~]+)',tb,re.S)
    cn=[n[:l[0]].decode() for l,n in names]
    ek=[('.'.join(map(str,[]))) for _ in ()]
    print(H,cn,'EKU76.5.10' if bytes.fromhex('060a2b0601040182374c050a') in tb else '','EKU10.3.6' if bytes.fromhex('060a2b0601040182370a0306') in tb else '')
