# JanitorAI Zen — exploration report and rewrite plan

**Status:** proposal only. No application code was changed, the live bridge was not restarted and
nothing was deployed. The only files added are under `docs/`.
**Date:** 2026-12-02 · **Baseline:** bridge 2.9, userscript 1.9.3, `HEAD f21c241`.

## Implementation status (autonomous build, 2026-12-02)

The owner green-lit the plan and asked for an autonomous run. Progress against it:

| phase | status | notes |
|---|---|---|
| **P0 — 401 fix + diagnostics** | **done** | bridge 2.10/2.11 deployed live on server-arthur; model routing off by default; route reasons/model/key-fp in logs + headers; redacted error body ring buffer; `/debug/*`, `/capabilities`, `/route/preview`; `test_routing.py`. See `exploration/live-server-401.md`. |
| **P1 — JanitorKit composer-first UI** | **done (built + mock-verified)** | TypeScript/esbuild bundle, composer attach/Zen buttons, chips, attachment tray (image/lightbox, playable audio, file cards, dead-link restore), model-editor route harness, quick sheet, capability-driven kinds, light/dark tokens, a11y modal, 10 jsdom tests, real-browser mock checks. Awaiting live-site verification by the owner + release push to the userscript channel. |
| **P2 — Rust companion** | **done + cut over** | `zen` 3.0.2 (axum/tokio/reqwest/image) replaces Flask behind the tunnel: parity contract + golden corpus (99/99 duel checks), 152 tests, image + opt-in audio/file intake, flat-store sha256 dedupe, redacted diagnostics, owner-gated `/debug/*`, loopback control panel (99/100 UI audit), `doctor`/`migrate-store`/`check-config` CLI, SubQ/InferX provider quirk profiles. Python 2.13 remains as the rollback path (`deploy/server/rollback-python.sh`). Follow-ups: full CAS/ETag, richer panel, parallel intake fetches. |
| **P3 — mapping framework** | **partial (as planned)** | production-bundle extractor (`tools/probe/extract_bundle.py`) + real DOM/API maps (`docs/jai/`) + JanitorKit page-map capture. A live chat-page capture was attempted via an authorized cloned browser session and was blocked by Cloudflare on chat routes (documented in `docs/jai/CAPTURE.md`); it should be done from the user's normal browser when they are back. |
| **P4/P5 — multimodal polish, agent** | **foundations only** | bridge 2.11 multimodal intake is opt-in and capability-advertised; rendering already supports audio/files; the agent stays future work (human-in-the-loop design in `docs/ARCHITECTURE.md` §8). Assistant research is in [`ASSISTANT.md`](ASSISTANT.md): JanitorAI already ships a native composer-enhance + editor-assistant (editor one is context-blind by design); the lean wedge is free instruction + surrounding context + Zen attachments in the same Keep/Regenerate/Discard UX — no sub-agent, no agent pane. |

**Decisions taken autonomously (reviewable):** model-name routing off by default; multimodal kinds
opt-in per bridge (`MEDIA_AUDIO`/`MEDIA_FILES`) because support is per-model; media rendering and
upload support ship ahead of provider-side enablement; the userscript keeps the 1.x Tampermonkey
name/namespace so the update replaces the old install; the Rust admin panel stays loopback-only;
artifact names (`janitorai-zen.user.js` next to the legacy script) and versions bridge 2.11 /
JanitorKit 2.0.1 are provisional. System overview: `docs/ARCHITECTURE.md`.

Deep-dive companions (all in this folder):

| doc | what it covers |
|---|---|
| [`exploration/live-server-401.md`](exploration/live-server-401.md) | the real "401 Invalid API Key" incident: root cause, live-log evidence, reproduction, fix design |
| [`exploration/userscript.md`](exploration/userscript.md) | userscript architecture, JanitorAI DOM assumptions, UX audit, composer-first design, TypeScript framework plan, test gaps |
| [`exploration/bridge.md`](exploration/bridge.md) | Flask bridge trace, intake pipeline, auth/security model, diagnostics design, multimodal design, CAS caching, Rust rewrite plan and parity traps, test matrix |
| [`exploration/external.md`](exploration/external.md) | JanitorAI platform facts, ToS risk, provider multimodal capabilities, debugging/automation options, page↔localhost channel, Rust ecosystem |
| [`exploration/zephyr.md`](exploration/zephyr.md) | mining of the third-party Zephyr userscript for JanitorAI internals and UX patterns (knowledge only) |

---

## 0. TL;DR

**The project works — that is the problem.** It works well enough to run daily (live bridge up for
28 days, 582 successful proxy calls, 2,251 image attachments, 64 stored uploads), but it is carrying
structural debt that makes every new idea expensive: a 1,455-line handwritten userscript with no
build step, a 1,556-line Flask file whose only observability is a log line, image-only assumptions
baked into three layers, and a UI that is visibly bolted onto JanitorAI instead of living inside it.

**Two things came out of this exploration that are more important than the rewrite plan itself:**

1. **The 401 was found, and it is not the key.** The bridge's model-name self-routing sends
   OpenCode-Go-hosted `MiMo-*` / `deepseek-*` models to Xiaomi's / DeepSeek's API with your
   OpenCode key; those APIs answer `401 Invalid API Key` and JanitorAI shows it verbatim.
   Reproduced against the live bridge with a dummy key: `/v1/chat/completions` + `mimo-*` →
   Xiaomi slot → byte-identical 165-byte error seen in your JanitorAI chat. Fix designed, not
   applied (you chose plan-only). Details: [`exploration/live-server-401.md`](exploration/live-server-401.md).
2. **The project can become the framework you described** — but only if the browser layer and the
   server are split into a reusable runtime with explicit seams: a *JanitorKit* browser framework
   (landmarks, mount slots, transport tap, settings schema, debug recorder) and a *Zen* companion
   service (routing with reasons, multimodal intake, content-addressed cache, control panel, debug
   vault, later agent RPC). Everything else in this plan is the path to those two artifacts.

### The plan at a glance

