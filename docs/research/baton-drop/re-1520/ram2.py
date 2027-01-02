import re,sys
b=open(sys.argv[1],'rb').read()
i=b.find(b'MemoryMap]'); print(hex(i))
s=b.rfind(b'\0\0\0',0,i)
print(b[s:i+7000].decode('latin1').replace('\r',''))
