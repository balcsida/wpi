import sys,struct,hashlib,subprocess,re
sys.path.insert(0,sys.argv[1])
import retool as T
I=T.Img('bootarm')
for i in range(4):
    nl,n,kl,k,f,d=struct.unpack_from('<6I',I.mem,0x10005138+24*i-I.base)
    key=I.mem[k-I.base:k-I.base+kl]; name=I.mem[n-I.base:n-I.base+nl]
    open(f'root{i}.key','wb').write(key); open(f'root{i}.name','wb').write(name)
    print(i,'id',hex(d),'flags',hex(f),'namelen',hex(nl),'keylen',hex(kl),hashlib.sha1(key).hexdigest(),re.findall(rb'Microsoft [ -~]{6,}',name))
