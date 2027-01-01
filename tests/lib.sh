# Testlerin ortak yardımcıları: imajı köprüyle bağlar/çözer (root gerekmez).
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
W=${W:-$(mktemp -d /private/tmp/cilingir-test.XXXXXX)}
IMG=$W/v.img; MNT=$W/mnt; SOCK=$W/s
OPTS=${OPTS:-vers=3,proto=ticotsord,port=$SOCK,mountport=$SOCK,locallocks,intr,rsize=1048576,wsize=1048576,readahead=16,nordirplus,nobrowse}
mkimg() { rm -f "$IMG"; mkfile -n "${1:-300m}" "$IMG"; "$ROOT/target/release/ntfsbridge" mkfs -F -Q -q ${2:-} -L "Test" "$IMG" >/dev/null 2>&1; }
up() { # up [köprü seçenekleri]
  mkdir -p "$MNT"; : >"$W/out"
  "$ROOT/target/release/ntfsbridge" serve --dev "${DEV:-$IMG}" --socket "$SOCK" --mnt "$MNT" --no-stdin "$@" >"$W/out" 2>"$W/err" &
  PID=$!
  for _ in $(seq 100); do grep -q event "$W/out" 2>/dev/null && break; sleep .1; done
  grep -q ready "$W/out" || { cat "$W/out" "$W/err"; return 1; }
  /sbin/mount_nfs -o "$OPTS" "<$SOCK>:/" "$MNT"
}
down() { /sbin/umount "$MNT"; local r=$?; kill -TERM $PID; wait $PID; r=$((r+$?)); tail -1 "$W/out"; return $r; }
native() { NDEV=$(hdiutil attach -nobrowse -readonly ${BLK:+-blocksize $BLK} -mountpoint "$W/nat" -imagekey diskimage-class=CRawDiskImage "$IMG" 2>/dev/null | awk '{print $1;exit}'); }
unnative() { hdiutil detach "$NDEV" >/dev/null 2>&1; }