| track | what it produces | when |
|---|---|---|
| **A — Stop the bleeding + eyes** | 401 fix (model routing off by default, reasons logged, in-chat error enrichment); diagnostics ring buffer; `zen doctor`; first DOM/network capture harness | P0, next session |
| **B — JanitorKit v1 + composer UI** | TypeScript framework + build; attach flow moved into the chat composer; chips + upload states; quick sheet; theme tokens; floating cluster becomes fallback | P1, 2–3 sessions |
| **C — Rust companion** | contract + golden corpus → axum binary: routing with reasons, multimodal media pipeline, CAS store, control panel, debug vault, systemd deployment; Python retired after dual-run bake | P2, 4–7 sessions (biggest) |
| **D — Multimodal** | `[audio]` / `[file:name]` syntax, MIME registry, per-slot capability caps, graceful fallback, UI kinds unlocked by capability advertisement | inside P2, +1–2 sessions if wanted earlier |
| **E — Mapping framework** | capture bundles → analyzer → generated `docs/jai/DOM.md` + `API.md` + drift detection; runtime landmark health in JanitorKit | P3, runs parallel to P2 |
| **F — Secondary agent** | local orchestrator + approved UI actions (propose → confirm → apply), audit log; human-in-the-loop only | P4+, after the maps exist |

### What I need from you

Section 8 has nine decisions, each with a recommendation. The four that change the shape of the
plan are: **Rust sequencing**, **userscript vs. extension**, **control-panel home**, and
**multimodal v1 scope**. Everything else can be adjusted mid-flight.

---

## 1. Where the project stands

### 1.1 As-built architecture

```
JanitorAI page (React SPA, Cloudflare, text-only chat)
  │  chat completions (text + markdown links) through the configured proxy origin
  ▼
zen-cors-proxy.py  (Flask, ~1.5k lines, single process, tmux on server-arthur)
  ├─ route slots: /v1 (OpenCode Go), /deepseek, /hemmingway, /xiaomi, /subq, /inferx, /custom1, /custom2
  ├─ intake: regex image links → fetch (SSRF-gated) → downscale/base64 → image_url parts
  ├─ image store: POST /img/upload, GET /img/<id>.<ext>, flat dir, 2 GiB quota, mtime eviction
  ├─ auth: open store by default; opt-in upload token + TOFU owner key + 12 h IP binding
  └─ forward mode: in-page reroute relay (CSP-fragile, mostly superseded by path slots)
  ▲
  │  GM_xmlhttpRequest (healthz, token, upload, previews)
janitorai-image-intake.user.js (Tampermonkey, 1,455 lines, IIFE, no build)
  ├─ floating cluster top-right: 📎 / 🔗 / 🖼
  ├─ upload → markdown insert at caret; drag & drop; paste-link
  ├─ inline image renderer + lightbox (self-healing against React re-renders)
  ├─ bridge auto-learning (nonce-signed page tap, trust gates, pinning, healing)
  └─ bottom-sheet settings
```

Deployment (verified live): server `server-arthur` (4 cores, 7.6 GiB RAM, Fedora-like), ngrok tunnel,
bridge started from a **tmux session under `server-tmux.service`**, logs in `~/logs/zen-bridge.log`
(rotating), image store 128 files / 56 MiB / 9 duplicate hashes. The userscript served from the
bridge is byte-identical to the repo, version 1.9.3.

### 1.2 Verified strengths — keep these working

- **The core trick is valid and irreplaceable.** JanitorAI is text-only (no native image or file
  input; see [`exploration/external.md`](exploration/external.md) §1.4). A link-in-message →
  bridge → real content part is the only multimodal path, and it already works in production.
- **Security homework is done.** The 2.3 audit fixes hold: strict store filename pattern, no CORS on
  `/img/*`, constant-time token compare, SSRF gate per redirect hop, body/pixel caps, token kept out
  of the DOM, nonce-signed bridge learning. The remaining findings are documented in
  [`AUDIT-REPORT.md`](../AUDIT-REPORT.md).
- **Tests exist and pass** (once Flask is installed): `test_imgintake.py` (6 cases),
  `test_security.py` (63 checks), `test_bootstrap_unit.py` (7 assertions), `test_render_smoke.js`
  (52 checks). That is a real regression net for a hobby project.
- **Self-learning setup is genuinely good UX.** No copy-pasting URLs: the script learns the bridge
  from the page's own traffic, verifies it, pins it, and re-binds itself.
- **The intake transform is careful**: system messages untouched, global URL dedupe, newest-mention
  wins, 4-image cap, failed links stay visible.

### 1.3 Verified limits (why this rewrite is justified)

| area | what is wrong today | evidence |
|---|---|---|
| **UI integration** | No composer detection at all: the cluster is `position:fixed; top:60px`, 28 px rounded emoji buttons on mobile, hardcoded dark palette. Settings live behind a 🖼 icon; no attachment state/progress/retry; no paste-image; no light/dark; dialog has no Escape/focus trap. | [`exploration/userscript.md`](exploration/userscript.md) §3 |
| **UI performance** | Whole-body `MutationObserver` + 2 s `setInterval` full rescan of the message list; repeated `findEditor()` per mutation; self-triggered scans. | same §1.6, §3.7 |
| **Composer insertion** | In the main composer it ignores the caret; a contenteditable message editor falls through to the main input (real bug); Quill insertion is an ad-hoc `<p>` append. | same §2.7 |
| **Image-only everywhere** | Regexes, MIME table, Pillow path, content-part builder, userscript file input (`accept=image/*`), drag-drop filter, renderer — all image-only. | [`exploration/bridge.md`](exploration/bridge.md) §2, §5 |
| **Implicit routing** | Path > header > key prefix > **model prefix** > default. Model magic silently overrides the URL the user explicitly chose; it just caused the 401s and sent your key to the wrong vendor. | [`exploration/live-server-401.md`](exploration/live-server-401.md) |
| **No observability** | Logs have status/URL/bytes only — no model, route reason, key fingerprint, upstream body/headers or redirect chain. Buffered HTML upstream errors are relabelled `"invalid API path"`. No request history, no doctor, no remote status except SSH. | [`exploration/bridge.md`](exploration/bridge.md) §4 |
| **No control plane** | Configuration is import-time env vars; no config file/schema/validation; restart to change anything; no store browser, cache stats, slot tests, or log tail. | same §1.11, §7.9 |
| **Caching** | URL-keyed in-memory LRU of base64 strings (no byte cap), flat store with filename identity, O(n) quota scan, no dedupe, no ETag, orphan sidecars. 9 duplicate files already exist in 64 uploads. | same §6 |
| **Intake bugs** | Fetch happens before routing/404/forward refusal (unauthenticated outbound fetches); failed fetch does not refund the 4-image budget; serial fetches (4 slow images can outlive the client); a "downscale" path can upscale small/large-byte images; GIFs flatten on resize; non-image 200 responses are embedded as JPEG. | same §2.6–2.8 |
| **Framework/docs** | One IIFE, no modules/build/types; selectors scattered; no DOM/API map; README drift; live shell tests stale; no CI; update path depends on a raw GitHub URL. | [`exploration/userscript.md`](exploration/userscript.md) §1, §5; bridge §8 |
| **Security residuals** | Forward mode is a public HTTPS relay that can TOFU-pin an attacker's key; open store is public read/write; key is observable by page scripts during learning. | [`exploration/bridge.md`](exploration/bridge.md) §3.8 |

