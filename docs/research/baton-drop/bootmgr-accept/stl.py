import sys,re
b=open(sys.argv[1],'rb').read()
want={'winload img sha1':'2316e4d26d939b8d76c5b75b1367036211020a21','winload img sha256':'533fa7b97f7a3adc74cd666f7c5e2c366935e6ce9becb4d122e04e9cb519b7db','leaf TBS':'01c1ee294dcf02d84abe874dfa08e457d939c9fff4a0a6bc9b84fbb2045091c4','PCA2011 TBS':'4e80be107c860de896384b3eff50504dc2d76ac7151df3102a4450637a032146'}
for k,v in want.items():
    r=bytes.fromhex(v); print(k,'present' if r in b or v.encode() in b.lower() or v.encode('utf-16le') in b.lower() else 'absent')
hs=re.findall(rb'\x04\x20(.{32})',b,re.S); h1=re.findall(rb'\x04\x14(.{20})',b,re.S); print('octet32',len(hs),'octet20',len(h1),'sample',[x.hex() for x in hs[:3]],[x.hex() for x in h1[:3]])
