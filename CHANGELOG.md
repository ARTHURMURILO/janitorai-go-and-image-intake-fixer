# Changelog

## Zen 3.0.3 — 2026-12-18

- **Long streamed generations are no longer cut at 5 minutes.** The Rust companion set reqwest's
  `.timeout(300s)` on streamed requests; reqwest's timeout is a *total* deadline that also wraps the
  response body, so a generation still streaming (e.g. a long reasoning pass) was killed mid-stream.
  Streams now have no total deadline: 300 s applies only while waiting for response headers, and the
  body gets an **idle** budget (reset on every chunk), matching the legacy Python bridge's
  `requests` read timeout. New `ZEN_STREAM_IDLE_TIMEOUT` env (default 300 s) tunes it.
  Proven by two integration tests: a stalled upstream is closed after the idle budget, and a stream
  that keeps trickling well past that budget in total duration is delivered complete.

## JanitorKit 2.2.0 — 2026-12-14

- **Zen assistant in the message editor, with context.** JanitorAI's native editor Assistant is
  context-blind by design (its own info popover: “Only this message provides chat context”). The
  Zen assistant button mounted in the editor header sends the target message **plus surrounding
  visible messages** and composer attachment tokens through your Zen bridge slot, with a free-text
  instruction (plus Shorter/Longer/More dialogue/More descriptive/Fix grammar chips). Result is a
  preview; **Keep** writes the editor textarea (you still press JanitorAI Save), **Regenerate**
  re-runs, **Discard** restores the original byte-for-byte. No composer duplicate: native composer
  Enhance already sends history (but has no instruction box), so the editor is where Zen adds value.
- Settings gain `assistant: { slotPath, model, key }` (key GM-stored, sent only to the learned
  bridge; empty key falls back to the tapped proxy key). One non-streaming bridge call per run.
- `messageEditor()` now treats an editor under a hidden ancestor as closed, so a collapsed editor
  can never hijack composer insertion.
- Research/design: [`docs/ASSISTANT.md`](docs/ASSISTANT.md) (JanitorAI native findings verified from
  the public bundle; dramaturg-style v1 scrapped).

## JanitorKit 2.1.0 — 2026-12-08

- **Long messages render media where it belongs.** The shared attachment tray put every image at the
  first link's position; each image/audio/file card now gets its own inline row directly under its
  own link (verified with a long multi-image message). No more all-pictures-at-the-top.
- **Cut/paste keeps the real thumbnail.** A chip re-adopted from pasted markdown now re-fetches the
  source image through the bridge and shows the actual thumbnail instead of a generic icon
  (cached with the same blob budget as inline message images).
- **Route-harness presets now assist the real Proxy URL.** Clicking a preset chip rewrites
  `#proxy-url` to the canonical endpoint (`…/v1/chat/completions`, `…/deepseek/v1/chat/completions`,
  `…/subq/v1/chat/completions`, …), preserving origin/port; you still click JanitorAI's Save.
  A collapsible **Recommended proxy URLs** table lists every slot's full URL with **Use** and
  **Copy**, so switching providers is copy/paste rather than remembering path aliases. Per-path
  preview editing remains preview-only (it never mutates the form). This also fixes the “special
  selector is not persistent after refresh” confusion: the persistent field is the Proxy URL itself.
- Editor input now refreshes attachment chips immediately (was on the 2.5 s poll).
- Research: [`docs/ASSISTANT.md`](docs/ASSISTANT.md) — the Assistant tab (formatter/editor) design,
  modelled on `dramaturg`'s agent pane + writer sub-agent (proposal → review hold → Apply/Discard).
- 15 jsdom tests, `tsc` clean; UI loop 95/100 on the new states.

## JanitorKit 2.0.3 — 2026-12-02 (larger text documents)

- Inline text-document cap raised from 1 MiB / 120k chars to **10 MiB / 4M chars** (~1M tokens of
  English). The byte cap is generous; the character cap is what maps onto a 1M-token context.
  10 MB of raw text is ~2.5M tokens, so it would not fit a 1M context — 4M chars is the honest
  ceiling. Larger attachments still show a clear rejection toast.

