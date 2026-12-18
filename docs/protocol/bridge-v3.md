# bridge-v3 — frozen HTTP contract for the Rust `zen` companion

**Status:** frozen for v3.0.0. Reference implementation: the legacy Python bridge
(`zen-cors-proxy.py`, v2.10 contract; the working tree at recording time reports v2.11) + the
Rust workspace under `crates/`. This document is the contract the Rust rewrite ports and the
behavioral tests (`cargo test --workspace`) pin.

- Version: `3.0.0` (`/healthz` → `{"ok":true,"v":"3.0.0"}`).
- Public listener: `0.0.0.0:8081` (`PORT`, `ZEN_BIND`); one tunnel origin serves every API.
- Admin listener: `127.0.0.1:8082` (`ADMIN_PORT`, `ADMIN_BIND`); never the public port.
- Wire contract for JanitorAI is unchanged: point the proxy base URL at `/v1` and paste the
  provider key; image links in message text become OpenAI `image_url` parts server-side.

---

## 1. Configuration (env vars)

All values are read from the process environment at startup (no config file in v3.0).

| var | default | meaning |
|---|---|---|
| `PORT` | `8081` | public listen port |
| `ZEN_BIND` | `0.0.0.0` | public bind address |
| `LOG_LEVEL` | `INFO` | tracing level (`RUST_LOG` overrides) |
| `UPSTREAM_URL` | `https://opencode.ai/zen/go/v1` | opencode slot base (bare origins get `/v1`) |
| `HEMMINGWAY_URL` | `https://hemmingway.io/v1` | hemmingway slot base |
| `DEEPSEEK_URL` | `https://api.deepseek.com/v1` | deepseek slot base |
| `XIAOMI_URL` | `https://api.xiaomimimo.com/v1` | xiaomi slot base |
| `SUBQ_URL` | `https://api.subq.ai/v1` | subq slot base |
| `INFERX_URL` | `https://model.inferx.net/endpoints/v1` | inferx slot base (tenant-scoped in the InferX Console) |
| `CUSTOM1_URL`, `CUSTOM2_URL` | unset | extra slots; absent unless set |
| `PROXY_USER_AGENT` | `janitorai-bridge/3.0.0` | UA tag/token presented upstream |
| `SESSION_FILE` | `~/.zen-proxy-default-session` | persisted default OpenCode session id |
| `ZEN_MODEL_ROUTING` | `0` | **opt-in** model-name routing (see §5.1; keep off) |
| `ZEN_ERROR_ENRICH` | `1` | append `[zen: …]` context to upstream JSON error messages |
| `ZEN_DEBUG_TOKEN` | unset | constant-time token for remote `/debug/*` owner access |
| `ZEN_DEBUG_RING` | `200` (min 10) | in-memory exchange ring size |
| `ZEN_STREAM_IDLE_TIMEOUT` | `300` | seconds the upstream may stay silent on a streamed response before the bridge closes it (idle budget, not a cap on total generation time) |
| `IMAGE_INTAKE` | `1` | master switch for image intake |
| `IMAGE_INTAKE_MAX_IMAGES` | `4` | max attached images per request |
| `IMAGE_INTAKE_LAST_N` | `0` | only the last N *eligible* messages (0 = all) |
| `IMAGE_INTAKE_MAX_DIM` | `1568` | downscale longest side; `0` = never |
| `IMAGE_INTAKE_MAX_BYTES` | `12 MiB` | per-image fetch + upload byte cap |
| `IMAGE_INTAKE_MAX_PIXELS` | `50000000` | decode guard (2× refuses decode) |
| `IMAGE_INTAKE_HOSTS` | empty = all | comma host allowlist (bare hostnames) |
| `IMAGE_INTAKE_CACHE` | `128` | LRU data-URL entries |
| `ZEN_MEDIA_AUDIO` | `0` | **opt-in** audio links (`[audio](url)`) → `input_audio` parts (wav/mp3 only, no transcoding); `MEDIA_AUDIO` is accepted as an alias |
| `ZEN_MEDIA_FILES` | `0` | **opt-in** file links (`[file](url)`, `[file:name.pdf](url)`) → `file` parts (PDF/text only, no extraction); `MEDIA_FILES` is accepted as an alias |
| `ZEN_MEDIA_MAX_AUDIO` | `1` | max audio parts per request |
| `ZEN_MEDIA_MAX_FILES` | `2` | max file parts per request |
| `IMAGE_DIR` | `~/Documents/zen-images` | flat image store |
| `IMAGE_DIR_MAX_BYTES` | `2 GiB` | store quota, oldest-first eviction (0 = unlimited) |
| `IMAGE_PUBLIC_HOST` | unset | public base for upload URLs; enables loopback self-fetch |
| `IMAGE_UPLOAD_TOKEN` | unset = open | `on` generates+persists a token; other values enforced |
| `ZEN_CONFIG_DIR` | `~/.config/zen-proxy` | upload token + owner-key pin (never in `IMAGE_DIR`) |
| `USERSCRIPT_FILE` | repo userscript | file served at `/intake.user.js` |
| `OWNER_KEY_SHA256` | unset | comma list of owner key hashes (union with TOFU pin) |
| `ADMIN_PORT` | `8082` | loopback admin/control port |
| `ADMIN_BIND` | `127.0.0.1` | admin bind address |
| `ZEN_ADMIN_TOKEN` | unset | optional admin token; admin is always loopback-only by default |

