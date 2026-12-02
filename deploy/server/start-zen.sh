#!/bin/bash
# Start/restart the Rust Zen companion on the tunnel-facing port.
# Copy to the server next to the `zen` binary (default ~/zen), or adjust paths.
set -e
cd "$HOME/Documents"
. ./start-zen-proxy.local.sh            # defines IMAGE_PUBLIC_HOST (gitignored)
export IMAGE_PUBLIC_HOST
export IMAGE_DIR="$HOME/Documents/zen-images"
export ZEN_CONFIG_DIR="$HOME/.config/zen-proxy"
export USERSCRIPT_FILE="$HOME/zen/janitorai-zen.user.js"
for pid in $(pgrep -x zen); do kill "$pid" 2>/dev/null || true; done
sleep 2
setsid nohup "$HOME/zen/zen" serve --port 8081 --admin-port 8082 >> "$HOME/logs/zen-rust.log" 2>&1 < /dev/null &
sleep 3
curl -s -m 5 http://127.0.0.1:8081/healthz; echo