## JanitorKit 2.0.2 — 2026-12-02 (update-URL fix)

- Fix the userscript `@updateURL`/`@downloadURL` case: GitHub raw URLs are case-sensitive and the
  bundled URLs used `ARTHURMURILO` (404), so Tampermonkey auto-update had been silently failing.
  They now use the canonical `ArthurMurilo` case; `@namespace` stays untouched so the installed
  script keeps its identity. Older installs carry the broken URL in their own header and cannot
  self-heal — reinstall once from `https://<tunnel>/intake.user.js` (v2.0.2), then auto-update works.

## Zen 3.0.2 + JanitorKit 2.0.1 — 2026-12-02

- **Route harness is editable.** The model-editor card now has a "Proxy URL path" field prefilled
  from the configured URL, with presets built from the bridge slot table (`/v1`, `/deepseek/v1`,
  `/xiaomi/v1`, `/subq/v1`, `/inferx/v1`, aliases, customs), a reset link, and previews that never
  touch the saved proxy config. "Test through bridge" follows the edited path so a preset/key
  mismatch is one click away.
- **Removed the noisy model-prefix warning** from route previews (Rust + Python). The
  `slot`/`reason` line already answers "where does this go"; `model_prefix_match` remains in the
  JSON for diagnostics and the warning box wraps instead of clipping when a real warning exists.
- **Text-document attachments.** `.txt`, `.md`, `.markdown`, `.csv`, `.json`, YAML/XML, logs, config
  and source-code files are read locally in the browser and inserted into the composer as a clear,
  delimited `[[Attached document: name]] / <<<BEGIN DOCUMENT>>> ... <<<END DOCUMENT>>>` block. No
  bridge upload needed, works on vanilla JanitorAI, removable via its attachment chip. Caps:
  1 MiB / 120k characters per file.
- **New provider slots: SubQ and InferX**, with investigated quirk handling:
  - SubQ (`/subq/v1`, `SUBQ_URL`, `https://api.subq.ai/v1`): forces temperature `1`, drops
    `logprobs`/`logit_bias`/legacy `functions`/`audio`/`modalities`/`web_search_options`, moves
    `max_completion_tokens` -> `max_tokens`, maps reasoning `none` -> `low`, keeps only inline image
    data URLs and PDF file parts (unsupported parts become text placeholders, never a 400).
  - InferX (`/inferx/v1`, `INFERX_URL`, `https://model.inferx.net/endpoints/v1`): vLLM-backed;
    downgrades `developer` -> `system`, sends `max_tokens`, maps thinking requests to
    `chat_template_kwargs.thinking.enabled` for DeepSeek/GLM.
  - Both advertise `compat` in `/capabilities.slots`, report rewrites in `X-Zen-Compat` +
    diagnostics, and are covered by Rust unit/integration and Python tests.

## Zen 3.0.1 + JanitorKit 2.0.0 review fixes — 2026-12-02

From the independent review (`docs/reviews/2026-12-02-review.md`):
- **Streamed 401s now get the in-chat explanation** in both the Rust companion and Python 2.12:
  a 4xx on a streaming chat request is buffered, redacted and enriched before being returned
  (verified live: `stream:true` + wrong key → JSON `[zen: routed to opencode …]` with 401).
- **Composer actions remount** after React replaces the control row (was a permanent loss of the
  attach/Zen buttons); the chip strip no longer rebuilds ~3×/s (signature-gated), attachments and
  blob caches are cleared on chat navigation, uploads cancelled by removal no longer re-insert, and
  the image blob cache is byte-capped.
- **Manual bridge recovery**: the Zen sheet now has a Bridge URL field + Save & verify, plus Forget;
  a fresh device is recoverable even when the page tap is blocked.
- **TypeScript actually typechecks now** (`src/globals.d.ts`, `npm run typecheck`, wired into
  `npm test`); 12 jsdom tests including remount and manual-bridge coverage.
