#!/usr/bin/env python3
"""libntfs'ten bağımsız NTFS tutarlılık denetimi (salt okunur).
Denetler: MFT kayıt bütünlüğü, küme bitmap'i ile gerçek kullanım (çapraz bağ, kayıp
küme), MFT bitmap'i, $MFTMirr, dizin B+ ağacının sırası ve ad<->kayıt eşleşmesi."""
import os, re, sys, struct, time
U16=lambda b,o:struct.unpack_from('<H',b,o)[0]
U32=lambda b,o:struct.unpack_from('<I',b,o)[0]
U64=lambda b,o:struct.unpack_from('<Q',b,o)[0]
errs=[]; T0=time.time()
def err(m):
    errs.append(m)
def say(m):
    if '-v' in sys.argv: print(f'[{time.time()-T0:.0f} sn] {m}',flush=True)
fd=os.open(sys.argv[1],os.O_RDONLY)   # yalnızca okuma; ham aygıtta okumalar 4 KB hizalı olmalı
def rd(off,n):
    a=off&~4095; end=(off+n+4095)&~4095; out=bytearray()
    while a+len(out)<end:
        x=os.pread(fd,min(end-a-len(out),8<<20),a+len(out))
        if not x: break
        out+=x
    return bytes(out[off-a:off-a+n])
bs=rd(0,512)
assert bs[3:7]==b'NTFS'
SS=U16(bs,11); c=bs[13]; CS=SS*(c if c<129 else 1<<(256-c))
TOT=U64(bs,40)*SS//CS
r=struct.unpack_from('b',bs,64)[0]; RS=r*CS if r>0 else 1<<-r
def fix(b,magic,what):
    if b[:4]!=magic: err(f'{what}: imza {b[:4]!r}'); return None
    b=bytearray(b); uo,un=U16(b,4),U16(b,6)
    for i in range(1,un):
        e=i*512-2
        if b[e:e+2]!=b[uo:uo+2]: err(f'{what}: sektör düzeltme hatası'); return None
        b[e:e+2]=b[uo+2*i:uo+2*i+2]
    return bytes(b)
def runs(a):
    o=U16(a,32); out=[]; v=U64(a,16); l=0
    while o<len(a) and a[o]:
        h=a[o]; n=h&15; m=h>>4
        ln=int.from_bytes(a[o+1:o+1+n],'little')
        if m: l+=int.from_bytes(a[o+1+n:o+1+n+m],'little',signed=True)
        out.append((v,l if m else None,ln)); v+=ln; o+=1+n+m
    return out,v
def attrs(rec):
    o=U16(rec,20)
    while True:
        t=U32(rec,o)
        if t==0xffffffff: return
        ln=U32(rec,o+4)
        if ln<16 or o+ln>len(rec): err('öznitelik sınır dışı'); return
        a=rec[o:o+ln]; yield t,a[U16(a,10):U16(a,10)+2*a[9]].decode('utf-16le','surrogatepass'),a; o+=ln
def rundata(rl,size):
    out=bytearray()
    for v,l,n in rl: out+=rd(l*CS,n*CS) if l is not None else bytes(n*CS)
    return bytes(out[:size])
mrec=fix(rd(U64(bs,48)*CS,RS),b'FILE','MFT0')
# MFT'nin kendisi (öznitelik listesi olabilir)
mrl=[];msize=0;mbm=None; ext=[]
for t,n,a in attrs(mrec):
    if t==0x20:
        d=a[U16(a,20):] if not a[8] else rundata(runs(a)[0],U64(a,48)); p=0
        while p+26<=len(d) and U16(d,p+4):
            if U32(d,p) in(0x80,0xb0): ext.append((U32(d,p),U64(d,p+16)&(1<<48)-1))
            p+=U16(d,p+4)
    if t==0x80: mrl+=runs(a)[0]; msize=U64(a,48) if U64(a,16)==0 else msize
    if t==0xb0: mbm=a
def mftoff(i):
    b=i*RS
    for v,l,n in mrl:
        if v*CS<=b<(v+n)*CS: return l*CS+b-v*CS
for t,i in ext:
    if i==0: continue
    for t2,n,a in attrs(fix(rd(mftoff(i),RS),b'FILE',f'MFT uzantı {i}')):
        if t2==0x80: mrl+=[x for x in runs(a)[0] if x not in mrl]
        if t2==0xb0 and mbm is None: mbm=a
