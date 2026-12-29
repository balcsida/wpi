import sys; sys.path.insert(0,'.')
from hive import Hive
h=Hive('../recipe/inner/Windows/system32/config/SYSTEM')
print('seq',h.seq,'len',hex(h.len),'file',hex(len(h.b)),'min',h.b[0x18:0x1c].hex(), 'type',h.b[0x1c:0x20].hex())
print([h.name(x) for x in h.subs(h.root)], h.vals(h.get('Select')))
cs='ControlSet%03d'%h.vals(h.get('Select'))['default']
r=[]
for x in h.subs(h.get(cs+'\\Services')):
    v=h.vals(x)
    if v.get('start')==0: r.append((v.get('group',''),h.name(x),v.get('type'),v.get('errorcontrol'),v.get('imagepath'),v.get('dependonservice','')))
r.sort(); print(len(r)); [print(*x,sep=' | ') for x in r]
for k in ('Nls\\CodePage','Nls\\Language'):
    v=h.vals(h.get(cs+'\\Control\\'+k)); print(k,{a:v[a] for a in ('acp','oemcp','maccp','oemhal','default','installlanguage') if a in v})
v=h.vals(h.get(cs+'\\Control\\Nls\\CodePage')); print({a:v.get(a) for a in ('1252','437','850')})
v=h.vals(h.get(cs+'\\Control\\Nls\\Language')); print(v.get('0409'),v.get('default'))
for k in ('Errata','ProductOptions','EarlyLaunch','CI','WMI','CrashControl','BootDriverFlags'):
    o=h.get(cs+'\\Control\\'+k); print(k, o and str(h.vals(o))[:200])
