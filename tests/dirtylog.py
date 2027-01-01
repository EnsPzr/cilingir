#!/usr/bin/env python3
"""$LogFile'a 'düzgün kapatılmamış' yeniden başlatma sayfaları yazar (yalnızca test imajları için)."""
import struct,sys
f=open(sys.argv[1],'r+b'); b=f.read(512); bps=struct.unpack_from('<H',b,11)[0]; cl=bps*b[13]; mft=struct.unpack_from('<Q',b,48)[0]*cl
c=struct.unpack_from('b',b,64)[0]; rs=c*cl if c>0 else 1<<-c
f.seek(mft+2*rs); r=f.read(rs); o=struct.unpack_from('<H',r,20)[0]
while struct.unpack_from('<I',r,o)[0]!=0x80: o+=struct.unpack_from('<I',r,o+4)[0]
size=struct.unpack_from('<Q',r,o+48)[0]; p=o+struct.unpack_from('<H',r,o+32)[0]; h=r[p]; l=h&15
lcn=int.from_bytes(r[p+1+l:p+1+l+(h>>4)],'little',signed=True)
P=4096; g=bytearray(P); usa,ra=30,48+0
struct.pack_into('<4sHHQIIHhh',g,0,b'RSTR',usa,P//512+1,0,P,P,ra,1,1)
bits=67-size.bit_length()
struct.pack_into('<QHHHHIHHQIHH',g,ra,1000,1,0xffff,0,0,bits,48+160,48,size,0,48,64)   # istemci listede, temiz bayrağı yok
struct.pack_into('<QQHHH6xI',g,ra+48,1000,1000,0xffff,0xffff,1,8); g[ra+48+32:ra+48+40]='NTFS'.encode('utf-16le')
struct.pack_into('<H',g,usa,1)
for i in range(P//512): e=(i+1)*512-2; g[usa+2+2*i:usa+4+2*i]=g[e:e+2]; struct.pack_into('<H',g,e,1)
f.seek(lcn*cl); f.write(bytes(g)*2); f.close()