Hard request-body ceiling: `IMAGE_INTAKE_MAX_BYTES * 1.45 + 1 MiB` (Flask parity), now
answered as JSON `413` (see §8).

---

## 2. Public routes

| method(s) | path | status | CORS | shape |
|---|---|---|---|---|
| GET | `/` | 200 | yes | info JSON (§3.1) |
| GET | `/healthz` | 200 | yes | `{"ok":true,"v":"3.0.0"}` |
| GET | `/v1`, `/zen/v1` | 200 | yes | info JSON |
| GET | `/models` | passthrough | yes | opencode `/models` proxy |
| GET | `/capabilities` | 200 | yes | features/limits/store.open (§3.2) |
| GET, POST | `/route/preview` | 200 | yes | dry-run route decision (§3.3) |
| GET | `/intake.user.js` | 200 / 404 | yes | userscript bytes, `text/javascript`, `Content-Disposition: attachment` |
| GET | `/img/token` | 200 / 403 | **no** | open store: `{"ok":true,"token":"","auth":"disabled"}` (§8.3) |
| POST | `/img/upload` | 200 / 400 / 401 / 413 | **no** | multipart `file` or JSON `{name,data}` (§8.1) |
| GET | `/img/<name>` | 200 / 404 | **no** | stored image (§8.2) |
| GET | `/debug/ping` | 200 / 404 | **no** | owner-only |
| GET | `/debug/last?n=&errors=` | 200 / 404 | **no** | owner-only ring (§7.2) |
| GET | `/debug/requests/<req_id>` | 200 / 404 | **no** | owner-only one entry |
| GET | `/debug/last401` | 200 / 404 | **no** | owner-only recent 401s |
| GET | `/debug/config` | 200 / 404 | **no** | owner-only effective config |
| GET, POST | `/debug/route` | 200 / 404 | **no** | owner-only route preview |
| OPTIONS | any non-`/img/*` | 204 | yes | preflight; echoes `Access-Control-Request-Headers`, exposes `X-Zen-*` |
| OPTIONS | any `/img/*` | 204 | **no** | no CORS grant |
| GET, POST, PUT, DELETE, PATCH | `/<*path>` (catch-all) | proxy status | yes | routed proxy (§5) |

Owner-only `/debug/*` responses are `404` (`{"error":{"message":"Not found","type":"invalid_request_error"}}`)
for every caller that is not the owner: direct loopback/private peer with **no** `X-Forwarded-For`,
or any caller presenting the configured `ZEN_DEBUG_TOKEN` in `X-Zen-Debug-Token` (constant-time).
`/debug/*` and `/img/*` never send CORS headers.

Unknown non-catch-all methods return axum's `405` with an empty body (documented deviation from
Flask's HTML 405); catch-all paths accept GET/POST/PUT/DELETE/PATCH and auto-HEAD on GET routes.

---

## 3. JSON shapes

### 3.1 Info body (`/`, `/v1`, `/zen/v1`)

```json
{
  "status": "ok",
  "proxy": "janitorai-zen/3.0.0",
  "upstreams": {"opencode": "https://opencode.ai/zen/go/v1", "hemmingway": "...", "...": "..."},
  "usage": "Point JanitorAI base URL at /v1 ...",
  "endpoints": ["/v1/models", "/v1/chat/completions", "/healthz", "/capabilities", "/route/preview"]
}
```

### 3.2 Capabilities

```json
{
  "ok": true, "v": "3.0.0",
  "features": {"images": true, "audio": false, "files": false, "video": false,
               "model_routing": false, "error_enrich": true,
               "diagnostics": true, "route_preview": true},
  "slots": [{"name": "opencode", "label": "OpenCode Go",
             "paths": ["/zen/go", "/zen"], "model_prefixes": [], "compat": null},
            {"name": "subq", "label": "SubQ",
             "paths": ["/subq", "/sq"], "model_prefixes": ["subq"], "compat": "subq"},
            {"name": "inferx", "label": "InferX",
             "paths": ["/inferx", "/ix"], "model_prefixes": [], "compat": "inferx"}],
  "limits": {"max_images": 4, "max_dim": 1568, "max_image_bytes": 12582912,
             "last_n": 0, "max_audio": 1, "max_files": 2},
  "store": {"open": true}
}
```

