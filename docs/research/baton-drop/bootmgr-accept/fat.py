import sys,struct
b=open(sys.argv[1],'rb').read()
bps,spc,res,nf,rd,ts16,md,fs16=struct.unpack_from('<HBHBHHBH',b,11); ts=ts16 or struct.unpack_from('<I',b,32)[0]
fs=fs16 or struct.unpack_from('<I',b,36)[0]; rds=(rd*32+bps-1)//bps; data=ts-(res+nf*fs+rds); n=data//spc
fat=b[res*bps:(res+fs)*bps]; e=2 if n<65525 else 4
free=sum(1 for i in range(2,n+2) if int.from_bytes(fat[i*e:i*e+e],'little')&(0xffff if e==2 else 0xfffffff)==0)
print('bps',bps,'spc',spc,'sectors',ts,'MiB',ts*bps/2**20,'FAT%d'%(16 if e==2 else 32),'free MiB',free*spc*bps/2**20,'imagesize',len(b))
