# JanitorAI Zen — system architecture

**Status:** living document, first written during the 2026-12-02 autonomous build. It describes the
target system and what is already implemented; sections are marked **[live]**, **[built]** or
**[planned]** so it stays honest.

## 1. What the system is

JanitorAI is a text-only chat platform. Zen adds capabilities it does not have, without modifying
JanitorAI:

```
                     ┌──────────────────────────── JanitorAI page (React + Cloudflare) ─┐
                     │ messages are text; attachments can only be URLs in that text      │
                     │                                                                  │
  [built] JanitorKit │  composer attach button · chips · attachment tray · quick sheet   │
  (userscript, TS)   │  route harness in the proxy-config editor · page-map capture      │
                     └───────────────┬──────────────────────────────────────────────────┘
                                     │ chat completions to the configured proxy origin
                                     │ (tunnel URL) + GM_xmlhttpRequest for companion calls
                                     ▼
  [legacy/rollback] Python bridge 2.11   [live] Rust `zen` companion 3.0.0
  zen-cors-proxy.py (Flask)          crates/zen-core + zen-server + zen-cli
  - route slots, CORS, streaming     - same HTTP contract, axum/tokio/reqwest/image
  - image + opt-in audio/file intake - multimodal pipeline, CAS store + sqlite, tracing
  - diagnostics ring + /debug/*      - owner-only admin API + embedded control panel
  - image store /img/*               - doctor CLI, migrate-store
                                     │
                                     ▼
                          model provider(s): OpenCode Go, Xiaomi MiMo, Hemmingway,
                          DeepSeek, custom OpenAI-compatible endpoints
```

Storage on the companion: image/media store under `IMAGE_DIR` (default `~/Documents/zen-images`),
config/secrets under `ZEN_CONFIG_DIR` (0600), logs under `~/logs`, captures (planned) under the data
dir. Nothing is sent anywhere except the selected model provider and the image URLs the user puts
in messages.

## 2. Request flow (a chat message with attachments)

1. **Compose [built]:** the user drops/attaches files in the JanitorAI composer. JanitorKit uploads
   each file to the bridge (`POST /img/upload`), then inserts a markdown token at the caret:
   `![name](url)` for images, `[audio:name](url)`, `[file:name](url)`.
   The tokens are plain text JanitorAI stores; chips are a view over the same text.
2. **JanitorAI sends** its normal chat-completions body to the tunnel origin it is configured with.
   Its `Authorization` is the provider key the user entered there.
3. **Route [live]:** the bridge resolves the provider from an explicit path (`/xiaomi/v1`), the
   `X-Upstream` header, a key prefix, or the default slot. Model-name routing is **off by default**
   and only used when `ZEN_MODEL_ROUTING=1`. Every decision carries a reason used in logs, response
   headers, hints and the control panel.
4. **Intake [live]:** after routing, the bridge scans user/assistant text for media links, fetches
   them with SSRF/size/redirect guards, dedupes per request, spends per-kind budgets newest-first,
   and rewrites content: images → `image_url` data URLs; audio (opt-in) → `input_audio`;
   files (opt-in) → `file` part (PDF) or extracted text. Only successfully converted links are
   stripped; failures stay visible so the model and the user both see them.
5. **Upstream [live]:** streaming SSE is passed through unbuffered; buffered responses are forwarded
   with CORS. Diagnostics record request id, slot, reason, model, key fingerprint, status, duration
   and a redacted upstream error body, never credentials.
6. **Errors [live]:** upstream JSON errors get a `[zen: routed to X because Y]` note in
   `error.message`, which JanitorAI displays in chat — so "Invalid API Key" from the wrong provider
   explains itself. `X-Zen-*` headers expose the same decision to the browser layer.
7. **Rendering [built]:** JanitorKit renders the link tokens in messages as an attachment tray
   (image + lightbox, playable audio, file card) and turns original links into small inline
   reference icons; dead links fall back to normal links.

## 3. Components

### 3.1 JanitorKit (`browser/`) — [built]
TypeScript + esbuild IIFE userscript, same Tampermonkey identity as the 1.x script so an update
replaces it cleanly.