### 3.3 Route preview (`POST|GET /route/preview`, public, never forwards)

Request fields (all optional): `path` (default `/v1/chat/completions`), `method` (default `POST`),
`model`, `headers` (object), `authorization`, `body` (object or string), `messages`, `stream`.
Response:

```json
{
  "ok": true, "path": "/v1/chat/completions", "method": "POST",
  "slot": "opencode", "upstream_suffix": "/chat/completions", "reason": "default",
  "model": "MiMo-V2.6-Flash", "stream": false, "messages": 3,
  "key_fp": "7d9fe7e6",
  "model_routing": false,
  "model_prefix_match": {"slot": "xiaomi", "prefix": "mimo"},
  "warnings": []
}
```

`slot`, `upstream_suffix`, `reason` are `null` when no route matches (`ok:false`). The response never
contains the key, only the 8-hex fingerprint. When model-name routing is disabled (the default) no
warning is emitted: the `slot`/`reason` pair already says where the request goes, and
`model_prefix_match` stays available for diagnostics. `warnings` is reserved for real risks (opt-in
self-routing, non-bearer authorization, unroutable paths).

---

## 4. Error shapes

```json
{"error": {"message": "...", "type": "invalid_request_error"}}
{"error": {"message": "...", "type": "auth_error"}}
{"error": {"message": "...", "type": "proxy_error"}}
{"error": {"message": "...", "type": "proxy_error", "code": 401}}
{"error": {"message": "...", "type": "not_found"}}
```

- Route 404: `{"error":{"message":"Not found: <path>. Use /v1/... ","type":"invalid_request_error"}}`
  (trailing space preserved from the Python contract).
- Forward refusal: `403`, `{"error":{"message":"Forward refused: <reason>","type":"proxy_error"}}`.
- Transport failure: `502` (`Connection to upstream failed: … [req_id]`) or `504`
  (`Upstream request timed out [req_id]`), `type: proxy_error`.
