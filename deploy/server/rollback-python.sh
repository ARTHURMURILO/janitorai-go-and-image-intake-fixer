#!/bin/bash
# Roll back to the Python bridge if the Rust companion misbehaves.
set -e
for pid in $(pgrep -x zen); do kill "$pid" 2>/dev/null || true; done
sleep 2
cd "$HOME/Documents"
. ./start-zen-proxy.local.sh
export IMAGE_PUBLIC_HOST
for pid in $(pgrep -x python3); do
  if tr "\0" " " < /proc/$pid/cmdline 2>/dev/null | grep -q "zen-cors-proxy.py"; then
    kill "$pid" 2>/dev/null || true
  fi
done
sleep 1
setsid nohup python3 zen-cors-proxy.py 8081 >> "$HOME/logs/zen-proxy-stdout.log" 2>&1 < /dev/null &
sleep 3
curl -s -m 5 http://127.0.0.1:8081/healthz; echo