### 1.4 The 401, in one paragraph

The key was valid. OpenCode Go serves `MiMo-V2.6-*` and DeepSeek models; JanitorAI's model dropdown
comes from the bridge's `/v1/models` passthrough (OpenCode's list). Picking a `MiMo-*` model made the
bridge's model-prefix routing forward the request **and the OpenCode key** to
`api.xiaomimimo.com`, which answered "Invalid API Key" (165 bytes, reproduced exactly). The same
mechanism explains the 2026-11-01 DeepSeek 401. Separately, a genuine 403 `EntitlementError` and the
October key-expiry event exist and must stay distinguishable. Full evidence, reproduction commands
and fix design: [`exploration/live-server-401.md`](exploration/live-server-401.md).

### 1.5 What the live server says about scale

- 582 `200`s, 32 `401`s, 13 `404`s, 11 `400`s, 6 `502`s, 6 `413`s, 1 `403`, 1 `402` in the current
  log; ~3–75 proxy calls/day typical (one 552-request stress day on 2026-11-13).
- Slots used: Xiaomi 619, Hemmingway 69, OpenCode 64, DeepSeek 12.
- 758 request bodies over 1 MB (image history re-sent every turn) and repeated
  `write operation timed out` errors on ~2–5 MB bodies. Payload size is already a reliability
  problem, not just a token cost.
- 64 uploads → 9 duplicate SHA-256s; a content-addressed store is immediately worth ~14%.

---

## 2. North star

### 2.1 Product definition

**"JanitorAI Zen" is a local companion that makes JanitorAI multimodal and scriptable without
changing JanitorAI.** Three surfaces, one system:

1. **In-chat** — a native-feeling attachment/action affordance in the composer, plus attachment
   chips, with zero floating chrome when the site behaves. This is what daily use looks like.
2. **Control panel** — a localhost (or tailnet) web dashboard served by the bridge: connection,
   routes, requests/errors, store/cache, diagnostics, feature toggles, debug captures, later agent
   approvals.
3. **Companion process** — the Rust service that owns routing, intake, caching, logs, the debug
   vault and (later) the agent runtime. One binary, one config file, one data dir.

### 2.2 Principles

1. **Composer-first, fragment-free.** Integration lives where the user types. Floating overlays are
   a fallback, not the design.
2. **Explicit over magic.** Every routing/attachment decision is visible, explainable and
   overridable. No silent key forwarding to a provider the user did not choose.
3. **The wire format stays markdown links.** JanitorAI only stores text; that constraint is the
   contract. Everything else (chips, previews, capability warnings) is a view over it. This is also
   what makes the tool work if the userscript is uninstalled.
4. **Capability-driven, never hopeful.** Media parts are sent only when the selected model is known
   to accept them; otherwise the link stays text and the reason is recorded.
5. **Local-first and private.** No cloud dependency beyond the model provider; captures and logs
   stay on your machines; redaction is on by default; secrets never reach the DOM or logs.
6. **Reversible and fail-safe.** Feature flags, dual-run parity, old URLs keep resolving, one-command
   rollback, daily driver never knowingly broken.
7. **Human-in-the-loop for actions.** The agent proposes; the user confirms. Never unattended
   posting — the JanitorAI ToS explicitly bans automated access/unofficial clients (proxy
   configuration is the carved-out exception).
8. **Measure the site, don't guess it.** Every selector/integration point comes from a captured,
   versioned map with health checks — not from memory.
9. **Small, boring dependencies.** TypeScript + esbuild for the browser layer; axum/tokio/reqwest/
   image/rusqlite for the server; no framework churn in the control panel.
10. **Polish is a requirement, not a phase.** Tokens from the site's own theme, SVG icons, motion
    budget, keyboard and screen-reader support, 44 px targets, light/dark, no layout shift.

### 2.3 Definition of done for v3.0

- Attach button lives in the composer on desktop and mobile; no floating cluster on the happy path.
- Attachment chips show upload state, remove and retry; failures never lose the link.
- Settings: quick sheet in chat + full control panel; no save-semantics traps; connection and store
  status always visible.
- A failed message can be explained from the UI in one click (request id → route → slot → upstream
  status → redacted body → hint).
- `[audio]` / `[file:…]` work on capable models; unsupported kinds degrade visibly and are logged.
- Store is content-addressed with dedupe stats, ETags, quota/GC; old `/img/<id>` links still work.
- Rust binary replaces Flask with parity proven by a golden corpus and a dual-run harness; deploys as
  a systemd unit; `zen doctor` passes.
- `docs/jai/DOM.md` and `docs/jai/API.md` exist, are generated from captures, and JanitorKit reports
  landmark health when the site drifts.
- All of it is behind a version bump with a documented rollback.

---

## 3. Target architecture

### 3.1 System picture