- Request body too large: `413` JSON `Request body too large` (improvement over Flask's HTML 413).
- Upstream errors keep their status/body; enrichment only appends to the message (§5.6).

---

## 5. Proxy semantics

### 5.1 Routing precedence → `RouteDecision {slot, upstream_suffix, reason}`

Resolution order (first match wins, `reason` is the diagnostic string):

1. **Path prefix** — slot aliases: opencode `/zen/go`, `/zen`; hemmingway `/hemmingway`, `/hw`;
   deepseek `/deepseek`, `/ds`; xiaomi `/xiaomi`, `/mimo`; subq `/subq`, `/sq`; inferx
   `/inferx`, `/ix`; custom1 `/custom1`, `/c1`; custom2 `/custom2`, `/c2` (custom slots only when
   their env URL is set). Reason `path:<alias>`.
2. **Header** — `X-Upstream` or `X-Zen-Upstream` naming a configured slot. Reason `header:x-upstream`.
3. **Key prefix** — `Authorization: Bearer hemmingway_live_…` selects hemmingway. Reason
   `key-prefix:<prefix>`.
4. **Model prefix** — `hemmingway*`, `deepseek*`, `mimo*`/`xiaomi*` — **only when
   `ZEN_MODEL_ROUTING=1`**. Reason `model-prefix:<prefix>`. Default OFF: this is the 2026-12-02
   401 fix (an OpenCode Go key must not be sent to Xiaomi/DeepSeek because the *model name* matched).
5. **Default** — `opencode`. Reason `default`.

Forward mode (`X-Zen-Forward-Origin`) bypasses the slot table; reason `forward` (slot label `forward`).

`strip_api_prefix` on the public path:

| public path | upstream suffix |
|---|---|
| `/zen/go/v1/...`, `/zen/v1/...`, `/v1/...` | `/<rest>` (`/v1/chat/completions` → `/chat/completions`) |
| `/v1`, `/zen/v1`, `/zen/go/v1` GET | `/` |
| POST `/v1` (or bare `/`) with a chat body (`messages` list) | `/chat/completions` |
| `/models`, `/chat/completions`, `/responses`, `/messages` and sub-paths | unchanged |
| anything else with no slot/header/key/default match | `404` |

### 5.2 Request lifecycle (order matters)

```
read body (<= max_body_bytes) → generate req_id → parse body facts (model/stream/messages)
→ validate X-Zen-Forward-Origin (refuse 403 before any outbound fetch)
→ resolve route (unroutable → 404 before any outbound fetch)
→ image intake ONLY NOW (routing succeeded; forward target validated)
→ build upstream headers → send (stream or buffered) → passthrough + diagnostics
```

### 5.2b Provider quirk profiles (`compat`)

Slots may carry a `compat` profile (advertised in `/capabilities.slots[].compat`) that rewrites a
chat-completions JSON body just before forwarding. The rewrite is deterministic, logged as
`compat_notes` in the diagnostics ring, and summarised in the `X-Zen-Compat` response header.

- **`subq`** (SubQ Savant): temperature is fixed at `1` (anything else is rejected); drops
  `logprobs`, `top_logprobs`, `logit_bias`, `web_search_options`, `audio`, `modalities`,
  legacy `functions`/`function_call`; moves `max_completion_tokens` → `max_tokens`; floors
  `max_tokens` at 1; maps `reasoning_effort: "none"` → `"low"` (reasoning cannot be disabled);
  rejects remote image URLs (inline `data:` only) and audio/non-PDF file parts, which are replaced
  with a short text placeholder so one unsupported part cannot fail the whole chat.
- **`inferx`** (vLLM-backed OpenAI-compatible endpoints): `developer` → `system` role;
  `max_completion_tokens` → `max_tokens`; removes `reasoning_effort`/`reasoning`/`thinking` and maps
  them to `chat_template_kwargs.thinking.enabled` for `deepseek*`/`glm*` models.

Other slots (opencode, hemmingway, deepseek, xiaomi, custom) are passed through untouched.

### 5.3 Forwarded headers (whitelist)

Forwarded untouched: `Authorization`, `Content-Type`, `Accept`, `Accept-Language`,
`Accept-Encoding`, any `x-*`, `anthropic-*`, `openai-*`, `stainless-*`.

Stripped: hop-by-hop (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, `Keep-Alive`,
`Proxy-Authenticate`, `Proxy-Authorization`, `TE`, `Trailer`, `Upgrade`), privacy headers
(`X-Forwarded-For/-Host/-Proto`, `X-Real-IP`, `Forwarded`), bridge-internal routing headers
(`X-Zen-Forward-Origin`, `X-Upstream`, `X-Zen-Upstream`), cookies/origin/referer and everything not
whitelisted. `User-Agent`: generic SDK UAs (`python-requests`, `curl/`, `go-http-client`, `axios`,
`node-fetch`, …) are replaced with the slot UA tag; a real browser UA is kept as
`<tag> (via <ua:120>)`.

`x-opencode-session` is injected only for the opencode slot when the configured base contains
`opencode` and the request is not a neutral forward. Session id precedence: client
`x-opencode-session` → native session headers (`x-session-id`, `x-codex-session`,
`x-claude-code-session`, `anthropic-session-id`, any `x-*session*`) → body fields
(`session_id`, `sessionId`, `conversation_id`, `conversationId`, `chat_id`, `chatId`, `user`
via UUIDv5) → deterministic per-key `UUIDv5(NAMESPACE_URL, "zen-bridge:"+sha256(auth)[:16])` →
persisted `SESSION_FILE`.

### 5.4 Streaming

Stream if the JSON body has `"stream": true` **or** `Accept` contains `text/event-stream`.
Response: upstream status, upstream headers copied except `transfer-encoding`, `content-encoding`,
`content-length`, `connection`; `Content-Type` forced from upstream (default `text/event-stream`);
CORS + `X-Zen-*` headers added; no `Content-Length`; body is an unbuffered passthrough stream.
The first 4 KiB of a `>=400` stream body is captured for diagnostics when the stream ends or the
client disconnects (redacted).

### 5.5 Buffered

Upstream fully buffered (timeout 120 s connect/read; streaming uses 300 s read). Response carries
CORS + `Content-Type` + `X-Zen-*`; other upstream headers are not copied (Python parity).
On `>=400`:
- JSON body: with `ZEN_ERROR_ENRICH=1`, `error.message`/`message`/`detail` gets
  `"  [zen: routed to <slot> because <reason>; model <model>; upstream <host+path> answered <status>; <first hint> | req <req_id>]"` appended. Status and other fields unchanged.
- HTML body: replaced by an honest JSON `proxy_error` naming the HTML/WAF/portal page and the
  route reason; status preserved. It is **not** relabelled `invalid API path`.
- Other bodies pass through unchanged.

### 5.6 OpenCode MissingSessionID self-heal

If the opencode slot request gets `400` and the response body contains `MissingSessionID` (stream or
buffered), retry exactly once with `x-opencode-session: DEFAULT_SESSION`. The retry is recorded in
diagnostics (`retried: true`). Neutral forward requests never retry.

### 5.7 Redirects / proxies

Upstream redirects are followed with reqwest's default policy (max 10, sensitive headers stripped on
cross-host), so a cross-host redirect drops `Authorization` like `requests` did. The final URL and
redirect chain are **not** exposed (reqwest does not surface response history) — parity gap, §11.

