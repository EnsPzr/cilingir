#!/usr/bin/env python3
"""Servisi root olmadan (CILINGIR_DEV) gerçek DiskArbitration ve disk imajlarıyla dener."""
import json,os,socket,subprocess as sp,tempfile,time,sys,shutil,signal
R=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); B=R+'/target/release/ntfsbridge'
W=tempfile.mkdtemp(prefix='cilingir-d.',dir='/private/tmp'); L=open(W+'/log','w')
sh=lambda *a,ok=True: (lambda r: r.stdout if r.returncode==0 or not ok else sys.exit(f'{a}: {r.stderr}'))(sp.run(a,capture_output=True,text=True))
def start(): return sp.Popen([B,'daemon'],env={**os.environ,'CILINGIR_DEV':W},stderr=L)
def rq(**q):
    s=socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect(W+'/ctl.sock'); s.sendall(json.dumps(q).encode()+b'\n'); return json.loads(s.makefile().readline())
def vol(b): return next((v for v in rq(cmd='status')['volumes'] if v['bsd']==b),None)
def until(f,what,t=15):
    e=time.time()+t
    while time.time()<e:
        r=f()
        if r: print('  ok',what); return r
        time.sleep(.2)
    print('HATA',what,json.dumps(rq(cmd='status'),ensure_ascii=False)); print(open(W+'/log').read()[-3000:]); raise SystemExit(1)
def img(n,label,size='200m'):
    p=f'{W}/{n}.img'; sh('mkfile','-n',size,p); sh(B,'mkfs','-F','-Q','-q','-L',label,p); return p
def attach(p,*o): return sh('hdiutil','attach','-nomount','-imagekey','diskimage-class=CRawDiskImage',*o,p).split()[0].replace('/dev/','')
def check(p): print('  ',sh('python3',R+'/tests/ntfscheck.py',p).strip())
def real(**q): # kurulu servis (varsa) test disklerini kapmasın diye test süresince otomatik bağlama kapatılır
    try: s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect('/var/run/cilingir.sock'); s.sendall(json.dumps(q).encode()+b'\n'); return json.loads(s.makefile().readline())
    except OSError: return {}
