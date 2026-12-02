# Capturing JanitorAI DOM/API safely

The DOM map was first derived from the public frontend bundle (no login). A live capture is more
authoritative, but JanitorAI is behind Cloudflare and guards chat routes aggressively.

## What was tried (2026-12-02)

- Public bundle extraction: **success**. The full Vite/Rolldown chunk graph is downloadable from
  `frontend-production-assets.b-cdn.net` without auth; it yielded the real class names, JSX
  structure, i18n labels and API bases. Tool: `tools/probe/extract_bundle.py` (safe, no login).
- Logged-in mapping via a cloned Floorp profile driven by WebDriver BiDi (headless/headed):
  **blocked**. The homepage loaded, but navigation to `/chats/...` returned Cloudflare
  "Access Restricted" (Ray ID recorded). The block was tied to the automated browser session, not
  the account/IP (a plain request from the LAN server still returned 200). Do **not** repeat
  automated browsing against chat routes: the user's account is more important than the map.

## Recommended capture path (user-driven, safe)

`browser/` ships a **probe mode** in the JanitorKit userscript (disabled by default):

1. User opens a chat in their normal browser (no automation flags, no cloned profile).
2. Presses the capture shortcut / clicks the probe button in the Zen quick panel.
3. The probe serialises, in-page and locally only:
   - landmark outline: `[data-testid]` inventory, `[data-chat-composer]`/`[data-chat-header]`
     presence, class-prefix inventory, computed styles of key landmarks, bounding boxes;
   - composer/editor details (textarea vs contenteditable, placeholder);
   - message row count and per-row landmarks (text is **hashed/truncated by default**; full text
     only if the user explicitly enables it for that capture);
   - sanitized network journal: method, URL (query stripped), status, content-type, timing — never
     headers, bodies or cookies.
4. The bundle is POSTed to the local bridge `POST /debug/captures` (owner-only endpoints) or
   downloaded as JSON. It is stored under the bridge data dir, never in git.
5. `zen map` (Rust CLI, planned) consumes captures to regenerate `docs/jai/generated/*.json` and
   report drift against the committed map.

Until probe mode exists, browser automation should be limited to a **mock JanitorAI page**
(`browser/test/fixtures/janitorai-mock.html`) built from the production DOM map and screenshots.

## Privacy rules

- No cookie/token values in captures, logs or docs.
- Chat text is hashed/redacted by default; full capture is opt-in per bundle.
- Captures stay local (`~/.local/share/zen/captures`), file mode 0600, excluded from git.
- Do not upload captures anywhere; the bridge control panel is loopback-only.