---

## 6. Image intake

Trigger: `IMAGE_INTAKE=1` and a JSON body containing `messages` (a list) and at least one `![` or a
bare image URL. Only `user` and `assistant` message content is rewritten; `system`/other roles stay
untouched. `content` may be a string or an array of parts (text parts are rewritten, non-text parts
kept, attached image parts appended at the end).

Extraction rules:
- Markdown: `![alt](https://…)` (tolerates whitespace after `(`, stops at whitespace/`)`/`]`/quotes/
  `>`/`,`/`;`, tolerates malformed trailing quote/paren).
- Bare: absolute `http(s)` URL ending in `.png/.jpg/.jpeg/.webp/.gif` (optional query), skipped when
  immediately preceded by `(`, `)`, `[`, `]` (so ordinary markdown links are never hijacked).
- Markdown URLs are collected first, then bare URLs in the markdown-removed remainder; dedupe exact
  URLs across the whole request.
- Budget: at most `IMAGE_INTAKE_MAX_IMAGES` distinct URLs per request, spent **newest message first**
  and attached once at the newest mention; older duplicate mentions stay text. `IMAGE_INTAKE_LAST_N`
  keeps only the last N eligible messages.

Fetch: per-URL LRU (`IMAGE_INTAKE_CACHE` entries) of data URLs + 60 s negative cache. SSRF gate:
http(s) only, resolve the hostname and require **every** address public (loopback/private/link-local/
metadata/reserved refused), re-check every redirect hop (max 3), browser-ish UA/Accept, 200 only,
hard `IMAGE_INTAKE_MAX_BYTES` cap, 8 s connect / 30 s read. `IMAGE_INTAKE_HOSTS` allowlist compares
bare hostnames. Self-hosted URLs (`IMAGE_PUBLIC_HOST + /img/…`) are fetched via
`http://127.0.0.1:<PORT>` intentionally (bypasses the public-IP gate); with no `IMAGE_PUBLIC_HOST`
the store shortcut is unavailable.

Encoding: decode with the Rust `image` crate; already-small images (longest side ≤
`IMAGE_INTAKE_MAX_DIM`) pass through byte-identically (small animated GIFs stay animated); larger
images are downscaled to the longest side with Lanczos3 and **never upscaled** (Python bug fixed);
alpha → PNG, otherwise JPEG quality 85. Pre-decode pixel guard: `> 2×MAX_PIXELS` passes through
undecoded. Output part shape:
`{"type":"image_url","image_url":{"url":"data:<mime>;base64,<one line>"}}`, preceded by a text part
when text remains. Only attached URLs are stripped from the text: failed fetches leave their link
visible. Non-image 200 bodies are rejected (`link kept`) instead of being embedded as JPEGs.

### 6.1 Multimedia v1 (opt-in, conservative)

Behind `ZEN_MEDIA_AUDIO=1` / `ZEN_MEDIA_FILES=1` (both default **off**), additional link
forms are recognised in `user`/`assistant` text (images above are unchanged):

```
[audio](https://host/voice.wav)          # -> {"type":"input_audio","input_audio":{"data":"<b64>","format":"wav"}}
[audio](https://host/song.mp3)           # -> ... "format":"mp3"
[file:report.pdf](https://host/r.pdf)    # -> {"type":"file","file":{"filename":"report.pdf","file_data":"<b64>"}}
[file](https://host/notes.txt)           # filename from URL basename
[video](https://host/clip.mp4)           # link-only in v1 (never converted)
```

Rules:
- Ordinary `[label](url)` links are never hijacked; only the keyword forms are media.
- Bytes are sniffed: audio requires a WAV (`RIFF….WAVE`) or MP3 (`ID3`/frame sync) container;
  files require `%PDF-` or valid mostly-UTF-8 text. Mismatches/unknown binaries stay as text.
- No transcoding, no in-process PDF parsing in v1; the same SSRF/redirect/byte guards as images
  apply (`IMAGE_INTAKE_MAX_BYTES` is the per-media cap).
- Budgets: images per `IMAGE_INTAKE_MAX_IMAGES`; audio per `ZEN_MEDIA_MAX_AUDIO` (1);
  files per `ZEN_MEDIA_MAX_FILES` (2). Dedupe and newest-first planning are shared with images.
