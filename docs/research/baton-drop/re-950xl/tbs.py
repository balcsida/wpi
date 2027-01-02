import re,hashlib,subprocess,sys
def tl(b,o):
    l=b[o+1]
    if l<128: return 2,l
    n=l&127; return 2+n,int.from_bytes(b[o+2:o+2+n],'big')
for p in sys.argv[1:]:
    b=open(p,'rb').read(); seen=set(); print('==',p)
    for m in re.finditer(rb'\x30\x82..\x30\x82',b,re.S):
        h,l=tl(b,m.start()); d=b[m.start():m.start()+h+l]
        r=subprocess.run(['openssl','x509','-inform','der','-noout','-subject','-issuer','-dates','-ext','extendedKeyUsage'],input=d,capture_output=True)
        if r.returncode or d in seen: continue
        seen.add(d); h2,l2=tl(d,h); print(hashlib.sha256(d[h:h+h2+l2]).hexdigest(), re.sub(r'\s+',' ',r.stdout.decode())[:520])
