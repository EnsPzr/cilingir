#!/bin/bash
# Kurulu servis test disklerini kapmasın: otomatik bağlamayı komut süresince kapatır.
# Örnek: bash tests/paused.sh bash tests/run-fuzz.sh 1 15
rq() { python3 - "$1" <<'P'
import socket,sys
s=socket.socket(socket.AF_UNIX); s.settimeout(5)
try: s.connect('/var/run/cilingir.sock'); s.sendall(sys.argv[1].encode()+b'\n'); print(s.makefile().readline())
except OSError: pass
P
}
case "$(rq '{"cmd":"status"}')" in *'"auto":true'*) rq '{"cmd":"auto","on":false}' >/dev/null; trap "rq '{\"cmd\":\"auto\",\"on\":true}' >/dev/null" EXIT;; esac
"$@"