mft=rundata(sorted(mrl),msize); N=msize//RS; say(f'MFT okundu: {N} kayıt, {TOT} küme')
if not mbm[8]: bitmap=mbm[U16(mbm,20):U16(mbm,20)+U32(mbm,16)]
else: bitmap=rundata(runs(mbm)[0],U64(mbm,48))
recs={}; A={}
for i in range(N):
    raw=mft[i*RS:(i+1)*RS]; used=bitmap[i>>3]>>(i&7)&1
    inuse=raw[:4]==b'FILE' and U16(raw,22)&1
    if bool(inuse)!=bool(used) and not(i<24): err(f'kayıt {i}: kullanım={inuse} bitmap={used}')
    if inuse:
        x=fix(raw,b'FILE',f'kayıt {i}')
        if x: recs[i]=x
mft4=mft[:4*RS]; del mft; say(f'{len(recs)} kullanılan kayıt')
for i,x in recs.items():
    base=U64(x,32)&(1<<48)-1
    if base and base not in recs: err(f'uzantı kaydı {i}: taban {base} yok'); continue
    if base and U64(x,32)>>48!=U16(recs[base],16): err(f'uzantı {i}: taban sıra no')
    A.setdefault(base or i,[]).extend((t,n,a,i) for t,n,a in attrs(x))
own=bytearray(TOT); streams={}
for i,l in A.items():
    for t,n,a,ri in l:
        if not a[8]: continue
        rl,end=runs(a)
        if end!=U64(a,24)+1 and not(end==0 and U64(a,24)==2**64-1): err(f'kayıt {i} {t:x}:{n}: VCN sonu {end} != {U64(a,24)+1}')
        streams.setdefault((i,t,n),[]).append((U64(a,16),rl,a))
        for v,s,c_ in rl:
            if s is None: continue
            if s<0 or s+c_>TOT: err(f'kayıt {i}: birim dışı küme {s}+{c_}'); continue
            if own.find(1,s,s+c_)>=0: err(f'ÇAPRAZ BAĞ kayıt {i} {t:x}:{n} küme {s}+{c_}')
            own[s:s+c_]=b'\1'*c_
for k,v in streams.items():
    v.sort(key=lambda z:z[0]); nx=0
    for s,rl,a in v:
        if s!=nx: err(f'{k}: parça boşluğu {s}!={nx}')
        nx=U64(a,24)+1 if U64(a,24)!=2**64-1 else 0
    a=v[0][2]; al,ds,ini=U64(a,40),U64(a,48),U64(a,56)
    if ini>ds or ds>al: err(f'{k}: boyutlar ini={ini} veri={ds} ayr={al}')
    if nx*CS!=al: err(f'{k}: ayrılan {al} != vcn {nx*CS}')