- a11y/UX: inline references keep their text, chip buttons are 28px targets, modal Escape restores
  focus, lightbox has a labelled dialog + close button, error toasts are `role=alert`; route-harness
  test cost is visible copy; audio picker accepts only wav/mp3.
- Bridge: `IMAGE_INTAKE=0` no longer disables audio/files; capabilities `store.open` is honest;
  `X-Zen-Intake` is actually emitted; bridge-internal headers are never forwarded upstream; redirect
  hops are SSRF-revalidated even for the bridge's own host; previously stored media keeps serving
  when a kind is disabled; Python 2.12 staged on the server for rollback.

## Zen companion 3.0.0 (Rust) — 2026-12-02

- **Cut over on the live server**: the tunnel now points at the Rust `zen` companion
  (`crates/`, one binary) instead of Flask. Same wire contract (`docs/protocol/bridge-v3.md`),
  verified with a golden corpus recorded from the Python bridge (`tests/duel`, 99/99 checks) and
  143 Rust tests; `~/zen/rollback-python.sh` restores the Python 2.11 bridge in one command.
- axum/tokio/reqwest streaming passthrough, route decisions with reasons, redacted diagnostics
  ring + `/debug/*`, owner-gated admin plane, `zen doctor` / `migrate-store` / `check-config`.
- Image intake parity (4-cap, dedupe, SSRF, downscale without upscaling) plus opt-in multimodal
  parts (`ZEN_MEDIA_AUDIO`, `ZEN_MEDIA_FILES`; `MEDIA_*` aliases); sha256 store dedupe across
  existing files (verified: an upload of an existing image's bytes reuses the existing URL,
  including the 9 duplicate groups already in the store).
- Embedded control panel (loopback `127.0.0.1:8082/control`): overview, request inspector with
  route reason/model/key fingerprint/hints, config + warnings, doctor, store/dedupe stats.
  Desktop UI audit 99/100, mobile overflow fixed (99/100).
- The Python bridge remains in the repo as the reference/rollback; 2.11 added the same opt-in
  multimodal intake.

## Bridge 2.11 — 2026-12-02

- **Multimodal intake (opt-in):** `[audio](url)`/`[audio:name](url)` and `[file:name.pdf](url)`/
  `[file](url)` links in user/assistant messages can now become provider content parts:
  `input_audio` for wav/mp3, `file` (PDF) or extracted text for txt/md/csv/json. Off by default
  per kind because support is per model: `MEDIA_AUDIO=1`, `MEDIA_FILES=1`
  (`MEDIA_MAX_AUDIO`, `MEDIA_MAX_FILES`, `MEDIA_TEXT_MAX_CHARS` tune it). Unsupported formats and
  fetch failures leave the original link visible; `/capabilities` advertises the enabled kinds so
  the browser layer only shows the matching attachment types.
- Self-hosted store accepts the enabled media extensions when their kind is enabled (same size cap,
  strict name pattern, `nosniff`); image behavior and existing links unchanged.
- `test_media.py` covers part shapes, stripping rules, budgets, flag-off passthrough and store
  serving.

## Bridge 2.10 + JanitorKit 2.0.0 — 2026-12-02

### Bridge 2.10 — the wrong-slot 401 is fixed
- **Model-name self-routing is OFF by default** (`ZEN_MODEL_ROUTING=1` opts back in). OpenCode Go
  serves `MiMo-V2.6-*` and DeepSeek models, so 2.9's convenience forwarded those requests — and the
  configured key — to Xiaomi/DeepSeek's API. That was the "401 Invalid API Key with a valid key"
  incident; the bridge now keeps `/v1` on OpenCode unless you ask otherwise.
- **Every proxied response says what happened:** `X-Zen-Request-Id`, `X-Zen-Slot`,
  `X-Zen-Route-Reason`, `X-Zen-Key-Fp`, `X-Zen-Upstream-Status`; log lines include
  `req/slot/reason/model/key fingerprint`.
- **Upstream errors explain themselves in chat:** JSON error messages get a `[zen: routed to …
  because …]` suffix (disable with `ZEN_ERROR_ENRICH=0`), so a wrong-provider 401 tells you why.
