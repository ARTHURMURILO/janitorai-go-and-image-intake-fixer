# Probe tools (local, read-only)

## `extract_bundle.py` — map JanitorAI's frontend from public assets (safe, no login)

```bash
.venv/bin/python tools/probe/extract_bundle.py --out docs/jai/generated
```

Fetches `https://janitorai.com/` with a browser user-agent, follows the hashed Vite/Rolldown chunk
graph on the public CDN, and writes machine-readable DOM/API/UI-string maps: CSS-module class
families, known stable hooks (`data-chat-composer`, `#proxy-url`, …), i18n labels, and API bases.
It never logs in, never sends credentials, and stores only derived metadata (no content, no
tokens). This is how `docs/jai/DOM.md` stays current when the site ships a new bundle.

## `floorp_bidi.py` — drive a real logged-in browser for manual mapping (authorized use)

Requires a running Firefox/Floorp started with `--remote-debugging-port 9222` and
`--profile <copy>` (use a **copy** of the profile; do not drive the main window). It seeds the
JanitorAI cookies for the target host from the copied profile and can capture DOM/network
snapshots inside the browser.

```bash
.venv/bin/pip install websocket-client
BIDI_URL=ws://127.0.0.1:9222/session .venv/bin/python tools/probe/floorp_bidi.py open https://janitorai.com/ --shot shot.png
.venv/bin/python tools/probe/floorp_bidi.py capture --url https://janitorai.com/chats/<id> --out captures/2026-12-02
```

**Cloudflare warning:** on 2026-12-02 an automated cloned-session visit to chat routes was blocked
with "Access Restricted". Do not loop automated navigations against the live site; prefer the
in-page probe userscript for real captures and use this tool only for deliberate, occasional
mapping with a cloned profile the user approved.
