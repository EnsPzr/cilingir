#!/bin/bash
# Kenar durumları: edge.sh ro|hiber|unclean|full|perf|kill
. "$(dirname "$0")/lib.sh"
ok() { echo "  ok [$T] $*"; }; bad() { echo "HATA [$T] $*"; FAIL=1; }
check() { python3 "$ROOT/tests/ntfscheck.py" "$IMG" | tail -4 | sed "s/^/  [$T] /"; [ "${PIPESTATUS[0]}" = 0 ] || FAIL=1; }
T=$1; FAIL=0
case $T in
ro) mkimg 200m; up; echo a >"$MNT/a"; down >/dev/null; H=$(shasum "$IMG"); up --ro; cat "$MNT/a" >/dev/null || bad okuma
  (echo b >"$MNT/b") 2>/dev/null && bad "salt okunura yazıldı" || ok "yazma reddedildi"; down >/dev/null; [ "$H" = "$(shasum "$IMG")" ] && ok "imaj hiç değişmedi" || bad "imaj değişti";;
hiber) mkimg 200m; up; python3 -c "open('$MNT/hiberfil.sys','wb').write(b'hibr'+bytes(8188))"; down >/dev/null
  up; grep -q '"ro":true.*hibernated' "$W/out" && ok "uyku kipi: salt okunur" || bad "$(cat "$W/out")"; down >/dev/null
  up --force; grep -q '"ro":true' "$W/out" && ok "zorlansa da salt okunur" || bad "$(cat "$W/out")"; down >/dev/null;;
unclean) mkimg 200m; up; echo a >"$MNT/a"; down >/dev/null; python3 "$ROOT/tests/dirtylog.py" "$IMG"; H=$(shasum "$IMG")
  up; grep -q '"ro":true.*unclean' "$W/out" && ok "kirli günlük: salt okunur" || bad "$(cat "$W/out")"; [ "$(cat "$MNT/a")" = a ] || bad okuma; down >/dev/null
  [ "$H" = "$(shasum "$IMG")" ] && ok "imaj değişmedi" || bad "imaj değişti"
  up --force; grep -q '"ro":false' "$W/out" && echo b >"$MNT/b" && ok "zorlayınca yazılıyor" || bad "$(cat "$W/out")"; down >/dev/null
  up; grep -q '"ro":false' "$W/out" && [ "$(cat "$MNT/a" "$MNT/b" | tr -d '\n')" = ab ] && ok "sonra normal bağlanıyor" || bad "$(cat "$W/out")"; down >/dev/null; check;;
full) mkimg 60m; up; dd if=/dev/zero of="$MNT/big" bs=1m count=100 2>"$W/dd" && bad "dolu diskte hata yok" || ok "$(head -1 "$W/dd")"
  df -k "$MNT" | tail -1; rm "$MNT/big" && echo sonra >"$MNT/c" && [ "$(cat "$MNT/c")" = sonra ] && ok "yer açılınca yazılıyor" || bad "sonra yazma"; down; check;;
perf) mkimg 3g; up; dd if=/dev/urandom of="$W/r" bs=1m count=1000 2>/dev/null
  t() { python3 -c 'import time;print(time.time())'; }; a=$(t); cp "$W/r" "$MNT/r"; b=$(t); down >/dev/null; c=$(t); up; d=$(t); cmp "$W/r" "$MNT/r" && ok "1 GB aynı" || bad "1 GB farklı"; e=$(t)
  python3 -c "print('  yazma %.0f MB/s (kapanışla %.0f), okuma %.0f MB/s'%(1000/($b-$a),1000/($c-$a),1000/($e-$d)))"; down >/dev/null; check;;
kill) # yazarken köprüyü öldür: disk okunabilir ve yeniden bağlanabilir mi?
  mkimg 400m; up; mkdir "$MNT/eski"; for i in $(seq 200); do echo "v$i" >"$MNT/eski/$i"; done; sleep 4
  (for i in $(seq 100000); do echo "$i" >"$MNT/y$i" || break; done) 2>/dev/null & L=$!; sleep 3; kill -9 $PID; kill $L; umount -f "$MNT"; wait 2>/dev/null
  python3 "$ROOT/tests/ntfscheck.py" "$IMG" | tail -3 | sed 's/^/  (bilgi) /'
  up; cat "$W/out"; n=0; for i in $(seq 200); do [ "$(cat "$MNT/eski/$i" 2>/dev/null)" = "v$i" ] && n=$((n+1)); done; [ $n = 200 ] && ok "eski dosyalar sağlam" || bad "eski dosyalar: $n/200"; down >/dev/null;;
esac
[ $FAIL = 0 ] && rm -rf "$W" || echo "  iz: $W"; exit $FAIL
