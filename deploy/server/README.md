# Server deployment (live: `server-arthur`)

Current production setup after the 2026-12-02 autonomous build:

```
ngrok/cloudflared tunnel -> 127.0.0.1:8081  ~/zen/zen serve (Rust v3.0.0)
                                     ^        public API + /intake.user.js (JanitorKit 2.0)
                                     |
                     127.0.0.1:8082 (loopback only)  embedded control panel at /control
data: ~/Documents/zen-images (kept from the Python bridge, verified by migrate-store)
secrets: ~/.config/zen-proxy (0600)
logs: ~/logs/zen-rust.log (Rust), ~/logs/zen-bridge.log (legacy Python rotating log)
userscript file: ~/zen/janitorai-zen.user.js
```

`start-zen.sh` and `rollback-python.sh` are installed next to the binary. The Python bridge
`zen-cors-proxy.py` (v2.11) is still on disk with timestamped backups (`zen-cors-proxy.py.bak-*`) and
remains the rollback path.

## First-time install (already done on server-arthur)

1. Build locally: `cargo build --release --workspace` → `target/release/zen`.
2. `scp target/release/zen server:~/zen/zen && chmod +x`.
3. `scp browser/dist/janitorai-zen.user.js server:~/zen/janitorai-zen.user.js`.
4. Run `zen migrate-store --dry-run` against `IMAGE_DIR`, then start with `start-zen.sh`.
5. Verify loopback (`healthz`, `/capabilities`, `/debug/config`), then through the tunnel
   (`/healthz`, `/capabilities`, `/intake.user.js`, one upload+fetch, and one proxied request).
6. Point users at `https://<tunnel>/intake.user.js` for installs; existing Tampermonkey installs
   update from GitHub raw.

## Rollback

`~/zen/rollback-python.sh` stops Rust and starts the Python 2.11 bridge on the same port with the
same store; the tunnel does not change. Keep the Rust binary for a retry.