- Unsupported/disabled/failed refs stay visible; only converted URLs are stripped. Skip reasons
  are aggregated as `kind=count(reason)` (e.g. `file=1(disabled)`) in the `X-Zen-Intake-Skipped`
  response header and in the ring entry's `intake_skipped` array.
- `/capabilities` advertises `features.audio` / `features.files` and `limits.max_audio` /
  `limits.max_files`, so the userscript can unlock chips only when the bridge supports them.

---

## 7. Diagnostics

### 7.1 Response headers (all proxied responses; exposed via CORS)

`X-Zen-Request-Id`, `X-Zen-Slot`, `X-Zen-Route-Reason`, `X-Zen-Key-Fp`, `X-Zen-Upstream-Status`
(`X-Zen-Key-Fp: none` when no `Authorization`), plus `X-Zen-Intake-Skipped` when intake skipped
media (`audio=1(disabled), file=1(unsupported-type)`) and `X-Zen-Compat` when a provider quirk
profile rewrote the request body (e.g. `subq:temperature=1, subq:dropped-logprobs`). CORS
`Access-Control-Expose-Headers` includes these.
Key fingerprint = first 8 hex of `sha256(bearer token)`, never the key.

### 7.2 Ring buffer + endpoints (owner-only)

Bounded in-memory ring (`ZEN_DEBUG_RING`, default 200) of exchanges:
`{req_id, ts, method, path, slot, route_reason, model, stream, messages, key_fp, forward,
forward_origin, upstream_url, upstream_suffix, upstream_status, upstream_content_type,
upstream_headers (subset), upstream_body (redacted, errors only, ~4 KiB), duration_ms, hints,
request_bytes, intake_images, retried}`.
Transport errors use negative `upstream_status`: `-1` connection, `-2` timeout, `-3` other.
`GET /debug/last?n=20&errors=1` → `{"ok":true,"count":<filtered total>,"entries":[<last n>]}` (newest last).
`GET /debug/requests/<id>` → `{"ok":true,"entry":…}` or 404 `{"ok":false,"error":"unknown req_id"}`.
`GET /debug/last401` → `{"ok":true,"count":n,"items":[…5 distinct summaries…]}`.
`GET /debug/config` → flags, upstreams, store paths/quota, image settings, auth snapshot, warnings,
pid/uptime/started_at. `GET /debug/ping` → `{"ok":true,"v":…,"uptime_s":…}`.
Hints explain 401/403: key previously succeeded on another slot (key affinity), model-prefix
self-routing, provider entitlement, upstream suffix oddities.

Redaction: `Bearer <token>` and `sk-*`/`oc_sk_*`/`hemmingway_live_*`/`ry_*` patterns are masked;
bodies truncated; `Authorization` is never stored.

---

## 8. Image store (flat, compatible with the Python store)

### 8.1 `POST /img/upload`

Optional `X-Upload-Token` (constant-time) when token mode is enabled; `401` JSON otherwise.
Two request shapes:
- `Content-Type: application/json`: `{"name":"cat.png","data":"<base64>"}`. `data` required (400);
  base64 length checked **before** decode (413 if `len > max*4/3+4096`); invalid base64 → 400;
  decoded empty → 400 (v3 deviation; Python stored 0-byte files).
- `multipart/form-data`: field `file` (or the first file-ish part), filename extension decides
  `.png/.jpg/.jpeg/.webp/.gif` (anything else → `.png`); bytes over `IMAGE_INTAKE_MAX_BYTES` → 413.

Success `200`: `{"ok":true,"path":"/img/<name>","url":"<IMAGE_PUBLIC_HOST>/img/<name>","id":"<name>","size":<bytes>,"mime":"image/png"}`
(`url` is relative when `IMAGE_PUBLIC_HOST` is unset). No CORS.

### 8.2 Stored files

Name: `<epoch-seconds>-<10 hex>.<ext>`; only `^[0-9]+-[0-9a-f]{10}\.(png|jpe?g|webp|gif)$` is
served (dotfiles, sidecars, traversal and arbitrary files → 404). Writes are atomic (temp + rename).
Sidecar `<name>.json`: `{"mime","orig","size","at"}` (orig is the basename only). `GET /img/<name>`
serves bytes with the sidecar MIME (extension fallback), `Cache-Control: public, max-age=31536000,
immutable`, `X-Content-Type-Options: nosniff`, **no CORS**, no ETag (documented gap).
Quota `IMAGE_DIR_MAX_BYTES` counts sidecars and evicts oldest-by-mtime until under the cap.

