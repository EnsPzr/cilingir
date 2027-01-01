#!/usr/bin/env python3
"""Aynı rastgele işlemleri bağlı NTFS'e ve bellekteki modele uygular, karşılaştırır.
fuzz.py KÖK TOHUM SANİYE"""
import os,sys,random,time,errno,mmap,pickle,subprocess,unicodedata
root,seed,secs=sys.argv[1],int(sys.argv[2]),float(sys.argv[3])
R=random.Random(seed); root=os.path.join(root,f'f{seed}')
if secs>=0: os.mkdir(root)
M={'':None}         # yol -> None(dizin) | bytearray; anahtar küçük harfli değil, gerçek ad
X={}                # yol -> xattr
names=['a','B','çörek','Işık','uzun'*30,'x y','.gizli','a:b','soru?','日本語','emoji😀','son.','n1','n2','n3','n4','n5','n6','n7']
ops=0; skipped=0; BAD=set()
def fp(p): return os.path.join(root,p) if p else root
def dirs(): return [k for k,v in M.items() if v is None]
def files(): return [k for k,v in M.items() if v is not None]
def child(d,n): return (d+'/' if d else '')+n
def real(p):
    for k in M:
        if k.lower()==p.lower(): return k
def newp(): return child(R.choice([d for d in dirs() if d.count('/')<5 and len(d.encode())<400]),R.choice(names)+str(R.randrange(6) or ''))
def kids(p): return [k for k in M if k.startswith(p+'/')]
def expect(e,fn):
    try: fn()
    except OSError as x:
        assert x.errno in e,(x,e); return
    raise AssertionError(f'hata bekleniyordu {e}')
def check(p):
    with open(fp(p),'rb') as f: d=f.read()
    if d!=M[p]:
        i=next((i for i,(a,b) in enumerate(zip(d,M[p])) if a!=b),min(len(d),len(M[p])))
        raise AssertionError(f'İÇERİK FARKLI {p!r} boy {len(d)}/{len(M[p])} ilk fark {i}')
