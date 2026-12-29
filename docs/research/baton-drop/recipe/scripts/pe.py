import sys,pefile,re,hashlib
for p in sys.argv[1:]:
    try: pe=pefile.PE(p)
    except Exception as e: print(p,'not PE',e); continue
    d=pe.OPTIONAL_HEADER.DATA_DIRECTORY[4]
    v={}
    for fi in getattr(pe,'FileInfo',[]):
        for x in fi:
            for st in getattr(x,'StringTable',[]):
                v.update({k.decode():w.decode('utf8','replace') for k,w in st.entries.items()})
    subj=[]
    if d.Size:
        b=open(p,'rb').read()[d.VirtualAddress:d.VirtualAddress+d.Size]
        # CN attribute (2.5.4.3) values
        for m in re.finditer(rb'\x06\x03\x55\x04\x03[\x0c\x13\x16](.)',b,re.S):
            s=b[m.end():m.end()+m.group(1)[0]].decode('latin1')
            if s not in subj: subj.append(s)
    imps=[i.dll.decode() for i in getattr(pe,'DIRECTORY_ENTRY_IMPORT',[])]
    fv=v.get('FileVersion'); 
    print(f"{p}\n  size={len(open(p,'rb').read())} machine={pe.FILE_HEADER.Machine:#x} subsys={pe.OPTIONAL_HEADER.Subsystem} FileVersion={fv!r} OriginalFilename={v.get('OriginalFilename')!r}\n  signed={bool(d.Size)} CNs={subj}\n  imports={imps}")