- **Owner-only diagnostics:** `GET /debug/last`, `/debug/requests/<id>`, `/debug/last401`,
  `/debug/config` (ring buffer with redacted upstream error bodies, route reasons, hints).
  `GET /capabilities` and public `POST /route/preview` feed the browser layer's route harness.
- **Intake runs after routing**, so unroutable paths and refused forwards can no longer make the
  bridge fetch images on an unauthenticated caller's behalf.
- New `test_routing.py`: the MiMo-on-`/v1` regression, previews, headers, enrichment, ring buffer,
  owner gate, streaming passthrough and forward-refusal checks.

### JanitorKit 2.0.0 — browser layer rewrite
- **Composer-first UI:** attach + Zen buttons live inside the JanitorAI composer; the floating
  cluster is gone (kept only as a fallback when the composer cannot be found).
- **Attachment chips** derived from the composer markdown: per-file uploading/ready/failed state,
  remove, retry.
- **Inline attachment tray** in messages: rendered images with lightbox, playable audio cards, file
  cards, and dead links restored as normal links.
- **Model-editor route harness:** inside the proxy configuration editor, shows which bridge slot a
  URL + model routes to and why (`/route/preview`), plus an explicit tiny test chat through the
  bridge using the key in the form (never stored or logged).
- **Zen quick sheet:** connection/version/store status, attachment kinds, re-learn, capability
  refresh, redacted diagnostics copy.
- Capability-driven kinds (images now; audio/files unlock when the bridge advertises them), site
  CSS-variable theming (light+dark), accessible modal (focus trap/Escape), 44px targets.
- TypeScript+esbuild bundle, jsdom tests and a mock JanitorAI page for visual/regression work.

### Docs & tooling
- `docs/PLAN.md` — consolidated exploration + roadmap.
- `docs/jai/DOM.md`, `docs/jai/API.md`, `docs/jai/CAPTURE.md` + `docs/jai/generated/*` — DOM/API maps
  derived from the real production frontend bundle (public assets; no login).
- `tools/probe/extract_bundle.py` (safe public-bundle extractor) and `tools/probe/floorp_bidi.py`
  (authorized logged-in mapping; Cloudflare caveat documented).
- Rust `zen` companion work in `crates/` is in progress (see the plan).


## Bridge 2.9
- **Route slots: one tunnel, every API** (the CSP-proof multi API design).
  JanitorAI allows one proxy origin per config, so the bridge answers with
  paths instead: `/hemmingway`, `/deepseek`, `/xiaomi` (plus short forms)
  join the original routing, and `/custom1` + `/custom2` appear when
  `CUSTOM1_URL` / `CUSTOM2_URL` are set to any OpenAI compatible endpoint.
  Switching APIs means editing only the path in JanitorAI's proxy URL.
- **Keys are never stored server side**: the `Authorization` header of the
  active JanitorAI configuration is forwarded untouched to whichever slot
  the path selected.
- **Model names self-route** on a generic `/v1`: `deepseek-*`, `mimo-*` /
  `xiaomi-*`, `hemmingway-*`. A bare slot root POST maps to chat
  completions. `UPSTREAM_URL` now simply overrides the opencode slot base.

## Bridge 2.8
- **CSP-proof "any API" routing**: JanitorAI's Content-Security-Policy only
  allows its configured proxy origin, so the forward toggle's in-page
  reroute gets blocked (`connect-src` violation, generic `NetworkError`).
  The supported pattern is now "point JanitorAI at the bridge, point the
  bridge at the API": `UPSTREAM_URL=https://api.xiaomimimo.com/v1` repoints
  the default route at any OpenAI compatible API (model list, chat, image
  intake), and `x-opencode-session` is no longer sent when the base is not
  OpenCode.

## Bridge 2.7 and userscript 1.9.2
- **Open by default (the silly images model)**: no token needed to upload.
  Abuse control is a store quota instead: `IMAGE_DIR_MAX_BYTES` (2 GiB by
  default) with oldest-first eviction on every upload. Setting
  `IMAGE_UPLOAD_TOKEN=on` (or a fixed value) opts into the full token,
  binding and owner-key system for the security conscious.