**Content-addressed dedupe (v3.0):** `sha256(bytes)` is the blob identity. A repeated upload
(including files created by the Python bridge) returns the **existing alias** — same
`/img/<name>` URL, no duplicate file written. The hash→alias index is persisted at
`<IMAGE_DIR>/.zen-dedupe-index.json` (dotfile: never served, excluded from quota accounting),
rebuilt by scanning the store when absent/incomplete, and exposed as
`{"hits": n, "saved_bytes": n, "indexed_blobs": n}` in `GET /api/store`. Upload responses add
`"deduped": true|false`; `zen migrate-store --apply` rebuilds the index.

### 8.3 `GET /img/token`

Open store (default): `200 {"ok":true,"token":"","auth":"disabled"}`, no CORS.
Token mode: `200 {"ok":true,"token":"<token>"}` when the caller is a bound owner device (direct
private peer with no `X-Forwarded-For`, or an IP that successfully chatted with the pinned owner key
within 12 h), or when `Authorization` carries a **known** owner key (pins/binds it without any
upstream call). Otherwise `403 {"error":{"message":"Not on the owner's network","type":"auth_error"}}`.
Unknown keys can never bootstrap themselves through this endpoint.

---

## 9. Admin plane (loopback only)

`GET /control` serves the embedded vanilla HTML/CSS/JS panel (no Node build). Tabs: Overview,
Requests, Config, Doctor, Store. JSON API (same-origin; no CORS; `X-Frame-Options: DENY`;
`Cache-Control: no-store`):

| endpoint | method | shape |
|---|---|---|
| `/api/state` | GET | version, uptime, flags, warnings, slot chips (last status), store stats, request counters, auth snapshot, last request |
| `/api/requests?n=&errors=` | GET | same ring shape as `/debug/last` |
| `/api/requests/<req_id>` | GET | one entry |
| `/api/config` | GET | effective config + route map + warnings (no secrets) |
| `/api/store` | GET | counts/quota/recent images + dedupe stats |
| `/api/captures` | GET | empty capture vault placeholder (v3.0) |
| `/api/doctor` | GET | last local doctor run (`{"ok":true,"last":…}`) |
| `/api/doctor` | POST | run local checks (config/store/transform/routing/SSRF/preview) — requires header `X-Zen-Admin: 1` (CSRF guard) |
| `/api/stats` | GET | request totals + per-slot counts from the ring |

If `ZEN_ADMIN_TOKEN` is set, `/api/*` requires `X-Zen-Admin-Token: <token>` (or `?token=`); without
it, non-loopback peers are refused. The UI reads `?token=` once and keeps it in sessionStorage.

---

## 10. CLI

- `zen serve [--port] [--bind] [--admin-port] [--admin-bind]` — starts both listeners; ctrl-c stops.
- `zen check-config [--json]` — parse env, print route map + warnings + local checks; exit 2 if a
  check fails (e.g. unwritable store), 1 if the config cannot be parsed.
- `zen doctor [--key VALUE|--key-stdin] [--slot NAME] [--json] [--no-probe]` — config validation,
  store writability, local checks, route map + warnings, and one `GET {base}/models` probe per slot
  classified as `ok / auth-401 / entitlement-403 / not-found-404 / waf-html / http-other / dns /
  tls / timeout / connection`. Exit 2 if any check fails; `--json` mirrors the admin report.
- `zen migrate-store [--dry-run] [--prune-sidecars] [--apply] [--json]` — verify the flat store
  (counts, invalid names, sha256 duplicate groups, reclaimable bytes, orphan sidecars) and, with
  `--apply`, rebuilds the dedupe index; v3 keeps the flat layout, so this is verification/cleanup,
  not a CAS migration.

---

## 11. Intentional deviations from the Python bridge 2.10

1. **No CAS/content-addressed store**: v3 stays byte-compatible with the existing flat store
   (`migrate-store` verifies; no dedupe/ETag). PLAN's CAS remains a future step.
2. **JSON 413** for oversized bodies/uploads (Python: HTML 413 without CORS); JSON 413 also for
   upload token/format problems where Python returned 400/HTML.
3. **Empty upload rejected** with 400 (Python stored a 0-byte "image").
4. **No upscaling** in intake (Python upscaled small large-byte images) and **non-image 200 bodies
   are rejected** instead of being embedded as JPEG/WebP.
5. **Atomic store writes** (temp + rename) so a concurrent GET never serves a partial file.
6. **HTML upstream errors** keep their status and get an honest JSON `proxy_error` naming the
   HTML/WAF page; they are not replaced with `"invalid API path"`.
7. **Error enrichment** is on by default for buffered JSON errors (`ZEN_ERROR_ENRICH=0` restores raw
   passthrough). Streaming errors stay raw (parity).
