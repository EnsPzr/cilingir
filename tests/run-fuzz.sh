#!/bin/bash
# run-fuzz.sh TOHUM SANİYE [mkntfs seçenekleri] : fuzz + iki bağımsız doğrulama
. "$(dirname "$0")/lib.sh"; export W
case "$3" in *-s4096*) BLK=4096;; esac
mkimg 400m "$3"; up || exit 1
python3 "$ROOT/tests/fuzz.py" "$MNT" "$1" "$2"; A=$?
down; B=$?; cat "$W/err"
up && python3 "$ROOT/tests/fuzz.py" "$MNT" "$1" -1; A=$((A+$?)); down >/dev/null; B=$((B+$?))
python3 "$ROOT/tests/ntfscheck.py" "$IMG"; C=$?
native
python3 - "$W/nat/f$1" "$W/model$1" <<'P'
import sys,os,pickle,unicodedata
r,m=sys.argv[1:]; M,_=pickle.load(open(m,'rb')); n=lambda s:unicodedata.normalize('NFC',s)
bad=0; seen={}
esc={0xF020+i:c for i,c in enumerate('"*:<>?\\|')}|{0xF028:' ',0xF029:'.'}
for d,ds,fs in os.walk(r):
    for x in ds+fs: seen[n(os.path.relpath(os.path.join(d,x),r).translate(esc))]=os.path.join(d,x)
for k,v in M.items():
    if k and v is not None:
        p=seen.get(n(k))
        if not p or open(p,'rb').read()!=v: bad+=1; print('Apple sürücüsü farklı görüyor:',k,p)
print('Apple sürücüsüyle doğrulama:', 'HATA' if bad else 'tamam', len(seen)); sys.exit(bool(bad))
P
D=$?; unnative; echo "SONUÇ tohum=$1 opt=$3 fuzz=$A kapanış=$B denetim=$C apple=$D  $W"; [ $((A+B+C+D)) = 0 ] && rm -rf "$W"