- **Forward mode needs no key ceremony**: the relay uses whatever API key
  JanitorAI was configured with; the target only has to be an https origin
  speaking an OpenAI compatible API. No `OWNER_KEY_SHA256` step needed for
  third-party APIs such as Xiaomi.
- The ⚙ sheet now reports "open store (no token needed)" instead of
  promising a token that will never come.

## Bridge 2.6
- **Multiple owner keys**: `OWNER_KEY_SHA256` now accepts a comma separated
  list and is unioned with the trust-on-first-use pin instead of replacing
  it. Needed for forward mode, where JanitorAI's one key slot holds the
  target API's key (Xiaomi etc.): add its hash once and forwarding, binding
  and auto-bind all work with it.
- **Honest forward failures**: a forward request that is refused (key not in
  the owner set, non-https target, private host) now returns 403 with the
  exact reason and the fix, instead of silently falling through to the
  default upstream where it surfaced as a misleading 401.

## Bridge 2.5 and userscript 1.9.1
- **Bind without spending a message**: `/img/token` accepts the pinned owner
  key in `Authorization` and binds the caller immediately, forwarding nothing
  upstream (no chat, no model call, no tokens). The userscript observes the
  key from the page's own API traffic and probes it whenever the upload token
  is missing, so rebinding after a rotation, a new device or TTL expiry is
  automatic. Trust on first use stays exclusive to successful chats, so an
  unknown key cannot bootstrap through this door.

## Bridge 2.4 and userscript 1.9.0
- **Forward mode** (opt in): point JanitorAI at any API you like and tick
  "Route other APIs through my bridge"; calls are rerouted through your
  bridge and relayed to the origin you configured, with image intake intact.
  Owner key only, https only, public hosts only.
- **Learn trust**: auto-learn now requires a tunnel/LAN hostname, a signed
  event, and a passing `/healthz` proof that the host really is the bridge.
  A learned URL is pinned (clear it in Advanced to re-learn); on boot, a base
  that answers like something else is forgotten automatically.
- **Password manager fix**: the settings fields no longer look like a login
  form, so browsers stop offering to save your bridge URL and token as
  janitorai.com credentials (which then autofilled on the home screen).
  Delete any previously saved janitorai.com entry in about:logins to finish
  cleaning up.

## Bridge 2.3 — 2026-09-21
Security release (see AUDIT-REPORT.md):
- **Fixed a real exposure:** `/img/.upload-token` was publicly readable; the
  image store now serves only files it created (strict name pattern) and
  secrets moved to `~/.config/zen-proxy/`.
- `/img/*` no longer sends CORS headers (no drive-by token reads).
- Device binding now requires the owner's key (pinned on first success;
  `OWNER_KEY_SHA256` for explicit setups).
- Intake fetches are SSRF-gated (no loopback/link-local/private targets,
  per-hop redirect validation, bare-hostname allowlist).
- IPv4-mapped/IPv6 correctness in the private-IP check; XFF trusted only from
  the tunnel peer; constant-time token compare; body-size and pixel guards;
  upload errors no longer leak exception text; bounds on the failure cache.
- Failed fetches no longer strip their link from the message text.

## Userscript 1.8.0 — 2026-09-21
- Bridge-learning events are nonce-signed (a page script can no longer
  repoint uploads at an attacker host).
- Upload token is no longer written into the DOM; the settings field is
  write-only.
- Preview fetches: `anonymous: true`, `image/*` content-type check, 20 MB cap,
  private-host block, and the privileged GM path only for the bridge/ngrok
  hosts.
- localStorage learning anchored to config-looking keys + https only; a
  changed bridge URL now raises a toast.
- Automatic recovery when the bridge token rotates (clear → re-bootstrap →
  retry once).

## Userscript 1.7.1 / 1.7.0
- Drag & drop (files or an image link) with a drop overlay; non-image drops
  left to the page.
- Attach/paste/drop inserts at the caret when a message editor is open.
- Renderer is chat-only; per-link figures with self-healing against React
  re-renders; dead links stay as links.
