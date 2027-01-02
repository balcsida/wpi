import json,re
d=json.load(open('dbx.json'))
h=re.findall(r'^([0-9A-Fa-f]{64})\s*$',open('eset.txt').read(),re.M)
H=[x.upper() for x in h][:11]
print(len(H), {k:len(v) for k,v in d['images'].items()}, [k for k in d])
for x in H:
    hits=[(a,e['filename'],e.get('dateOfAddition'),e.get('signingAuthority'),e.get('companyName'),e.get('description'),e.get('cves')) for a,v in d['images'].items() for e in v if e.get('authenticodeHash','').upper()==x]
    print(x[:12],hits or 'NOT FOUND')
for a,v in d['images'].items():
    n=[e for e in v if str(e.get('dateOfAddition','')).startswith('2026')]
    print(a,'2026 entries',len(n),sorted({e['dateOfAddition'] for e in n}))
print('certificates', json.dumps(d.get('certificates'))[:1500])