def step():
    global skipped
    o=R.random()
    if o<.18:
        p=newp(); r=real(p)
        if r is not None and M[r] is None: return
        d=R.randbytes(R.choice([0,1,100,700,4096,5000,70000,300000]))
        with open(fp(p),'wb') as f: f.write(d)
        M[r if r is not None else p]=bytearray(d)
    elif o<.26:
        p=newp()
        if real(p) is not None: expect({errno.EEXIST},lambda:os.mkdir(fp(p)))
        else: os.mkdir(fp(p)); M[p]=None
    elif o<.50 and files():
        p=R.choice(files()); b=M[p]
        fd=os.open(fp(p),os.O_RDWR)
        try:
            for _ in range(R.randrange(1,8)):
                k=R.random()
                if k<.6:
                    off=R.randrange(0,len(b)+R.choice([1,1,5000,200000])); d=R.randbytes(R.choice([1,10,512,4096,20000,150000]))
                    os.pwrite(fd,d,off)
                    if off>len(b): b.extend(bytes(off-len(b)))
                    b[off:off+len(d)]=d
                elif k<.8:
                    n=R.choice([0,len(b)//2,len(b)+R.randrange(100000),R.randrange(len(b)+1)]); os.ftruncate(fd,n)
                    if n<len(b): del b[n:]
                    else: b.extend(bytes(n-len(b)))
                elif k<.9 and len(b):
                    with mmap.mmap(fd,len(b)) as m:
                        off=R.randrange(len(b)); d=R.randbytes(min(len(b)-off,3000)); m[off:off+len(d)]=d; m.flush()
                    b[off:off+len(d)]=d
                elif len(b):
                    off=R.randrange(len(b)); n=R.randrange(1,70000)
                    assert os.pread(fd,n,off)==bytes(b[off:off+n]),f'pread {p} {off} {n}'
                if R.random()<.1: os.fsync(fd)
        finally: os.close(fd)
    elif o<.60 and files(): check(R.choice(files()))
    elif o<.70 and files(): p=R.choice(files()); os.unlink(fp(p)); del M[p]; X.pop(p,None)
    elif o<.74:
        p=R.choice(dirs())
        if p:
            # dolu dizinde rmdir, macOS NFS istemcisinde xattr erişimini düşürür (sunucudan bağımsız)
            if kids(p): return
            else: os.rmdir(fp(p)); del M[p]; X.pop(p,None)
    elif o<.90 and len(M)>1:
        s=R.choice([k for k in M if k]); t=newp(); r=real(t)
        if M[s] is None and (t+'/').lower().startswith(s.lower()+'/') and t.lower()!=s.lower(): expect({errno.EINVAL,errno.ENOTEMPTY,errno.ENOTDIR,errno.EISDIR},lambda:os.rename(fp(s),fp(t))); return
        if M[s] is None and max(len((t+k[len(s):]).encode()) for k in kids(s)+[s])>600: return      # PATH_MAX
        if r is not None and r!=s:
            if (M[s] is None)!=(M[r] is None) or (M[r] is None and kids(r)): expect({errno.EISDIR,errno.ENOTDIR,errno.ENOTEMPTY,errno.EINVAL},lambda:os.rename(fp(s),fp(t))); return
        os.rename(fp(s),fp(t))
        if r is not None and r!=s: M.pop(r); X.pop(r,None)
        for D in (M,X):
            for k in [k for k in D if k==s or k.startswith(s+'/')]: D[t+k[len(s):]]=D.pop(k)
    elif o<.95 and len(M)>1:
        p=R.choice([k for k in M if k]); v=R.randbytes(R.choice([5,300,3000])).hex()
        r=subprocess.run(['/usr/bin/xattr','-w','test.k',v,fp(p)],capture_output=True,text=True)
        # macOS NFS istemcisi, başarısız rename/rmdir sonrası vnode'un üst dizinini unutup
        # sunucuya hiç sormadan EPERM verebiliyor; sayılır, içerik yeniden bağlayınca denetlenir.
        if r.returncode: assert 'not permitted' in r.stderr,r.stderr; skipped+=1; BAD.add(p)
        else: X[p]=v
    else:
        d=R.choice(dirs()); got=sorted(os.listdir(fp(d))); want=sorted(k[len(d)+1 if d else 0:] for k in M if k and os.path.dirname(k)==d)
        n=lambda l:sorted(unicodedata.normalize('NFC',x) for x in l)
        assert n(got)==n(want),(d,set(got)^set(want))
def verify():
    for p in files(): check(p)
    n=sum(len(d)+len(f) for _,d,f in os.walk(root)); assert n==len(M)-1,(n,len(M)-1)
mf=os.path.join(os.environ['W'],f'model{seed}')
if secs<0:          # yeniden bağlandıktan sonra doğrulama
    M,X=pickle.load(open(mf,'rb')); M={k:(None if v is None else bytearray(v)) for k,v in M.items()}
    try:
        verify()
        for p,v in X.items():
            g=subprocess.run(['/usr/bin/xattr','-p','test.k',fp(p)],capture_output=True,text=True).stdout.strip(); assert g==v,('xattr',p,g[:20],v[:20])
    except AssertionError as e: print('yeniden bağlama HATA',e); sys.exit(1)
    print(f'yeniden bağlama: {len(M)} girdi, {len(X)} xattr tamam'); sys.exit(0)
t=time.time()
try:
    while time.time()-t<secs: step(); ops+=1
    verify()
except BaseException as e: print(f'tohum {seed}: {ops}. işlemde HATA {type(e).__name__} {e}'); sys.exit(1)
pickle.dump(({k:(None if v is None else bytes(v)) for k,v in M.items()},X),open(mf,'wb'))
print(f'tohum {seed}: {ops} işlem, {len(M)} girdi, {len(X)} xattr, {skipped} istemci-EPERM - tamam')