AUTO=real(cmd='status').get('auto')
if AUTO: real(cmd='auto',on=False)
devs=[]; d=start()
try:
    until(lambda: os.path.exists(W+'/ctl.sock') and rq(cmd='status')['ok'],'servis ayakta')
    a=img('a','Taşınabilir'); A=attach(a); devs.append(A)
    sp.Popen(['diskutil','mount',A],stdout=L,stderr=L)
    v=until(lambda:(v:=vol(A)) and v['state']=='mounted' and v,'takınca kendiliğinden yazılabilir bağlandı'); assert not v['readonly'],v
    m=v['mount']; open(m+'/merhaba.txt','w').write('selam'); print('  ',m,v['total'],v['free'])
    r=sp.run(['diskutil','mount',A],capture_output=True,text=True); assert r.returncode,'Apple sürücüsü aynı anda bağlandı!'; print('  ok Apple sürücüsü engellendi')
    try: os.close(os.open('/dev/r'+A,os.O_RDWR|os.O_EXLOCK|os.O_NONBLOCK)); sys.exit('HATA: disk kilitli değil')
    except OSError as x:
        assert x.errno in (16,35),x; print('  ok disk kilitli, ikinci yazar giremiyor')
    f=open(m+'/acik','w'); r=rq(cmd='unmount',bsd=A); assert not r['ok'] and r['error']=='errInUse',r; print('  ok kullanımdaki disk ayrılmadı'); f.close()
    assert vol(A)['state']=='mounted'
    assert rq(cmd='unmount',bsd=A)['ok']; assert vol(A)['state']=='idle' and not os.path.exists(m); print('  ok ayırma'); time.sleep(2); assert vol(A)['state']=='idle'
    check(a); assert rq(cmd='mount',bsd=A)['ok']; m=vol(A)['mount']; assert open(m+'/merhaba.txt').read()=='selam'; print('  ok yeniden bağlama')
    sh('umount',m); until(lambda: not vol(A) or vol(A)['state']=='idle','Finder tarzı çıkarma algılandı'); check(a)
    # ikinci servis turu: aynı adlı iki disk, ani çekme, köprü çökmesi
    b=img('b','Aynı'); c=img('c','Aynı'); BB=attach(b); devs.append(BB); CC=attach(c); devs.append(CC)
    until(lambda: all((v:=vol(x)) and v['state']=='mounted' for x in(BB,CC)),'aynı adlı iki disk'); mb,mc=vol(BB)['mount'],vol(CC)['mount']; assert mb!=mc
    open(mb+'/x','w').write('1'); r=rq(cmd='eject',bsd=BB); assert r['ok'],r; until(lambda: not vol(BB) and not os.path.exists(mb),'uygulamadan çıkarma')
    pid=sh('pgrep','-f',f'serve.*{CC}/s').split()[0]; os.kill(int(pid),signal.SIGKILL); until(lambda: vol(CC)['state']=='error','köprü çökmesi fark edildi')
    assert rq(cmd='mount',bsd=CC)['ok']; print('  ok çökmeden sonra yeniden bağlandı')
    open(vol(CC)['mount']+'/son','w').write('veri'*1000)
    d.terminate(); assert d.wait(20)==0; print('  ok servis kapanırken ayırdı'); check(c)
    sh('hdiutil','detach',CC); d=start(); until(lambda: os.path.exists(W+'/ctl.sock') and not time.sleep(.5) and rq(cmd='status'),'servis yeniden ayakta')
    k=img('k','Sorunlu'); sh('python3',R+'/tests/dirtylog.py',k); h=open(k,'rb').read(); K=attach(k); devs.append(K); v=until(lambda:(v:=vol(K)) and v['state']=='mounted' and v,'sorunlu disk bağlandı'); assert v['readonly'] and v['reason']=='unclean',v
    assert rq(cmd='unmount',bsd=K)['ok'] and rq(cmd='mount',bsd=K,force=True)['ok']; v=vol(K); assert v['readonly'] and v['reason']=='unclean',v; assert rq(cmd='eject',bsd=K)['ok'] and open(k,'rb').read()==h; print('  ok zorlanamıyor, diske tek bayt yazılmadı')
    z=img('z','İzinsiz'); rq(cmd='auto',on=False); Z=attach(z); devs.append(Z); until(lambda: vol(Z),'izinsiz disk görüldü'); os.chmod('/dev/r'+Z,0); r=rq(cmd='mount',bsd=Z); assert not r['ok'] and r['error']=='fdaTitle' and rq(cmd='status')['needFDA'],r
    time.sleep(4); assert vol(Z)['state']!='mounted'; os.chmod('/dev/r'+Z,0o600); until(lambda: vol(Z)['state']=='mounted' and not vol(Z)['readonly'] and not rq(cmd='status')['needFDA'],'izin verilince kendiliğinden bağlandı'); assert rq(cmd='eject',bsd=Z)['ok']; rq(cmd='auto',on=True)
    R_=attach(c,'-readonly'); devs.append(R_); v=until(lambda:(v:=vol(R_)) and v['state']=='mounted' and v,'yazma korumalı disk'); assert v['readonly'] and v['reason']=='device',v; assert rq(cmd='eject',bsd=R_)['ok']
    e=W+'/e.img'; sh('mkfile','-n','300m',e); E=attach(e); devs.append(E); until(lambda: any(x['bsd']==E for x in rq(cmd='status')['disks']),'boş disk listede')
    r=rq(cmd='erase',bsd=E,label='a/b'); assert not r['ok']; r=rq(cmd='erase',bsd='disk0',label='X'); assert not r['ok'],r; print('  ok iç disk silme reddedildi:',r['error'])
    r=rq(cmd='erase',bsd=E,label='Yeni Disk'); assert r['ok'],r
    P=E+'s1'; v=until(lambda:(v:=vol(P)) and v['state']=='mounted' and v,'silinip NTFS yapıldı ve bağlandı'); assert v['label']=='Yeni Disk'; open(v['mount']+'/t','w').write('t')
    print('   ',[l for l in sh('diskutil','list',E).splitlines() if '1:' in l]); r=rq(cmd='eject',bsd=P); assert r['ok'],r; until(lambda: not vol(P),'tam çıkarma')
    assert rq(cmd='auto',on=False)['ok']; A=attach(a); devs.append(A); time.sleep(2); assert vol(A)['state'] in('idle','native'); print('  ok otomatik bağlama kapalıyken dokunmuyor')
    print('SERVİS TESTİ TAMAM')
finally:
    if AUTO: real(cmd='auto',on=True)
    d.terminate()
    try: d.wait(15)
    except Exception: d.kill()
    for l in sp.run(['mount'],capture_output=True,text=True).stdout.splitlines():
        if W in l: sp.run(['umount','-f',l.split(' on ')[1].split(' (')[0]])
    for x in devs:
        i=sp.run(['hdiutil','info'],capture_output=True,text=True).stdout
        if any(W in s and f'/dev/{x}\t' in s for s in i.split('='*20)): sp.run(['hdiutil','detach','-force',x],capture_output=True)
    shutil.rmtree(W,ignore_errors=True)