```
┌──────────────────────────── browser (janitorai.com) ────────────────────────────┐
│ JanitorAI React SPA                                                             │
│   ▲ observed via MAIN-world transport tap (fetch/XHR/SSE/route)                  │
│   │                                                                             │
│ JanitorKit (bundled userscript; same core buildable as MV3 extension later)     │
│   ├─ landmarks + mount slots  (composer actions, chips, message overlays,       │
│   │                            header status, native menus)                     │
│   ├─ feature modules          (attach/chips/renderer/quick-settings/probe)      │
│   ├─ settings store (versioned, migrates)  ├─ theme tokens  ├─ diagnostics      │
│   └─ bridge client (GM_xmlhttpRequest; capability probe; long-poll RPC later)    │
└───────────────┬─────────────────────────────────────────────┬───────────────────┘
                │ chat completions (public URL, tunnel)       │ control/debug (loopback)
                ▼                                             ▼
┌──────────────────────────────── zen (Rust, single binary) ──────────────────────┐
│ public listener :8081                         admin listener :8082 (127.0.0.1)    │
│  /v1/*, /deepseek/v1, …  proxy+routing         /control  embedded UI             │
│  /img/upload, /img/<id>   CAS store            /api/state, /api/requests,         │
│  /intake.user.js          embedded script      /api/store, /api/config,          │
│  /healthz, /v1/media/capabilities               /api/doctor, /api/captures       │
│                                                                                  │
│ routing.rs (RouteDecision{slot,suffix,reason})   intake/ (media refs → parts)     │
│ store/ (sha256 CAS + sqlite + variants + GC)     diag/ (req ids, ring buffer)     │
│ net/ (SSRF, client IP) auth/ (owner pin)         debug/ (capture vault)           │
│ agent/ (future) http client + approval queue     doctor (CLI)                     │
└──────────────────────────────────────────────────────────────────────────────────┘
                │
                ▼
   storage: data/blobs, data/variants, bridge.sqlite3, logs/*.jsonl, debug/captures/*
```

### 3.2 Browser layer — JanitorKit

**What it is:** the reusable framework the request asked for — "a way to more correctly edit
JanitorAI UI". It owns *all* interaction with site internals; features never touch selectors.

Modules (full sketch in [`exploration/userscript.md`](exploration/userscript.md) §5.2):

| module | responsibility |
|---|---|
| `dom/landmarks.ts` | named landmarks (`composer`, `composerEditor`, `composerControlRow`, `sendButton`, `messageList`, `messageRow`, `messageBody`, `botChoices`, `chatRoot`, …), each with an ordered selector chain, confidence scoring, health report and fallbacks. **The only file allowed to contain site selectors.** |
| `dom/slots.ts` | mount slots (`composerActions`, `composerAbove`, `chatHeader`, `messageRowOverlay`, `overlayRoot`); React-safe create/insert/verify/re-mount. |
| `dom/react.ts` | native value setter + `input`/`change` events; Quill and textarea adapters; caret handling in both the composer and message editors. |
| `transport/tap.ts` | one MAIN-world hook for fetch/XHR/SSE/route changes, generation/nonce handshake, typed events to the sandbox. Powers learning, forward mode (if kept), debug recorder and later the agent's "eyes". |
| `bridge/client.ts` | healthz/token/upload/capabilities with typed errors, retry policy, ngrok-interstitial detection, request-id capture. |
| `settings/` | schema v2, defaults, migrations (v1 flat JSON → v2), change subscription, redacted diagnostics export, secret handling. |
| `ui/theme.ts` | probe the site's computed font/colors/radius once per route; fallback palette; light/dark. |
| `ui/` | shadow-root overlay host, toasts with `aria-live`, quick sheet, full panel shell, SVG icons, focus trap/Escape. |
| `features/` | attach pipeline, chip reconciliation, renderer/lightbox, drag&drop, quick settings, diagnostics panel, probe/recorder. |
| `debug/recorder.ts` | ring buffer of script events, landmark misses, bridge calls, last errors; "copy diagnostics". |

**Composer-first UX** (full spec in userscript doc §4):

```
┌ pending attachment strip (only when attachments exist) ─────────────┐
│ [▣ cat.png  ▓▓▓▓░░ 74% ✕]  [▣ mood.mp3 ✓ ✕]  [⚠ dog.png retry ✕]  │
└────────────────────────────────────────────────────────────────────┘
│ BOB   Type a message…                                     📎  High ▸ │
│       Enter to send. Shift+Enter for linebreak.              [ ➤ ]   │
```

- One paperclip in the composer's control row, immediately left of the model/send cluster; caret
  opens a small menu (Attach file…, Paste image URL, Settings). The 🔗 and 🖼 floating buttons
  disappear on the happy path.
- Chips are **derived from the markdown already in the editor** (recommended "Model B"): no send
  interception, no fragile editor rewrite. Removing a chip removes its exact link span; failed
  uploads live as chip records only until retry.
- Paste-image, multi-select, drag&drop with a composer-aware overlay; per-kind `accept` driven by
  the bridge's capability endpoint.
- Settings split: a **quick sheet** (status, bridge host, re-learn, preview toggle, "what failed",
  open full panel) in chat; the **full control panel** on the bridge.
- Theme tokens + inline SVG + shadow-DOM overlays + 120–180 ms motion + `prefers-reduced-motion`.
- Responsive/mobile: 44 px targets, `visualViewport` handling, bottom sheet with drag/Escape, safe
  areas, horizontal chip strip.
- Accessibility: focus trap/restore, `aria-live` status, labels, keyboard shortcuts
  (`Alt+Shift+A/V/S`, never Enter).
- Performance: route/targeted observers + a slow safety net instead of a 2 s whole-body rescan;
  idle scheduling; bounded caches.

**Build & distribution:** TypeScript + esbuild → one IIFE `dist/janitorai-zen.user.js` with a
generated banner; version injected once; jsdom + fixture tests; the bundle is a release artifact
committed or built in CI. GitHub raw remains the canonical `@updateURL`; the bridge serves the same
built file at `/intake.user.js` for one-tap installs. **The same core is designed to build as an MV3
extension** (content script in MAIN world + background worker) for the later agent — it is a build
target, not a second codebase.