8. **Debug endpoints** return no CORS headers (Python added wildcard CORS to every JSON response).
9. **`/debug/config`** additionally exposes `pid`, `started_at`, auth snapshot and admin info.
10. **Model routing default off** with route reasons in logs/headers/hints (the 401 fix; Python 2.10
    matches this behavior, v3 makes it structural).
11. **Admin plane** is a separate listener with an embedded panel; Python had none.
12. **Username/UA tag** default is `janitorai-bridge/3.0.0` (instead of `2.10`), otherwise identical
    shape rules.
18. **Multimodal v1** adds opt-in audio/file parts, `X-Zen-Intake-Skipped` and capability flags;
    audio/file budget caps and sniffing rules are v3 decisions (no transcode, no PDF extraction).
13. **Method/path normalization**: routes take a leading-slash path; `%2F` stays encoded, so encoded
    traversal is a 404 (matching the security tests, not Werkzeug's decoding quirks).
14. **HEAD on catch-all** is accepted (axum auto-HEAD on GET) where Flask returned 405; harmless.
15. **`/models`** is also accepted as an explicit route on the default slot (Python delegated to the
    same proxy handler).
16. **Image intake latches**: no parallel fetching/single-flight/deadline in v3.0 (serial parity),
    documented as a gap.
17. **Redirect history** is not captured/exposed (reqwest limitation); redirects are followed with
    the library default policy like `requests`.

---

## 12. Test harnesses

- `cargo test --workspace` — 152 tests: 124 `zen-core` unit tests (routing precedence/reasons,
  `strip_api_prefix`, the model-routing-off 401 regression, preview model-prefix reporting, key
  fingerprints, enrichment text, header whitelist/UA/session, intake extraction/dedupe/caps + media
  parts and skip reasons, SubQ/InferX compat rewrites, SSRF classification, store dedupe/eviction,
  doctor checks, proxy engine) and 28 `zen-server` integration tests (healthz/capabilities/preview,
  buffered + SSE proxy against mock upstreams, compat rewrites reaching the upstream body, CORS
  preflight, 404 shape, upload JSON/multipart round-trip, owner-gate 404, intake-after-routing with
  an injected fetcher, MissingSessionID retry, media flags/skips, store dedupe, admin panel + JSON
  API + CSRF/token gates).
- `tools/record_corpus.py` — hermetic golden-corpus recorder for the legacy Python bridge (Flask
  `test_client`, scripted fake upstream, no network). Writes `tests/corpus/bridge-v2.10.json`.
- `tests/duel/run_duel.py` — starts the Rust `zen` binary and a loopback scripted mock upstream,
  replays the corpus and compares status, stable headers, normalized JSON bodies, bytes for images
  and what the upstream saw. Current result: **99/99 checks passed, 1 case skipped** (the intake
  case needs an injected fetcher; covered by Rust unit/integration tests instead). Intentional
  deviations (JSON 413, honest HTML-error relabel, forward-refusal reason header) are encoded as
  per-case rules rather than silently ignored.

## 13. Parity gaps / future work (honest list)

- Golden corpus + duel harness exist under `tools/` and `tests/duel/` but are not wired into CI and
  cover a subset (metadata, routing, 401 enrichment, store round-trip, 404/forward refusals).
- Image encoder parity is structural (dimensions/MIME/alpha rules), not byte-identical to Pillow.
  EXIF orientation is ignored (parity), animated GIFs resize to a single frame (parity).
- No response-body size cap for buffered upstream responses (Python had none either).
- Audio/file capability caps are v1 heuristics (not a per-(base_url, model) capability registry);
  providers that reject `input_audio`/`file` parts will 400 — keep the flags off unless the model
  supports them. Video stays link-only.
- No CAS dedupe/ETag/304; quota scan is still O(files) per upload (Python parity).
- No parallel intake fetch, no per-request fetch deadline, no single-flight URL fetch.
- No TLS-in-process, no graceful drain beyond axum's shutdown signal; tunnel is still external.
- Admin panel is intentionally minimal/read-only (mutation endpoints are limited to running local
  checks); token/session/CSRF design is simplified to loopback + custom header + `ZEN_ADMIN_TOKEN`.
- Forward mode keeps the Python security posture (no owner-key gate): any caller reaching the public
  port can relay to an arbitrary **public** https origin with their own key. This is a deliberate
  parity choice and a known residual risk (see PLAN decision #8); gate it if the tunnel can leak.
- Owner TOFU still pins the first key that successfully chats (Python parity; PLAIN `ZEN_CONFIG_DIR`
  file), including via forward mode. Rotate by deleting `owner-key.sha256` (documented).
- Flask's exact date/header formatting, Unicode escaping in JSON (`ensure_ascii`) and
  `requests`-specific wire details are not replicated; compare parsed JSON, not bytes.