| module | job |
|---|---|
| `settings.ts` | v2 schema, v1 migration, GM storage, redacted diagnostics |
| `gm.ts` | GM_xmlhttpRequest adapter (+ fetch fallback for dev/mock) |
| `tap.ts` | MAIN-world tap: proxy URL discovery, Authorization observation (memory only), SPA routes, sanitized network journal, error headers |
| `bridge.ts` | health/pinning, capabilities, token binding, upload, `/route/preview`, tiny test chat |
| `dom.ts` | the only site-selector file: landmark registry, composer detection, React-safe insertion, message rows |
| `ui.ts` | icons, theme-token CSS (light+dark), toast, accessible modal, buttons |
| `features.ts` | attach state machine, markdown-derived chips, attachment tray, drag/drop/paste, quick sheet, route harness, page-map capture |
| `main.ts` | boot, discovery wiring, observers, public `window.JanitorZen` API |

Safety: markdown is the source of truth; composer mount degrades to a floating fallback; the API key
is only read from the proxy editor for an explicit route test and is never stored or logged.

### 3.2 Python bridge 2.11 (`zen-cors-proxy.py`) — [legacy / rollback]
The reference implementation and one-command rollback on `server-arthur`; the tunnel now
points at the Rust companion (`deploy/server/rollback-python.sh` restores this).

- Public listener `:8081` behind the tunnel: proxy catch-all, `/healthz`, `/capabilities`,
  `/route/preview`, `/img/*`, `/intake.user.js`.
- Owner-only diagnostics on the same listener: loopback/private peer (or `ZEN_DEBUG_TOKEN`):
  `/debug/last`, `/debug/requests/<id>`, `/debug/last401`, `/debug/config`.
- Route slots: opencode (default, `UPSTREAM_URL`), hemmingway, deepseek, xiaomi, subq, inferx,
  custom1/2. SubQ and InferX carry provider quirk profiles (`compat.rs`) that rewrite restricted
  parameters and roles before forwarding (`X-Zen-Compat` explains each rewrite).
- Intake: images always (4 cap, dedupe, downscale, SSRF); audio/files opt-in (`MEDIA_AUDIO`,
  `MEDIA_FILES`) with capability advertisement.
- Store: flat, strict `epoch-uuid.ext` names, quota/eviction, open read/write by default or token
  + owner-key binding when `IMAGE_UPLOAD_TOKEN` is set.
- Diagnostics: request ids, `X-Zen-*` headers, ring buffer with redacted error bodies/hints.

### 3.3 Rust `zen` companion (`crates/`) — [live]
Workspace: `zen-core` (library), `zen-server` (axum binary + admin listener), `zen-cli`
(`serve`/`doctor`/`migrate-store`). Goals: single binary, correct streaming, first-class diagnostics,
content-addressed store with dedupe, multimodal capability registry, control panel, debug vault.
Parity was proven with a golden corpus recorded from the Python bridge (99/99 duel checks) plus
152 Rust tests; the Python 2.13 bridge remains as the rollback path.

### 3.4 Mapping framework — [partial]
- `tools/probe/extract_bundle.py` maps the public JanitorAI bundle: real class families, stable
  hooks, locale strings, API bases (no login, no content).
- `docs/jai/DOM.md` / `API.md` / `CAPTURE.md` + `docs/jai/generated/*` are the current maps.
- JanitorKit's page-map capture collects landmark presence/counts, class families, theme tokens,
  sanitized network entries and diagnostics — no chat text, no tokens.
- Future: a capture vault in the companion, `zen map` to regenerate docs and detect drift, and a
  runtime landmark-health report from users.

## 4. Security & privacy model

- Provider keys are **never stored by the bridge**: the `Authorization` header from JanitorAI is
  forwarded untouched to the selected slot. Only a short SHA-256 fingerprint is logged.
- Upload tokens (token mode) live in `ZEN_CONFIG_DIR` with 0600 perms and in GM storage; never in
  the DOM or logs. Open store is the default and bounded by a disk quota.
- Intake fetches are SSRF-gated (loopback/link-local/private refused, redirects re-validated,
  optional host allowlist), size/pixel capped, and never executed.