**Migration:** a one-release `ui.placement = auto | composer | floating` setting; composer first,
floating cluster kept as automatic fallback when landmarks degrade; remove the legacy path after a
quiet release.

### 3.3 Companion service — `zen` (Rust)

**Shape:** one binary with subcommands (`serve`, `doctor`, `migrate-store`, `check-config`), a TOML
config file with env overrides, a public API listener and a **loopback-only admin listener**.
Module map, crate choices and parity traps are in
[`exploration/bridge.md`](exploration/bridge.md) §7.2–7.4.

**Routing — the lesson from the 401.** Resolution returns a first-class decision, not just a slot:

```rust
struct RouteDecision { slot: &'static str, upstream_suffix: String, reason: RouteReason }
enum RouteReason { PathPrefix, Header, KeyPrefix, ModelPrefix(&'static str), Default }
```

- Default precedence: **path > explicit header > configured slot > default**. Model-prefix routing
  becomes **opt-in and default-off** (it is unsafe on gateways like OpenCode Go that serve other
  vendors' model names).
- Every request logs `req_id, slot, reason, model, key_fingerprint, stream, bytes`; response headers
  expose `X-Zen-Request-Id`, `X-Zen-Slot`, `X-Zen-Route-Reason`, `X-Zen-Upstream-Status`,
  `X-Zen-Key-Fp` (non-secret).
- **Key-affinity learning:** remember which slot each key fingerprint has succeeded on. If a key
  succeeds on OpenCode and a later request would route that key to Xiaomi/DeepSeek, emit a warning
  (log + hint + optional enriched error) instead of silently leaking it.
- In-chat error enrichment: on upstream >=400, keep the status/body, but append a short
  `[zen]` sentence to `error.message` naming slot/reason/model and the likely fix. JanitorAI displays
  the upstream message, so this reaches the user in the chat where the failure happened.

**Multimodal intake.** Full design in [`exploration/bridge.md`](exploration/bridge.md) §5.
Summary:

- Wire format stays markdown in the message text. Images keep `![alt](url)` and bare image URLs;
  new explicit kinds: `[audio](url)`, `[file:name.pdf](url)`, `[file](url)`, `[video](url)`
  (video = link-only in v1). Ordinary `[label](url)` links are never touched.
- Pipeline: extract refs → dedupe → budget (parts/bytes/estimated tokens, newest-first) → fetch
  (SSRF gate, deadline, parallel) → **magic-byte sniff** → registry resolves a `PartSpec` →
  content part or text-extraction fallback → strip only converted spans.
- **Capability registry keyed `(base_url, model)`**, not provider: parts, formats, count caps, max
  bytes/dim, `detail` support, extraction fallback. Conservative default = images only; unknown
  models keep text. The table of real provider capabilities gathered from docs is in
  [`exploration/external.md`](exploration/external.md) §3 (e.g. Xiaomi V2.6 = image+audio,
  Hemmingway = images data-URL only max 4, DeepSeek flash = images, OpenCode Go chat models =
  model-dependent, mostly text).
- Fallback is always visible: unsupported/over-cap/failed refs stay as text; per-request skip
  reasons exposed in headers + diagnostics; optional caption/transcription later, labelled.
- Security for non-image media: sniffing wins over extension, zip-bomb limits for docx/epub, **no
  in-process PDF parsing in v1** (provider file APIs or flag-gated extraction), no transcoding by
  default, non-image uploads are not public-read, signed/owner-only download.
- UI unlocks kinds only when `/v1/media/capabilities` advertises them → image-only today, audio/file
  when the bridge says so.

**Content-addressed store & caching.** Design in [`exploration/bridge.md`](exploration/bridge.md) §6:

- `blobs/<ab>/<sha256>.<ext>` + SQLite metadata (`blobs`, `aliases`, `variants`, `urls`,
  `store_stats`), atomic tmp→rename writes, dedupe on identical content, alias table so every
  existing `/img/<id>.<ext>` keeps resolving.
- Derived variants keyed `(sha256, variant)` — e.g. `maxdim=1568,format=jpeg,q=85` and smaller
  "intake" variants — reused across requests; this is the real fix for the ~2–5 MB bodies that
  time out upstream.
- Incremental quota accounting + LRU/refcount GC; ETag/304/immutable headers; HEAD; `nosniff`;
  attachment disposition for documents.
- URL→hash map dedupes the same image reached through different links; negative cache with
  exponential backoff; single-flight fetch; byte-budgeted in-memory hot cache; stats for the panel.
- One-time `migrate-store` command with dry-run, backup, and old-URL verification.

**Observability & diagnostics** (bridge doc §4.4):

- Per-request id + structured JSONL log + in-memory ring buffer (200–500 entries, ~8 KiB each,
  truncated) covering method/path/slot/reason/model/status/timing/bytes/intake summary/key
  fingerprint and **redacted upstream error body + selected headers + redirect chain**.
- Admin endpoints: `/api/requests`, `/api/requests/:id`, `/api/config`, `/api/stats`,
  `/api/last401`, `/api/doctor`, `/api/captures`. Owner-only (loopback/private peer or admin token),
  `404` for everyone else, no CORS.
- `zen doctor`: config validation, per-slot `/models` probe with classification (ok / auth-401 /
  entitlement-403 / WAF-HTML / DNS / TLS / timeout), store round-trip, CORS/preflight, SSE echo,
  intake transform, forward-mode validation. JSON output for the panel.
- The userscript gets a **"What failed?" panel** and a "Test upstream" action (explicitly warns it
  spends a tiny call) showing request id, slot, reason, upstream status and redacted body.

**Control panel** — same binary, separate loopback listener (bridge doc §7.9). Screens: Overview,
Providers & routes + route simulator, Requests/diagnostics detail, Store/images browser, Intake &
cache, Config with source-of-truth markers, Doctor, Logs, Debug captures. Auth: admin token
(generated 0600 / env), session cookie + CSRF, no CORS, `X-Frame-Options: DENY`. Tech: small
Preact/Vite app embedded via `rust-embed`, design tokens shared with JanitorKit; alternative is
askama+htmx if you prefer zero client build (we already need Node for the userscript either way).

**Deployment:** systemd unit (not tmux), `Restart=on-failure`, journald + JSONL file, data dir with
0700/0600 perms, one-command rollback. Public ingress remains the tunnel (ngrok/cloudflared/
tailscale); admin stays loopback (or tailnet via explicit config). Keep `zen-cors-proxy.py` as a
fallback binary until the dual-run bake passes.

### 3.4 JanitorAI mapping framework (DOM + internal API docs)

This is the "map the whole UI and API so the front end can be overhauled" project, split into three
artifacts:

1. **Capture harness (eyes).** A separate `zen-probe.user.js` build (own `@name`, enable only when
   probing) with:
   - DOM landmark capture: route, viewport, `[data-testid]` inventory, component landmark outline
     (element chain, computed styles/geometry, short text hash/sample), React fiber component names
     and prop keys, composer/editor kind, message rows.
   - Network capture: sanitized request/response shapes, SSE event frames, `generateAlpha` /
     `/api/v1/chat` internal calls, WebSocket frames; Authorization/cookies redacted, chat text
     optional (default: first 80 chars hashed, full text opt-in).
   - Export: POST to `POST /api/captures` on the local bridge (GM long-poll/HTTP, no CSP problem) or
     download JSON; bundles stored under `data/debug/captures/<ts>/` with a manifest; never in git.
2. **Analyzer + docs (memory).** `zen map` CLI reads bundles and emits/updates:
   - `docs/jai/DOM.md` — routes, landmarks, selector stability ranking (testid > aria/label >
     class-prefix > hardcoded hash), component notes, CSS variables/tokens, breakage log.
   - `docs/jai/API.md` — observed internal endpoints (`generateAlpha`, messages, chat list,
     characters, personas, lorebooks, SSE format), request/response shapes, auth/session notes,
     redaction rules.
   - Selector-registry JSON consumed by JanitorKit (with fallbacks) + a drift report when a new
     capture disagrees with the stored map.
3. **Runtime health (immune system).** JanitorKit reports landmark resolution strategy/health to the
   diagnostics panel; when the site changes, the fallback chain keeps working and the panel shows
   which landmark degraded — so mapping is maintained continuously instead of rediscovered.

Boundaries: capture only what is needed for the UI/feature; no harvesting of private character
definitions or other users' data; captures stay local; the API doc is for personal tooling and is
published only if it complies with the ToS (proxy configuration is explicitly allowed; automated
account access is not).

### 3.5 Future — the secondary agent

Only after P3 gives us reliable eyes/hands. Design constraints from the ToS research: it must
**propose, and the user confirms**; no unattended posting, no bulk account automation.

```
local agent runtime (in zen, later)
  ├─ tools: read conversation (via JanitorKit map), draft messages,
  │         propose edits/organisation, apply approved actions via JanitorKit
  ├─ memory: local store of chat/project context (opt-in, redacted)
  └─ model: your OpenAI-compatible endpoint (separate config from JanitorAI)
        │
        ▼  approval queue (control panel + in-chat review card)
  JanitorKit action primitives: insertAtCaret, replaceMessageText (only if the site
  exposes it safely), navigate, open-menu, click; visible rate limit; audit log.
```

Why this shape: the browser layer already has the only safe "hands" (React-compatible insertion,
landmark-based clicks); the local service has the model access, storage and audit. The agent never
gets free-form control of the account. A later extension build can add CDP-grade screenshots if
needed, but the daily path stays userscript + approval.

---

## 4. Roadmap

Phases are sized in working sessions with an AI pair (your calendar will vary). Each phase has a hard
acceptance gate; no phase starts before the previous gate passes unless marked parallel.

### P0 — Stop the bleeding + eyes (next session)

| item | output |
|---|---|
| 401 fix | `ZEN_MODEL_ROUTING` default off; log model + route reason + key fingerprint; error enrichment; regression test "`MiMo-*` on `/v1` must not hit Xiaomi"; docs updated |
| Diagnostics core | request id + response headers; ring buffer; `GET /debug/last`, `/debug/last401`, `/debug/config`; 401 body/header capture; `--doctor` slots; userscript "What failed?" panel |
| Capture probe | `zen-probe.user.js` + `POST /api/captures` (local) + one real capture of the chat page |
| Safety | no restart until you approve; live bridge untouched during exploration |

**Gate:** you can reproduce a 401 and the bridge tells you the slot, model, reason, fingerprint and
upstream body; we have one sanitized DOM/network capture.

### P1 — JanitorKit v1 + composer-first UI (2–3 sessions)

Build/TS scaffolding; port renderer, attach, discovery, settings as modules behind flags; landmark
registry seeded from P0 capture; composer attach button + chips + paste/drop; quick sheet; theme
tokens; a11y; fixture tests; floating fallback; release 2.0.1 (editable route harness, inline text docs).

**Gate:** parity checklist passes; attach works from the composer on desktop and mobile; floating
cluster does not appear on the happy path; jsdom + new tests green; easy rollback by reinstalling
1.9.3.

### P2 — Rust companion, control panel, CAS (4–7 sessions, the big one)

Order: contract doc + golden corpus + CI → axum skeleton (config, meta, CORS, routing, headers,
buffered + stream proxy) → dual-run harness → intake parity + fixes → CAS store + migration →
diagnostics/doctor → control panel → multimodal media pipeline (or split P2b, see decisions) →
systemd + bake → cutover and retire Flask.

**Gate:** dual-run corpus clean; old `/img/<id>` links resolve; `zen doctor` passes; the owner uses
the panel to diagnose a real request; one week of real chats without a Flask rollback.

### P3 — Mapping framework and docs (2–3 sessions, runs parallel to P2)

Capture format + analyzer + generated DOM/API docs + drift report + runtime landmark health +
maintenance workflow ("capture before touching the site; diff after"). Publish only what the ToS
allows.

**Gate:** `docs/jai/DOM.md` and `API.md` regenerated from a fresh capture; a deliberately broken
selector is detected by the health report.

### P4 — Multimodal polish / agent groundwork (optional, parallel)

Whichever multimodal pieces are not in P2 (audio/file UI, capability catalogs, PDF extraction
flag); plus the long-poll RPC channel (page ↔ companion) and action primitives that the agent will
need.

### P5 — Secondary agent (future, separate go/no-go)

Approval queue, tools, local memory, agent panel, audit log, rate limiting, ToS review. Do not start
until P3 maps exist and you have decided the model/endpoint story.

Research artifact: [`ASSISTANT.md`](ASSISTANT.md) — JanitorAI's native enhance/assistant flows
(verified from the public bundle) and a lean design for ours: one streaming call, instruction +
surrounding context + attachments, Keep/Regenerate/Discard. The earlier dramaturg-style design
(sub-agent writer, agent pane, review hold) was scrapped as excessive. No implementation yet.

### Recommended order and parallel tracks

```
P0 ──► P1 ──────────────► P2 (server) ──► cutover
        └──► P3 (maps, after P0 capture) ──► P4 ──► P5 (future)
```

The **UI track (P1) and server track (P2) are independent**: the userscript keeps working against
Flask while Rust is built behind the dual-run harness. The **mapping track (P3)** only needs the P0
capture and can run while P2 is being written. That is the fastest path to a polished daily driver
without betting the rewrite on the biggest phase.

### Alternative orderings (choose in §8)

- **Rust first:** freeze feature work, do P2 immediately. Slowest user-visible progress, highest
  risk, but shortest total time to a solid server. Not recommended for daily use.
- **Multimodal in Python first:** add kind syntax + audio/PDF handling to Flask (~1–2 sessions) so
  the UI can ship kinds before Rust. Throwaway implementation (~400 LOC) but immediate value.
  Recommended only if multimodal is urgent to you.

---

## 5. First session, concretely

1. **Fix the 401 in a branch** (not deployed): default-off model routing, model/reason/fingerprint
   logging, `[zen]` error enrichment, regression tests. Show you the diff and test output.
2. **Instrumentation patch** (small, additive, reversible): request id + `/debug/last` +
   `/debug/last401` + `/debug/config`; restart only with your explicit go-ahead.
3. **Build the probe** and capture one chat page while you use it normally; analyze the bundle and
   lock the first landmark registry. This removes guessing from P1.
4. **Scaffold JanitorKit** (build, landmarks, theme, settings schema) and port the renderer first
   (safe, cosmetic) as the first module; attach/upload second.
5. Write `docs/protocol/bridge-v3.md` (contract) and `docs/jai/DOM.md` v0 from the capture.

Deliverables are visible at every step; nothing replaces your working setup until a versioned
release.

---

## 6. Quality, testing, versioning

- **Contract-first for the server:** every route/status/header/JSON shape/streaming semantics
  documented before the port; **golden corpus** recorded from the Python bridge against mock
  upstreams; **dual-run harness** replays it against both servers and compares status, selected
  headers, parsed JSON, upstream-seen requests and decoded image hashes. Parity hazards listed in
  [`exploration/bridge.md`](exploration/bridge.md) §7.4.
- **Browser tests:** jsdom + fixture pages built from captured DOM (composer variants, message
  rows, edit mode, mobile). Unit-test landmarks, composer scoring, chip reconciliation, settings
  migrations, transport tap. Optional Playwright run against a local mock page.
- **CI:** Rust fmt/clippy/tests + audit, Python legacy suites, jsdom, corpus replay; release workflow
  builds the userscript + binary and checks versions.
- **Versioning:** server `3.0.0`, userscript `2.0.0`, protocol docs versioned; `@version` bump on
  every script change (Tampermonkey update contract); migration note in README.
- **Daily-driver rule:** always releasable; feature flags default-safe; old bridge binary and old
  userscript version retained for rollback; releases announced by the in-panel changelog.

---

## 7. Why Rust (and what it buys here)

Not because it is fashionable — because this service is a long-running, single-binary, file-and-
network daemon with concurrency, streaming and a control plane. Rust buys: one deployable artifact
(no Python/Flask/Pillow runtime), real streaming with backpressure, predictable memory under
multi-MB payloads, a typed config/router that makes "route reasons" first-class, `tracing`-based
structured diagnostics, embedded control UI and userscript, and a natural home for the later agent
runtime. The rewrite is staged behind a dual-run harness so the risk is bounded; Python remains the
reference until parity is proven. If the rewrite stalls, Flask + diagnostics remains a perfectly
usable system.

---

## 8. Decisions needed

| # | decision | options | recommendation |
|---|---|---|---|
| 1 | **401 fix timing** | now / after plan approval / later | **Now**, in a branch; deploy with your explicit go-ahead. It is ~10 lines plus logging and removes daily pain. |
| 2 | **Rust sequencing** | Rust first / parallel with UI / after UI | **Parallel**: P1 UI while P2 server is built behind dual-run. Rust first delays visible progress; UI first only delays Rust by 2–3 sessions. |
| 3 | **Browser runtime** | userscript only / userscript + MV3 extension | **Userscript first**, extension as a later build target from the same core (needed only for agent-grade screenshots/WS). |
| 4 | **Control panel home** | embedded in bridge (loopback) / separate app / in-chat only | **Embedded control panel** + in-chat quick sheet. Separate app is duplicate deployment; in-chat only can't show requests/store/logs. |
| 5 | **Multimodal v1 scope** | images only / images+audio+files / everything | **Images now; audio + text/PDF files next** in the capability-driven pipeline; video link-only. Implement once in Rust unless you pick "Python first" (alternative above). |
| 6 | **Repo shape** | keep flat repo / monorepo rename | **Monorepo rename** (e.g. `janitorai-zen`) with `crates/`, `browser/`, `control/`, `docs/`, `legacy/`. GitHub rename redirects; tag v3.0. |
| 7 | **Forward mode** | keep / fix / retire | **Retire after one release.** Route slots + path prefix solve the same problem without CSP fragility; keep the code path behind a flag meanwhile. |
| 8 | **Security posture** | keep open store / token mode / hybrid | **Hybrid**: open image store for images as today; non-image uploads owner-only; forward mode requires owner key; admin is loopback-only. |
| 9 | **Capture privacy** | full captures / redacted / hashed-text | **Redacted by default** (auth/cookies stripped, chat text as hash/short sample; full text opt-in per capture), local only, gitignored. |
| 10 | **Auto-learn host list** | add cloudflared/tailscale variants? | Yes, small P0 fix; the README already recommends cloudflared but the trust list only covers ngrok/LAN. |

Also worth deciding eventually (not blocking): the product/repo name, whether the panel ships with a
non-technical "first run" wizard, and whether the agent uses a separate model config from the
JanitorAI proxy.

---

## 9. Risks and mitigations

| risk | impact | mitigation |
|---|---|---|
| JanitorAI DOM/API drift | UI features silently break | capture-driven landmark registry + health reporting + fallbacks; renderer already self-heals; fix the known "5xx heal forgets valid base" and Cloudflare host gap |
| ToS / account action (userscript, agent) | account deletion | keep bridge/proxy carve-out central; userscript stays local/read-only-ish; agent is propose→confirm only, no unattended posting; document this in README |
| Rust parity (SSE, Pillow-vs-image encoding, Flask semantics, redirects) | broken chats after cutover | contract + golden corpus + dual-run harness; explicit deviations list; Python fallback until bake passes |
| Multimodal provider mismatch | 400s, wasted tokens | per-(base_url, model) capability registry, conservative defaults, visible fallback, probe/learn, no silent retry unless approved |
| Store migration | old `/img/<id>` links die | alias table, dry-run, backup, verified migration, keep flat dir read-only fallback |
| Privacy of captures/logs | chat content/keys leak into files or git | redaction by default, 0600, local-only vault, gitignore, no request bodies on success, admin loopback-only |
| Scope creep (framework + Rust + agent) | nothing ships | phase gates, three independent tracks, kill criteria per phase, daily driver always releasable |
| Distribution/update | users stuck on broken version | canonical `@updateURL`, version bump discipline, bridge-served install, changelog in panel |
| Key exposure during learning | page scripts can observe Authorization | current nonce design keeps it in-page only; hash/proof option in JanitorKit; never log/store keys; document |

---

## 10. Appendix

### 10.1 Proposed repository layout (v3)

```
janitorai-zen/
├─ browser/            # JanitorKit (TypeScript, esbuild)
│  ├─ src/{core,dom,transport,bridge,features,ui,settings,debug}
│  ├─ test/{unit,integration,fixtures}
│  └─ dist/janitorai-zen.user.js          # release artifact
├─ crates/
│  ├─ zen-core/        # routing, intake, media, store, diag (library)
│  ├─ zen-server/      # axum binary + embedded panel + userscript
│  └─ zen-cli/         # doctor, migrate-store, map analyzer
├─ control/            # panel app sources (embedded build)
├─ docs/
│  ├─ PLAN.md
│  ├─ architecture/    # diagrams, decisions (ADR style)
│  ├─ protocol/        # bridge-v3 contract, capture format, admin API
│  ├─ jai/             # DOM.md, API.md, drift log (generated/curated)
│  ├─ multlimodal.md   # syntax, capabilities, fallbacks
│  └─ exploration/     # this investigation
├─ tests/              # corpus, duel harness, e2e
├─ legacy/             # zen-cors-proxy.py + old tests until cutover
└─ scripts/            # release, build, capture import
```

### 10.2 Documentation map to produce

| doc | source of truth | consumer |
|---|---|---|
| `docs/protocol/bridge-v3.md` | contract tests + corpus | Rust port, userscript, panel |
| `docs/protocol/capture.md` | probe + analyzer | mapping framework, agent |
| `docs/protocol/admin-api.md` | panel + doctor | control panel, CLI |
| `docs/jai/DOM.md` | generated from captures | JanitorKit, future UI overhauls |
| `docs/jai/API.md` | generated from captures | future apps, agent |
| `docs/multimodal.md` | registry + tests | users, contributors |
| `docs/architecture/*.md` | decisions | future you |

### 10.3 Live-server facts used in this plan

- Bridge v2.9, up 28 days, 4 cores / 7.6 GiB, started from tmux via `server-tmux.service`.
- 582×200, 32×401, 13×404, 11×400, 6×502, 6×413, 1×403, 1×402 in the current log.
- Slot usage: Xiaomi 619, Hemmingway 69, OpenCode 64, DeepSeek 12; 758 request bodies > 1 MB.
- Image store: 64 images / 56 MiB, 9 duplicate SHA-256s; 64 stored uploads, 2,251 attachments.
- Reproduced 401s with a dummy key (safe, no real traffic): `/v1` + `mimo-*` → Xiaomi 401 (165 b),
  `/v1` + `deepseek-*` → DeepSeek 401 (203 b), `/v1` + `hemmingway-*` → Hemmingway 401 (72 b).
- Deployed userscript is byte-identical to `janitorai-image-intake.user.js` (1.9.3).

### 10.4 Open questions to answer with the first capture

1. Actual composer hierarchy: does the send button share a flex parent with the editor? Any toolbar
   row? Mobile behaviour with the virtual keyboard?
2. Authenticated CSP (`connect-src`) — decides whether any page-context control calls are possible
   when a proxy origin is configured.
3. Exact JanitorAI model-config fields for a proxy profile (model id format, "test" behaviour) and
   whether the model dropdown uses `/v1/models` each time.
4. Internal API shapes for generateAlpha/messages/SSE (needed for API.md and the future agent).
5. Whether message editing/deleting exposes safe DOM/API hooks (determines agent capability).
6. Current stable selector set after any post-September site changes (testids, CSS-module hashes,
   Quill vs textarea in each composer state).
7. Multi-device behaviour: how the bridge is reached from the phone (tunnel only?), what the mobile
   composer/caret looks like.

---

*No app code was changed. The live bridge, userscript and server were not modified; investigation was
read-only except for harmless dummy-key probes against the bridge's routing (no valid credentials, no
billable calls).*
