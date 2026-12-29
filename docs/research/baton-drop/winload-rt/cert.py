import pefile,sys,subprocess,re
for f in sys.argv[1:]:
    p=pefile.PE(f,fast_load=True); d=p.OPTIONAL_HEADER.DATA_DIRECTORY[4]; b=open(f,'rb').read(); print('==',f,'secdir',hex(d.VirtualAddress),hex(d.Size),'DllChar',hex(p.OPTIONAL_HEADER.DllCharacteristics),'csum',hex(p.OPTIONAL_HEADER.CheckSum),'calc',hex(p.generate_checksum()))
    if not d.Size: continue
    s=b[d.VirtualAddress:d.VirtualAddress+d.Size]
    seen=set()
    for m in re.finditer(rb'\x30\x82..\x30\x82',s,re.S):
        n=int.from_bytes(s[m.start()+2:m.start()+4],'big')+4; x=s[m.start():m.start()+n]
        r=subprocess.run(['openssl','x509','-inform','der','-noout','-subject','-issuer','-dates','-ext','extendedKeyUsage,basicConstraints','-text','-certopt','no_header,no_version,no_serial,no_validity,no_subject,no_issuer,no_sigdump,no_extensions'],input=x,capture_output=True)
        if r.returncode or x in seen: continue
        seen.add(x); print('  ',re.sub(r'\s+',' ',re.sub(r'Modulus:.*?Exponent','Exponent',r.stdout.decode(),flags=re.S))[:700])