- `/img/*` is a content host, not an API: no CORS, strict filenames, `nosniff`, immutable caching.
- Diagnostics are loopback-only by default, redacted, bounded; success bodies are not stored.
- Captures are local-only, redacted by default, and excluded from git.
- The userscript observes page traffic only inside the user's own browser; the observed key stays
  in memory and is used solely to bind the device to the bridge.
- ToS: JanitorAI explicitly permits configuring an API proxy; automated clients/account actions do
  not. The companion therefore keeps the model/actor loop human-approved (no unattended posting).

## 5. Configuration

The bridge is configured by environment variables (see `README.md` and `docs/protocol/bridge-v3.md`).
The most important ones:

| group | vars |
|---|---|
| routing | `UPSTREAM_URL`, `HEMMINGWAY_URL`, `DEEPSEEK_URL`, `XIAOMI_URL`, `CUSTOM1_URL`, `CUSTOM2_URL`, `ZEN_MODEL_ROUTING` |
| diagnostics | `ZEN_DEBUG_TOKEN`, `ZEN_DEBUG_RING`, `ZEN_ERROR_ENRICH`, `LOG_LEVEL` |
| intake | `IMAGE_INTAKE*`, `MEDIA_AUDIO`, `MEDIA_FILES`, `MEDIA_MAX_AUDIO`, `MEDIA_MAX_FILES`, `MEDIA_TEXT_MAX_CHARS` |
| store | `IMAGE_DIR`, `IMAGE_PUBLIC_HOST`, `IMAGE_DIR_MAX_BYTES`, `IMAGE_UPLOAD_TOKEN`, `OWNER_KEY_SHA256` |
| service | `PORT`, `ADMIN_PORT` (Rust), `USERSCRIPT_FILE`, `SESSION_FILE` |

## 6. Deployment & rollback

**[live]** `server-arthur`: ngrok tunnel → `~/zen/zen serve --port 8081 --admin-port 8082`
(log `~/logs/zen-rust.log`; start/rollback scripts in `~/zen/`, mirrored in `deploy/server/`).
The previous Python bridge and timestamped backups are kept on disk; `rollback-python.sh` swaps
back on the same port without touching the tunnel. The admin listener is loopback-only and was
verified through an SSH tunnel (panel audit 99/100 on desktop and mobile).

**[planned]** Rust binary: systemd unit (not tmux), admin listener `127.0.0.1:8082`, data dir with
0600 secrets, `zen doctor` before/after deploy, dual-run corpus report, one-command rollback to the
Python bridge (old binary + data dir backup).

Userscript releases: Tampermonkey identity stays `JanitorAI: Real Image Intake (bridge companion)`
with the same namespace; `@version` bumps and the GitHub raw URL updates existing installs. The
bridge also serves the current build at `/intake.user.js` for one-tap installs.

## 7. Test strategy

| suite | what it pins |
|---|---|
| `test_imgintake.py` / `test_media.py` | intake parsing, caps, dedupe, SSRF, part shapes, fallbacks |
| `test_security.py` / `test_bootstrap_unit.py` | audit findings, token/owner binding, store rules |
| `test_routing.py` | the 2026-12-02 wrong-slot 401 regression, previews, headers, diagnostics, owner gate, streaming |
| `browser/test/unit.test.mjs` (10 tests) | composer mount, chips, uploads, tray rendering, route harness, sheet, capability gating, capture privacy, auto-learn |
| `browser/test/serve-mock.mjs` + ui-loop | real-browser visual checks of the mock JanitorAI page (light/dark, mobile/desktop) |
| Rust `cargo test` + contract corpus | parity with the Python bridge before cutover |

## 8. Future: the secondary agent

Design research for the first, draft-scoped slice of this agent lives in
[`ASSISTANT.md`](ASSISTANT.md): an Assistant tab that proposes edits to the composer (never sends
or saves), with Apply / Discard / Reroll, modelled on `dramaturg`'s agent pane and writer
sub-agent (proposal → review hold → commit). The chat-wide organiser is phase C of that document.

The plan keeps a human in the loop: a local orchestrator proposes edits/actions, JanitorKit and the
control panel show them for approval, and only approved parameterised actions run in the page
(insert text, open a known menu, navigate). The mapping framework and the debug vault are the
prerequisites; nothing in the current build posts or edits chats automatically.