bmp=rundata(sum((r for _,r,_ in streams[(6,0x80,'')]),[]),(TOT+7)//8)
lost=dbl=0
EXP=[bytes(b>>k&1 for k in range(8)) for b in range(256)]
for c0 in range(0,TOT,1<<16):
    o=own[c0:c0+(1<<16)]; b=b''.join([EXP[x] for x in bmp[c0>>3:(c0>>3)+(1<<13)]])[:len(o)]
    if o!=b:
        for x,y in zip(o,b): lost+=y>x; dbl+=x>y
say('küme haritası karşılaştırıldı')
if lost: err(f'{lost} kayıp küme (bitmap dolu, sahibi yok)')
if dbl: err(f'{dbl} kullanılan küme bitmap\'te BOŞ')
def val(i,t,n):
    for t2,n2,a,_ in A[i]:
        if t2==t and n2==n and not a[8]: return a[U16(a,20):U16(a,20)+U32(a,16)]
    s=streams.get((i,t,n))
    return rundata(sum((r for _,r,_ in s),[]),U64(s[0][2],48)) if s else None
mm=val(1,0x80,'')
if mm[:4*RS]!=mft4: err('$MFTMirr farklı')
up=struct.unpack('<65536H',val(10,0x80,''))
key=lambda b:[up[x] for x in struct.unpack('<%dH'%(len(b)//2),b)]
idx={}; nd=0
for i in A:
    nd+=1
    if nd%50000==0: say(f'dizinler: {nd}/{len(A)}')
    if not U16(recs[i],22)&2 or (i<24 and i not in(5,11)): continue
    root=val(i,0x90,'$I30')
    if root is None: err(f'dizin {i}: kök yok'); continue
    alloc=val(i,0xa0,'$I30') or b''; BL=U32(root,8); ib=val(i,0xb0,'$I30') or b''
    unit=CS if CS<=BL else 512
    seen=set(); order=[]
    def walk(b,h,depth):
        o=h+U32(b,h); end=h+U32(b,h+4)
        if depth>20: err(f'dizin {i}: döngü'); return
        while o<end:
            ln,fl=U16(b,o+8),U16(b,o+12)
            if ln<16: err(f'dizin {i}: girdi'); return
            if fl&1:
                v=U64(b,o+ln-8)
                if v in seen: err(f'dizin {i}: blok {v} iki kez'); return
                seen.add(v); k=fix(alloc[v*unit:v*unit+BL],b'INDX',f'dizin {i} blok {v}')
                if k: walk(k,24,depth+1)
            if fl&2: break
            kl=U16(b,o+10); fn=b[o+16:o+16+kl]; order.append((U64(b,o),fn)); o+=ln
    walk(root,16,0)
    for v in seen:
        bit=v*unit//BL
        if not ib[bit>>3]>>(bit&7)&1: err(f'dizin {i}: blok {v} bitmap boş')
    if sum(bin(x).count('1') for x in ib)!=len(seen): err(f'dizin {i}: blok bitmap {sum(bin(x).count("1") for x in ib)} != {len(seen)}')
    ks=[key(fn[66:66+2*fn[64]]) for _,fn in order]
    if any(x>y for x,y in zip(ks,ks[1:])): err(f'dizin {i}: sıra bozuk')
    if any(x==y for x,y in zip(ks,ks[1:])): err(f'dizin {i}: aynı ad iki kez')
    idx[i]={(m&(1<<48)-1,fn[65],fn[66:66+2*fn[64]]):(m>>48,fn) for m,fn in order}
files=0
for i,l in A.items():
    if i<24 and i not in(5,11): continue
    fns=[a[U16(a,20):U16(a,20)+U32(a,16)] for t,n,a,_ in l if t==0x30]
    files+=1
    if U16(recs[i],18)!=len(fns): err(f'kayıt {i}: bağ sayısı {U16(recs[i],18)} != {len(fns)}')
    ds=next((U64(a,48) if a[8] else U32(a,16) for t,n,a,_ in l if t==0x80 and n=='' and not(a[8] and U64(a,16))),0)
    for fn in fns:
        p=U64(fn,0)&(1<<48)-1; k=(i,fn[65],fn[66:66+2*fn[64]])
        e=idx.get(p,{}).pop(k,None)
        nm=k[2].decode('utf-16le','replace')
        if e is None: err(f'kayıt {i} "{nm}": dizin {p} içinde yok'); continue
        if e[0]!=U16(recs[i],16): err(f'"{nm}": sıra no')
        if not U16(recs[i],22)&2 and U64(e[1],48)!=ds: err(f'"{nm}": dizin boyutu {U64(e[1],48)} != {ds}')
for p,d in idx.items():
    for (i,ty,nb),_ in d.items():
        if i>=24: err(f'dizin {p}: öksüz girdi {nb.decode("utf-16le","replace")} -> {i}')
vf=next(a[U16(a,20):] for t,n,a,_ in A[3] if t==0x70)
if U16(vf,10)&1 and '--dirty-ok' not in sys.argv: err('birim kirli işaretli')
if len(errs)>25:
    kinds={}
    for m in errs: kinds.setdefault(re.sub(r'"[^"]*"|\d+|\(.*?\)','#',m),[]).append(m)
    for k,v in sorted(kinds.items(),key=lambda z:-len(z[1])): print(f'HATA x{len(v)}: {v[0][:200]}')
else:
    for m in errs: print('HATA',m)
print(f'{"BOZUK" if errs else "TEMİZ"}: {files} kayıt, {sum(own)} küme, {len(errs)} hata')
sys.exit(bool(errs))
