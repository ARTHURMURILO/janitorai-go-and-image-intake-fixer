# Zen bridge — source exploration for a Rust rewrite

Read-only reconnaissance of the current two-part tool, written so the owner can
plan (not execute) a rewrite.

- **Revision explored:** working tree at `HEAD f21c241`, bridge `VERSION = "2.9"`
  (`zen-cors-proxy.py:52`), userscript `@version 1.9.3`
  (`janitorai-image-intake.user.js:4`), 1556 + 1455 lines.
- **Method:** full read of `zen-cors-proxy.py`, `janitorai-image-intake.user.js`,
  README/CHANGELOG/AUDIT/CONTRIBUTING, all 8 test files; in-process probes with
  Flask's `test_client()` and importlib loading (no server was started, nothing
  was exposed); hermetic Python suites and the jsdom render test were executed.
  No project file was modified except adding this document.
- **Evidence labels:** **[V]** = verified by reading code and/or running an
  in-process probe; **[I]** = inference from library/framework semantics (stated
  as such); **[?]** = could not verify read-only (needs a live tunnel/provider
  key).
- **Uncertainty is flagged inline as well**, and collected in §9.

---

## 0. Executive summary

1. The server is a single Flask dev-server process (~1.5k LOC) with 9 explicit
   routes plus a catch-all, six provider "route slots" (four built in + two
   optional custom), an in-memory image-intake transform, and a flat file image
   store. Startup is fully import-time config; there is no config file, schema,
   or validation **[V]**.
2. The request path is: catch-all → **image-intake body rewrite first** →
   forward-mode check → route resolution (path > header > key prefix > model
   prefix > default) → header build/U-A override/session injection → `requests`
   call (stream or buffer) → response passthrough with CORS. Notably the image
   fetch happens **before** routing/404/forward-refusal, so unauthenticated
   callers can make the bridge perform outbound fetches **[V]**.
3. Errors are the weakest area. A non-stream response whose upstream
   `Content-Type` contains `text/html` is **replaced** with a JSON error that
   says *"invalid API path"* even for 401/403 pages from Cloudflare/WAF/ngrok
   (`:1518-1527`) **[V]**. Upstream error bodies, `WWW-Authenticate`,
   `cf-ray`, request ids and redirect chains are never logged. On a 401 the log
   line carries only status, upstream URL and byte count (`:1455-1457`,
   `:1529-1530`) **[V]**. That is why the owner's spurious OpenCode **401
   "Invalid API Key"** is currently undiagnosable from logs. §4 ranks the
   code-level causes and designs the diagnostics.
4. The image pipeline is well-documented in comments and mostly careful
   (system messages untouched, global URL dedupe, 4-image cap, failed links
   kept, SSRF gate on every hop), but has real gaps: a downscale path that can
   **upscale** a small-dimension/large-byte image to 1568 px (`:442-448`) **[V]**,
   budget spent before fetch success so a failed fetch does not refund the
   4-image budget (`:638-652`) **[V]**, serial fetches with 8 s/30 s timeouts
   per image (`:481-482`) so 4 slow images can outlive the client request **[V]**,
   animated GIFs flattened to one frame when resized (`:447-457`) **[V]**, and
   non-image 200 responses embedded as `image/jpeg` anyway (`:503-506`) **[V]**.
5. Auth is an opt-in two-mode system: open store by default with a 2 GiB quota,
   or token mode with a TOFU-pinned owner key + 12 h IP binding + loopback-only
   XFF trust. Fixed audit findings hold up (strict store filename regex, no CORS
   on `/img/*`, constant-time token compare, private-IP classification, XFF
   rules) **[V]**. Residuals: forward mode is an **unauthenticated public HTTPS
   relay** (no owner-key check by design), and a successful forward can poison
   the owner-key TOFU pin (§3.8) **[V]**.
6. Everything is in-memory or flat files: intake LRU is a 128-entry
   `OrderedDict` of base64 **data URLs** (no byte budget → worst case ~2 GB
   `[I]`), failures are a 60 s negative cache, the store has filename-based
   identity, sidecar JSON, and an O(files) quota scan on every upload. There is
   no content addressing, URL→hash map, dedupe, ETag, or persistent index
   **[V]**. §6 proposes the SQLite + sha256 CAS redesign and migration.
7. Test reality: the 4 hermetic suites pass here (`test_imgintake.py`,
   `test_security.py`, `test_bootstrap_unit.py`, `test_render_smoke.js`: 63
   security checks + 7 bootstrap assertions + 52 render checks, plus intake's 6
   cases) **[V]**, but the 4 live shell
   scripts are stale (old token path, CORS-era assumptions, no assertions), the
   intake suite's "real fetch" case is a no-op, and there is no CI/pytest. See §8.
8. Rewrite recommendation: do **diagnostics in Python first** (0.5–1 week,
   directly fixes the 401 pain), freeze a contract + golden corpus, then build
   Rust axum/reqwest/image behind a shadow-run harness, phase by phase (§7).
   The control UI should live in the same Rust binary on a **separate
   localhost-bound admin listener with an admin token + CSRF**, not on the
   public API port (§7.9).

---

## 1. Architecture and request lifecycle

### 1.1 Runtime and process model

| Aspect | Current reality | Ref |
|---|---|---|
| Web framework | Flask `app = Flask(__name__)`, dev server only, `debug=False, use_reloader=False` | `:169`, `:1547-1556` |
| Concurrency | `threaded=True`: unbounded daemon threads; SSE streams hold a thread for their lifetime | `:1555` |
| Bind | `0.0.0.0:PORT` (no TLS; TLS is the tunnel's job) | `:1555`, `:53` |
| Startup | `python3 zen-cors-proxy.py [port]`; `PORT` env wins over `argv[1]` | `:53` |
| Config | all from `os.environ` read at import time; no file/schema/validation | throughout, e.g. `:52-58`, `:215-260` |
| Provider list | module-level dict built at import; custom slots only exist if `CUSTOMn_URL` set | `:89-147` |
| Session id | persisted UUID (default `~/.zen-proxy-default-session`) | `:55-57`, `:685-706` |
| Secrets at rest | none (provider keys are never stored); optional upload token + owner-key pin in `ZEN_CONFIG_DIR` | `:1080-1144`, `:282-317` |
| Logging | root logging at `LOG_LEVEL`, plus a rotating file handler hardcoded to `~/logs/zen-bridge.log` (8 MiB × 4) | `:149-167` |
| Graceful shutdown | none (dev server kill) | `:1547-1556` |
| Durable state | image store dir + sidecars, session file, token/pin files, log file | various |

**Notes.**
- The dev server is not production-grade: no worker limits, no request timeouts
  at the WSGI layer, no access control, occasional Werkzeug quirks. This is the
  single biggest "make the server solid" argument for Rust **[V]/[I]**.
- Import-time configuration means tests/imports create real side effects: the
  rotating log handler writes to the real `~/logs/zen-bridge.log` on import, and
  `get_default_session()` creates/reads the real session file. That makes the
  suites not fully hermetic despite temp `IMAGE_DIR`/`ZEN_CONFIG_DIR` (§8.1)
  **[V]**.

### 1.2 Provider registry and route slots

`UPSTREAMS` is an insertion-ordered dict (`:89-128`); custom slots are appended
in a loop (`:130-146`); default is `opencode` (`:147`).

| slot | base (default) | env override | path aliases | key prefix | model prefixes | injects `x-opencode-session` |
|---|---|---|---|---|---|---|
| `opencode` | `https://opencode.ai/zen/go/v1` | `UPSTREAM_URL` | `/zen/go`, `/zen` | — | — | yes iff `"opencode" in base` |
| `hemmingway` | `https://hemmingway.io/v1` | `HEMMINGWAY_URL` | `/hemmingway`, `/hw` | `hemmingway_live_` | `hemmingway` | no |
| `deepseek` | `https://api.deepseek.com/v1` | `DEEPSEEK_URL` | `/deepseek`, `/ds` | — | `deepseek` | no |
| `xiaomi` | `https://api.xiaomimimo.com/v1` | `XIAOMI_URL` | `/xiaomi`, `/mimo` | — | `mimo`, `xiaomi` | no |
| `custom1` | (absent unless set) | `CUSTOM1_URL` | `/custom1`, `/c1` | — | — | no |
| `custom2` | (absent unless set) | `CUSTOM2_URL` | `/custom2`, `/c2` | — | — | no |

Refs: table `:89-147`; `session_header` derived at `:99`, used at `:842-843`.
`_slot_base()` (`:71-80`) strips trailing slashes and appends `/v1` **only when
the URL has no path** (scheme+netloc only). A path-bearing override is used
verbatim — see the failure mode in §4.2 (D6).

Slot selection is per request and documented in code (`:8-9`, `:83-86`,
`:965-1020`). One tunnel origin serves every API; switching providers is a URL
path change in JanitorAI. There is no hot reload: env changes need a restart.

### 1.3 Route table

| Route | Methods | Handler (lines) | Behaviour |
|---|---|---|---|
| `/intake.user.js` | GET | `serve_userscript` `:263-279` | Serves `USERSCRIPT_FILE` as `text/javascript`, `Content-Disposition: attachment`, CORS headers, no Max-Age. No caching headers, no ETag. |
| `/` | GET | `root` `:904-907` | `INFO_BODY`: status, bridge version, **all upstream base URLs**, usage, endpoint list. CORS `*`. |
| `/healthz` | GET | `healthz` `:910-914` | `{"ok": true, "v": VERSION}`; deliberately minimal (audit L1) but still leaks version. CORS `*`. |
| `/v1`, `/zen/v1` | GET | `base_info` `:917-920` | Same `INFO_BODY` (JanitorAI connectivity check tolerated at `/v1` too). |
| `/models` | GET | `root_models` `:1023-1026` | Delegates to `proxy_passthrough("models")` for clients pointed at the bare host. |
| `/img/token` | GET | `img_token` `:1186-1215` | Token bootstrap. No CORS (audit C3). `200 {ok,auth:"disabled"}` on open store, `200 {ok,token}` when bound/owner key, `403` otherwise (token mode only). |
| `/img/upload` | POST | `img_upload` `:1295-1357` | Token-gated only when `IMAGE_UPLOAD_TOKEN` set; accepts multipart `file` part **or** JSON `{name,data:<base64>}`; returns `{ok,path,url,id,size}` (no CORS). |
| `/img/<name>` | GET | `img_get` `:1381-1401` | Strict filename regex, sidecar-derived MIME, `Cache-Control: public, max-age=31536000, immutable`, **no CORS**. `404` for anything not created by the bridge. |
| `/<path:path>` | GET, POST, PUT, DELETE, PATCH | `proxy_passthrough` `:1404-1544` | The whole API bridge: intake transform → forward mode → route → upstream call → streamed/buffered response. Also catches `/img/...` sub-paths and unknown methods. No HEAD on this route. |
| any | OPTIONS | `before_request handle_preflight` `:872-884` | `204` + CORS for everything except `/img/*`, which gets `204` and no CORS grant (audit C3). Echoes requested headers. |
| (auto) | HEAD | Flask auto-HEAD for GET routes | `/img/<name>` works; catch-all does not accept HEAD. |
| (auto) | 405/413 | Flask defaults | HTML bodies, **no CORS headers** (see §4.2 D17) **[V]**. |

### 1.4 Request lifecycle (proxy path) — step trace

```
client (browser on janitorai.com)
  |
  |  OPTIONS preflight → :872-884 (204, CORS *)
  v
/<path:path> :1404  (method, path w/o leading slash, query in flask_req.args)
  1. t0 = time.time()                                   :1406
  2. body = flask_req.get_data()                        :1407   (MAX_CONTENT_LENGTH 413 here)
  3. body, n_img = maybe_transform_body(body, path)     :1408   §2 — happens BEFORE routing
  4. forward header read + validation                   :1414-1420 (_validated_forward_origin :784-811)
     - present but invalid  → 403 JSON, no upstream call
  5. if forward: url = fwd_origin + path + "?query", neutral=True, cfg=opencode :1421-1428
     else: provider, suffix = resolve_route(path, Authorization, body, headers, method) :1430-1431
           suffix None → 404 JSON "Not found: <path>. Use /v1/..."        :1432-1436
           url = UPSTREAMS[provider]["base"] + suffix                      :1438-1439
  6. headers, session_id, session_source = build_upstream_headers(provider, neutral) :1441
     (§1.7: whitelist, hop strip, privacy strip, U-A override, x-opencode-session)
  7. wants_stream = body.stream is True OR Accept contains text/event-stream :1443-1453
  8. log request line: method path -> url [slot, session8, source] stream=… Nzb :1455-1457
  9. upstream call:
       stream=True  → requests.request(..., stream=True, timeout=(10,300))    :1461-1463
       stream=False → requests.request(..., timeout=(10,120))                 :1501-1502
     MissingSessionID self-heal (400 + opencode slot + not neutral) retried once :1467-1476, :1503-1513
     upstream status < 400 → remember_auth_ip(bearer) (owner binding)          :1477-1478, :1514-1515
 10. response:
       stream: status + upstream headers (minus TE/CE/CL/connection) + generator :1488-1499
       buffer: CORS + upstream CT (or JSON if none);
               text/html CT replaced by synthetic "invalid API path" JSON        :1517-1531
 11. transport exceptions → 502 Connection failed / 504 Timeout / 502 generic    :1533-1544
```

Two orderings matter and are easy to miss:
- **Intake runs before route resolution and before forward refusal** (`:1408` vs
  `:1430`/`:1417`): any unauthenticated POST to any path with image links makes
  the bridge fetch those URLs, even if the request then 404s or 403s **[V]**.
- **Forward mode skips route resolution entirely** and always uses the
  `opencode` config for U-A/session bookkeeping while forcing `neutral=True`
  (`:1421-1428`), so no session header is injected and no MissingSessionID
  retry happens (`:1467` gate).

### 1.5 Route resolution algorithm

`resolve_route` (`:965-1020`) builds `full = "/" + path` and tries, in order:

| order | rule | code | notes |
|---|---|---|---|
| 1 | explicit slot path prefix (`/hemmingway`, `/hw`, `/deepseek`, `/ds`, `/xiaomi`, `/mimo`, `/custom1`, `/c1`, `/custom2`, `/c2`, `/zen/go`, `/zen`) | `:975-981` | first match in `UPSTREAMS` insertion order wins; suffix goes through `strip_api_prefix` |
| 2 | explicit header `X-Upstream` / `X-Zen-Upstream` naming a slot | `:983-989` | header value lowercased, must be a known slot key |
| 3 | bearer key prefix (only `hemmingway_live_` exists) | `:991-998` | token from `bearer_token()`; any non-Hemmingway key cannot self-select |
| 4 | model name in JSON body (`deepseek*`, `mimo*`/`xiaomi*`, `hemmingway*`) | `:1000-1014` | case-insensitive `startswith`; applies even on a generic `/v1` |
| 5 | default provider `opencode` | `:1016-1019` | any other key lands here |

`strip_api_prefix` (`:934-962`) maps the public path onto the upstream suffix:

| public path | suffix | note |
|---|---|---|
| `/v1/chat/completions`, `/zen/v1/...`, `/zen/go/v1/...` | `/chat/completions` | prefixes tried in order `/zen/go/v1`, `/zen/v1`, `/v1` |
| `/chat/completions` | `/chat/completions` | bare, misconfiguration tolerance |
| `/models`, `/responses`, `/messages` and `/models/...` etc. | same | accepted as-is |
| `/v1` or `/zen/v1` GET | `/` | base info handled by a separate route before the catch-all |
| bare slot root (`/xiaomi`) or `/v1` **POST with a `messages` list** | `/chat/completions` | "custom proxy URL field posts as the URL" tolerance |
| anything else | `None` → 404 | |

**Verified oddity:** `resolve_route` expects a path **without** a leading slash
(the Flask catch-all supplies that); calling it with `/v1/chat/completions`
returns `(None, None)` while `v1/chat/completions` returns `(opencode,
"/chat/completions")` **[V]**. Any refactor must preserve the call convention or
normalise it.

### 1.6 Path stripping / prefix handling details

- Base URLs include `/v1` (`opencode` default `.../zen/go/v1`), so the suffix
  stripping is what prevents `/v1/v1/...`.
- `_slot_base` only appends `/v1` to bare origins; overrides like
  `https://host/custom` are used verbatim, without any warning. If the result
  does not end in `/v1` the resulting upstream URL may be wrong (§4.2 D6).
- Query strings are preserved: `params=flask_req.args` (`:1440`) for normal
  routes; forward mode concatenates the raw query string (`:1424-1425`).
- `root_models()` calls `proxy_passthrough("models")` — a path with no leading
  slash — which lands on the default provider and `/models` suffix.
- `/img/<name>` only matches one segment; `/img/a/b` falls into the catch-all
  and returns a JSON 404. `/img/upload` GET also falls into `/img/<name>` and
  gets a JSON 404.

### 1.7 Upstream headers, User-Agent, session

`build_upstream_headers` (`:814-854`) is a whitelist:

| incoming | forwarded? | notes |
|---|---|---|
| `Authorization` | yes, untouched | keys are never stored server-side |
| `Content-Type`, `Accept`, `Accept-Language`, `Accept-Encoding` | yes | `Accept-Encoding: gzip` is forwarded; `requests` decodes gzip transparently |
| any `x-*`, `anthropic-*`, `openai-*`, `stainless-*` | yes | minus the strips below |
| hop-by-hop (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, …) | no | `HOP_HEADERS` `:172-176` |
| `X-Forwarded-For`, `X-Forwarded-Host`, `X-Forwarded-Proto`, `X-Real-IP`, `Forwarded` | no | privacy strip `:826-829` |
| `X-Zen-Forward-Origin`, `X-Upstream`, `X-Zen-Upstream` | no | bridge-internal routing headers `:830-832` |
| `Cookie`, `Origin`, `Referer`, anything else | no | not in whitelist |
| `User-Agent` | replaced or tagged | generic SDK/UA substrings (`:179-183`) replaced with `PROXY_UA`; a real browser UA is kept but tagged `"<tag> (via <ua[:120]>)"` (`:845-852`) |

`x-opencode-session` is **injected only** for the opencode slot when the base
string contains `"opencode"` and `neutral` is false (`:99`, `:842-843`). The
incoming client header is forwarded for every provider (whitelist `x-*`), so the
comment "never sent to other providers" is only true for the injected one.

Session selection `pick_session_id` (`:720-773`), first match wins:

1. client `x-opencode-session` header → source `client`
2. any `x-*session*`-ish native header (`x-session-id`, `x-codex-session`,
   `x-claude-code-session`, `anthropic-session-id`, …) → `native:<name>`
3. body fields `session_id`, `sessionId`, `conversation_id`, `conversationId`,
   `chat_id`, `chatId`; else `user` hashed through UUID5 → `body:...`
4. `sha256(auth_value)[:16]` → UUID5 → `derived:api-key`
5. persistent `DEFAULT_SESSION` → `default`

`derive_session_from_auth` (`:711-717`) hashes the **raw** `Authorization`
header value (including `Bearer `), truncates to 16 hex, and UUID5s it. A Rust
port can reproduce this exactly with UUID v5 + `NAMESPACE_URL` if desired.

### 1.8 CORS, preflight, health/info

- `cors_headers()` (`:857-869`): `Access-Control-Allow-Origin: *`,
  all methods, `Allow-Headers: *`, `Max-Age: 86400`.
- `json_resp()` (`:897-901`) adds CORS and pops `Max-Age`; used by most JSON
  responses. `/img/*` responses deliberately do **not** use it (`cors=False`) —
  audit C3.
- Preflight (`:872-884`): `OPTIONS` short-circuits in `before_request` *before*
  routing. For `/img/*` it returns a bare `204` with no CORS grant; for
  everything else it returns CORS and echoes `Access-Control-Request-Headers`.
  (Probe: `/img/token` preflight has no ACAO; `/v1` preflight echoes
  `authorization,content-type` **[V]**.)
- `/healthz` is minimal (`{ok, v}`), but `/` and `/v1` still publish all
  configured upstream base URLs and the version (`INFO_BODY` `:887-894`) —
  residual fingerprinting from audit L1.
- There is **no** `Access-Control-Expose-Headers`, so any new diagnostic response
  headers would be invisible to JanitorAI's page JS unless added.

### 1.9 Streaming vs buffering — verified behaviour

Trigger: JSON body `"stream": true` **or** `Accept` containing
`text/event-stream` (`:1443-1453`).

| behaviour | streaming branch (`:1460-1499`) | buffered branch (`:1500-1531`) |
|---|---|---|
| upstream call | `stream=True`, timeout `(10 connect, 300 read)` | no stream, timeout `(10, 120)`; `up.content` buffered fully |
| response body | generator yields `up.iter_content(chunk_size=None)`; no `Content-Length` (probe **[V]**) | whole body buffered; Flask computes `Content-Length` |
| headers | upstream headers copied except `transfer-encoding`, `content-encoding`, `content-length`, `connection`; CORS added first, then upstream headers (upstream could override ACAO, unlikely) | only CORS + Content-Type; **all upstream headers dropped** (rate-limit, request-id, `WWW-Authenticate`, `Retry-After`, `cf-ray`) |
| error bodies | passed through verbatim (HTML or JSON), status preserved | passed through verbatim **unless** `Content-Type` contains `text/html`, then replaced with synthetic JSON "invalid API path" (`:1518-1527`) |
| MissingSessionID retry | one retry on 400; **no log line** for the retry (`:1467-1476`) | one retry on 400, logged (`:1503-1513`) |
| client disconnect | generator swallows `ConnectionError`/`BrokenPipeError` (`:1480-1486`) | n/a |
| intake body size | transform happens before branch; outgoing body can exceed the incoming `MAX_CONTENT_LENGTH` (4 base64 images are not re-capped) `[I]` | same |

**Uncertainty [?]:** real-time flush through the Flask dev server + tunnel was
not observed (no server started). Framework semantics say the generator is
streamed; ngrok/cloudflared may buffer, and there is no `X-Accel-Buffering: no`
header for nginx-based front ends. The Rust port must test SSE end-to-end with
the actual tunnel.

**Other streaming facts:** a streamed upstream 401 is returned with status 401
and the raw body, so the client sees the provider error but not the synthetic
"invalid path" rewrite **[V]**. `requests.request` is called without
`allow_redirects=False`, so upstream redirects are followed with library default
semantics (cross-host redirects drop `Authorization`; 301/302 on POST are
converted to GET by `requests`) **[I]** — invisible in logs because `up.history`
is never recorded. This is a serious 401 candidate (§4.2 D7).

### 1.10 Session persistence

- `SESSION_FILE` default `~/.zen-proxy-default-session` (`:55-57`), read/written
  by `get_default_session()` (`:685-706`); created 0644 subject to umask (the
  start script sets `umask 077`, `start-zen-proxy.sh:1`; a bare `python3 …` run
  does not).
- `DEFAULT_SESSION` is resolved **once at import** (`:705`) and logged (`:706`).
- README claims the default is `~/.config/zen-proxy/session` (`README.md:251`) —
  stale, code wins.
- Session ids are not secrets but do isolate provider-side cache; different
  keys derive different UUIDs so cache is not shared.

### 1.11 Config and logging (what exists today)

- All knobs are `os.environ` reads at import: see the full table in Appendix A.
- Logging is human-readable lines; no request id, no JSON mode, no key
  fingerprint, no model, no response body. Handler: stdout + rotating
  `~/logs/zen-bridge.log` (`:155-167`). The start script additionally redirects
  stdout to `$ZEN_DIR/zen-proxy.log` (`start-zen-proxy.sh:16`). README's "logs go
  to `$ZEN_DIR/zen-proxy.log` and `~/.local/state`-style rotator path" is
  approximate/stale (`README.md:268-270`).
- Version string is only `VERSION` (`:52`); docs drift (§8.4).

---

## 2. Image intake pipeline (exact trace)

The pipeline is invoked for **every** request body in the catch-all
(`:1408`), before routing. It is a pure in-place transform of a parsed JSON
payload; the body is re-serialized only if at least one image was attached.

### 2.1 Entry conditions

`maybe_transform_body(body_bytes, path)` (`:665-682`):

1. `IMAGE_INTAKE` off or empty body → untouched, 0.
2. decode UTF-8 (ignore errors) and cheap substring pre-check:
   `"![" not in decoded and not IMG_BARE_RE.search(decoded)` → untouched, 0
   (`:669-671`). This avoids JSON parsing for most requests.
3. `json.loads(body_bytes)` strict; parse error → untouched (`:672-675`).
4. require top-level `dict` with a `messages` **list** (`:676-677`). Therefore
   `/v1/responses` (`input`), `/v1/completions` (`prompt`) and any non-chat body
   are never transformed — a multimodal-generalization gap (§5).
5. `transform_chat_payload(parsed)`; if 0 attached → original bytes untouched;
   else `json.dumps(parsed, ensure_ascii=False)` and log
   `[imgintake] <path>: N image(s) attached` (`:678-682`). Note the rewrite
   re-serializes the whole payload (key order preserved from input; duplicate
   JSON keys already collapsed by `json.loads`).

### 2.2 URL extraction regexes

```python
IMG_MARKDOWN_RE = re.compile(r"!\[([^\]]*)\]\(\s*(https?://[^\s)\]\"'>,;]+)")   # :326
IMG_BARE_RE = re.compile(
    r"(?<![()\[\]])https?://[^\s)\]\"'<>]+"
    r"\.(?:png|jpe?g|webp|gif)(?:\?[^\s)\]\"'<>]*)?",
    re.IGNORECASE)                                                              # :328-332
```

- Markdown form: `![alt](https?://...)`, tolerant of whitespace after `(`, stops
  at whitespace, `)`, `]`, quotes, `>`, `,`, `;`. Angle-bracket destinations
  (`![a](<url>)`) are **not** supported. A trailing markdown title
  (`![a](url "title")`) yields `url` correctly but the stripping regex may leave
  `"title")` residue.
- Bare form: absolute http(s) URL ending in `.png/.jpg/.jpeg/.webp/.gif`
  (optional query), excluded when immediately preceded by `(`, `)`, `[`, `]`
  (so normal markdown links are not hijacked).
- `_extract_urls()` (`:517-528`): markdown URLs first, then bare URLs found in
  the text **after removing markdown image matches**, deduped preserving order.
- Same regex family exists in the userscript (`janitorai-image-intake.user.js:78-80`)
  — the two are maintained by hand and can drift.

### 2.3 Message/role handling

`transform_chat_payload` (`:607-662`):

| role | touched? | notes |
|---|---|---|
| `user`, `assistant` | yes | case-insensitive role compare (`:624-628`) |
| `system`, `developer`, `tool`, anything else | no | system/developer cards and lorebooks stay plain text by design (`:625-628`) |
| non-dict message entries | skipped | |

`_message_text` (`:545-554`):
- string `content` → (content, content, already_multimodal=False)
- list `content` → joins only `{"type":"text"}` parts for URL extraction,
  `already_multimodal=True`
- other/missing → `(None, None, False)`

Message eligibility additionally requires the combined text to contain `"!["`
or match `IMG_BARE_RE` (`:629-631`).

### 2.4 Budget, dedupe, last-N and the 4-image cap

Three passes (`:619-662`):

1. **Collect eligible** `(idx,msg,role,text)` for user/assistant messages with
   image-ish text. If `IMAGE_INTAKE_LAST_N > 0`, keep only the **last N eligible
   messages** (`eligible[-N:]`, `:635-636`) — note this is "last N messages that
   contain images", not "last N messages overall".
2. **Spend budget newest-first** (`:638-652`). `budget = IMAGE_INTAKE_MAX_IMAGES`
   (default 4). Iterate `reversed(eligible)`; for each URL from
   `_extract_urls(text)`: skip globally-seen URLs, else assign the URL to that
   message and decrement budget. Consequence: each distinct URL is attached
   **once, at its newest mention**; older duplicate mentions stay as text
   (pinned by `test_imgintake.py` CASE2).
3. **Apply** (`:656-661`) per message in original order via
   `_apply_attachments`.

Important verified subtleties **[V]**:
- Budget is decremented **when planned**, not when fetched. If 3 of 4 planned
  URLs fail to fetch, only 1 image is attached and the remaining 3 links stay
  text — the cap is not "refilled". (`test_imgintake.py` never exercises this.)
- The cap counts only **newly attached** URLs. Message content that already
  contains `image_url` parts (client-side multimodal) is not counted, so the
  forwarded prompt can exceed the provider's 4-image limit.
- Within one message, links attach in reading order (test CASE3: first four of
  six distinct URLs attach, last two stay text).
- The `stream` flag and all other body fields are preserved.

### 2.5 Fetch, SSRF gates, allowlist, redirects, caps, negative cache

`fetch_image_data_url(url)` (`:463-514`) — **synchronous, serial per message**:

1. `_host_allowed(url)` (`:361-376`): strips `user:pass@`, IPv6 brackets and
   `:port`, lowercases the bare host, then matches `IMAGE_INTAKE_HOSTS` as exact
   host or `*.suffix`. Empty allowlist = **allow all hosts** (public ones still
   go through the SSRF gate).
2. Cache lookup (`:404-414`): `"hit"` returns the cached data URL; `"negative"`
   (failure < 60 s) returns None; else continue.
3. Self-store shortcut: `_localize_url(url)` (`:320-324`) rewrites
   `IMAGE_PUBLIC_HOST + "/img/..."` to `http://127.0.0.1:PORT/img/...`, and
   `own_host = fetch_url != url` skips the public-URL gate for that one
   intentional loopback fetch (`:473-475`).
4. `_is_fetchable_public_url` (`:379-401`): scheme http/https, hostname present,
   `getaddrinfo(host, port)` and **every** returned address must be non-private
   (`_is_private_ip` `:1049-1068`: ipaddress-based; unwraps IPv4-mapped IPv6;
   private/loopback/link-local/reserved/multicast/unspecified refused).
5. Fetch: `requests.get(..., headers=_IMG_FETCH_HEADERS, stream=True,
   timeout=(8,30), allow_redirects=False)`; browser-like UA/Accept
   (`:355-358`).
6. Redirect loop: up to 3 hops, `urljoin`; every hop re-validated with
   `_is_fetchable_public_url` unless it is the own-store case; **note the host
   allowlist is not re-applied to redirect hops** (`:486-492`).
7. Status must be 200; body streamed in 64 KiB chunks with a hard
   `IMAGE_INTAKE_MAX_BYTES` (12 MiB default) cap (`:493-502`).
8. MIME: upstream `Content-Type` base; if not `image/*`, guessed as
   `image/webp` if the URL contains `.webp` else `image/jpeg` (`:503-506`).
   **Non-image 200 bodies are embedded as if they were images** — no
   `img.verify()`, no magic-byte check.
9. `_encode_image(mime, raw)` then `_cache_put(url, data_url)`; success clears
   the failure mark; any exception logs a warning and `_note_failure(url)`
   returns None (`:507-514`). The message link is kept when None (§2.7).

Negative cache: `_image_fail_times` dict bounded to 1024, 60 s TTL, guarded by
`_fail_lock` (`:334-339`, `:404-422`).

### 2.6 Encoding / downscaling / format rules / Pillow fallback

`_encode_image` (`:433-460`):

| condition | result |
|---|---|
| no Pillow installed OR `IMAGE_INTAKE_MAX_DIM == 0` | raw bytes base64, original MIME (`:435-436`) |
| Pillow open fails (not an image / truncated header) | raw bytes base64, original MIME (`:437-441`) |
| `max(w,h) <= MAX_DIM` **and** `len(raw) <= 1_500_000` | original bytes, original MIME (`:442-444`) |
| otherwise | `scale = MAX_DIM / max(w,h)`, LANCZOS resize (`:445-448`) |
| has alpha (`RGBA/LA/P` with A band) | save PNG optimize → `image/png` (`:450-454`) |
| otherwise | convert RGB, JPEG quality 85 optimize → `image/jpeg` (`:455-457`) |
| resize/save exception | fall back to original bytes/MIME (`:458-459`) |

Verified behaviours **[V]**:
- 3000×1000 PNG → 1568×523 JPEG (data URL ~6.9 KB for a flat image).
- RGBA 4000×2000 PNG → 1568×784 **PNG** (alpha preserved).
- Small (100×100) PNG passes through **byte-identical**.
- A 1000×1000 noisy PNG **larger than 1.5 MB** is **upscaled** to 1568×1568
  before JPEG encoding because `scale > 1` is not clamped (`:445-448`) — more
  pixels than the original and potentially more tokens. This is a bug to fix,
  not to port.
- A large animated GIF resized through this path becomes a single-frame PNG
  (animation lost). Small GIFs pass through untouched, animation intact.
- Bad bytes with a non-image MIME are embedded unchanged with that MIME;
  when Pillow is absent everything is forwarded raw (logged warning at import
  `:352`).
- `PIL.Image.MAX_IMAGE_PIXELS` is set from `IMAGE_INTAKE_MAX_PIXELS`
  (default 50,000,000, `:347-348`). Pillow only warns between 1× and 2× that
  value and raises `DecompressionBombError` above 2×; code does not call
  `verify()` before resize, so a 50M-pixel-decode is allowed (~200 MB RGBA
  transient) `[I]`.
- Output data URL is always `data:<mime>;base64,<one-line b64>`; no newlines.

### 2.7 Content rewrite rules

`_apply_attachments(msg, urls, role, idx)` (`:557-604`):

- **string content** (`:561-578`): fetch each URL; for successes create
  `{"type":"image_url","image_url":{"url":"data:..."}}` parts; fetch failures
  contribute nothing. `_strip_urls_from_text` removes **only URLs that actually
  attached** from the text. If a text remains, a `{"type":"text"}` part is
  inserted **first**; if no parts at all, content stays untouched (failed link
  remains visible). Logs
  `[imgintake] msg#<idx> (<role>): attached <filename> (<KB>)`.
- **list content** (`:579-603`): fetch each URL once to know which attached
  (the function then fetches the **same URLs a second time** to build parts —
  harmless only because the LRU makes the second call local; still duplicate
  work/code `[V]`). Each text part that contains image URLs is rewritten by
  stripping attached URLs and dropped if it becomes empty; non-text parts are
  kept; attached `image_url` parts are appended at the **end** of the list, so
  text/image ordering differs from the string case.
- `_strip_urls_from_text` (`:531-542`): for each attached URL removes the
  markdown image form `![...](url` plus up to 2 trailing `)]"'>,;` chars, then
  removes any bare occurrence with a lookaround. The bare-URL regex uses
  `[\\w./-]` inside a raw string (`:540`) — double-escaped, so it is a literal
  `\`, `w`, `.`, `/`, `-` class rather than `\w`; the lookarounds are wrong and
  can strip a URL that is glued to a normal letter (low severity but should be
  fixed, not ported).
- Blank runs of spaces/tabs are collapsed; newlines preserved (`:541-542`).
- The output JSON part shape is OpenAI chat-completions vision:
  `[{"type":"text","text":...},{"type":"image_url","image_url":{"url":...}}]`.

### 2.8 Failure handling

| failure | behaviour | log |
|---|---|---|
| host allowlist miss | link kept, no fetch | `[imgintake] host not allowlisted, skipped: <url[:120]>` |
| SSRF gate blocks | link kept, negative-cached | `[imgintake] blocked non-public fetch target: ...` |
| redirect to non-public | aborts, link kept | generic `fetch failed for <url>: redirect to non-public target blocked` |
| HTTP != 200 | aborts | `fetch failed for <url>: HTTP <code>` |
| body over 12 MiB | aborts, partial response closed | `fetch failed ... exceeds <n> byte cap` |
| timeout / connection error | aborts after 8 s connect/30 s read per attempt | `fetch failed ...` |
| encode exception | raw-bytes fallback or fetch failure | `fetch failed ...` |
| JSON parse of request body fails | body untouched | none |
| transform logic error | uncaught → Flask 500 | none (no try/except around transform) |

The "keep the link on failure" rule is pinned by `test_security.py` C2/Q1-era
checks and the audit history (`AUDIT-REPORT.md:88,230,306`); the current
`test_imgintake.py` does not test it directly.

### 2.9 LRU cache and self-store loopback

- `_image_cache`: `OrderedDict` url→data URL, size `IMAGE_INTAKE_CACHE`
  (default 128), `move_to_end` on get/put, evicts oldest (`:404-430`).
- No byte budget, no TTL, no stats. A 12 MiB image becomes ≈16 MiB base64; 128
  such entries ≈2 GiB RAM worst case `[I]`.
- Negative cache is separate (60 s) and bounded to 1024 entries.
- There is no single-flight: two concurrent requests for the same uncached URL
  fetch it twice `[I]` (both check cache miss, both fetch, both put).
- Self-host loopback: only when `IMAGE_PUBLIC_HOST` is set and the URL starts
  with it (`:320-324`). If `IMAGE_PUBLIC_HOST` is unset, uploads return a
  relative `/img/...`; the userscript makes it absolute with the bridge base
  (`janitorai-image-intake.user.js:649-652`), and intake then fetches the public
  host (which works through the tunnel but is slower) or fails the SSRF gate if
  the bridge base is a private LAN address. Setting `IMAGE_PUBLIC_HOST` is
  therefore effectively required for the localhost shortcut.
- `_localize_url` hardcodes `PORT` (env/argv) rather than the actually bound
  port; under a WSGI server with a different port the loopback fetch would miss.

### 2.10 What the intake tests pin (and what they don't)

`test_imgintake.py` (all pass **[V]**):
1. 6 identical ella links in one user message → 1 image, dedupe; system message
   untouched.
2. Same URL in old and new user message → attached only at the newest mention;
   older stays string.
3. 6 distinct URLs → 4 attached (reading order), extra links stay text.
4. `_localize_url` own-host → `127.0.0.1:8081`.
5. Mixed markdown + bare URL both attach, text cleaned.
6. Malformed markdown (missing paren/trailing quote) attaches and cleans.
7. `CACHE_OK` — **no-op**: the fake fetcher installed at `test_imgintake.py:26`
   is still in place at the end, so the "real ella image" call just returns the
   fake string (length 39). No network is exercised. (Also confirmed in
   `AUDIT-REPORT.md:292`.)

Not pinned: list-content branch, last-N, budget-not-refunded, SSRF/redirect
behaviour of the real fetcher, encode/downscale/alpha/GIF/bomb, non-image
content-type, negative cache, Pillow-absent fallback, payload size growth.

---

## 3. Image store, auth, and security model

### 3.1 Store layout and naming

- `IMAGE_DIR` default `~/Documents/zen-images` (`:241-242`).
- Each upload becomes `<epoch>-<10 hex>.<png|jpg|jpeg|webp|gif>` (`:1259`), and a
  sidecar `<name>.json` with `{mime, orig: basename, size, at}` (`:1278-1282`).
- `GET /img/<name>` accepts only `^\d{10}-[0-9a-f]{10}\.(?:png|jpe?g|webp|gif)$`
  (`:1368`), re-checks `Path(name).name`, then reads the sidecar for MIME
  (fallback extension map), and serves with immutable cache headers and **no
  CORS** (`:1371-1401`). This closes the audit C1 dotfile/traversal exposure.
- Extension is derived from the client-supplied filename; bytes are **not**
  validated and no magic sniffing happens, so arbitrary bytes can be stored and
  served as `image/png` etc. There is no `X-Content-Type-Options: nosniff`, no
  `Content-Disposition`, no rate limit (open store) — see §3.8.
- Duplicate files are stored repeatedly: identity is the generated name, not
  content.

### 3.2 Upload paths and limits

`POST /img/upload` (`:1295-1357`):

| mode | behaviour |
|---|---|
| token gate | only if `IMAGE_UPLOAD_TOKEN` is non-empty; header `X-Upload-Token` checked with `hmac.compare_digest` (401 with JSON body, no CORS) |
| JSON | `Content-Type: application/json`; `{name, data:<base64>}`; requires `data`; checks `len(b64) > MAX*4/3 + 4096` **before** decoding (413); base64 decode errors → 400; then `_persist_image_bytes([raw], name)` |
| multipart | `files["file"]` (or first file part); streams 64 KiB chunks into `_persist_image_bytes(_chunks(), filename)`; missing file → 400 |
| body ceiling | Flask `MAX_CONTENT_LENGTH = int(MAX_BYTES*1.45) + 1 MiB` ≈ 18.4 MiB (`:225`); exceeding it yields Flask's default **HTML** 413 without CORS **[V]** |
| errors | exceptions return JSON 400 with `str(e)` (mostly fixed strings; base64 exception text can leak internals) |

Token loading (`_load_or_create_upload_token` `:282-317`):
`IMAGE_UPLOAD_TOKEN` unset/`off`/`0`/`no`/`none`/`open` → **open store** (default);
`on`/`auto`/`1`/`yes` → generate/persist `ZEN_CONFIG_DIR/upload-token` (0600,
uuid4 hex) and enforce; any other value → enforce that literal value.

### 3.3 Quota and eviction

`_enforce_image_quota()` (`:1218-1250`) is called after every successful persist
(`:1283`):

- disabled when `IMAGE_DIR_MAX_BYTES <= 0`; default 2 GiB.
- scans the **entire** `IMAGE_DIR` with `os.scandir` on every upload (O(files)),
  computes total size **including `.json` sidecars**, sorts by mtime, unlinks
  oldest files until under the cap.
- no lock: concurrent uploads can race (benign usually), and a deleted image
  leaves its sidecar behind until the sidecar itself is evicted; quota capacity
  is partly consumed by orphan metadata.
- writes are direct (`dest.open("wb")`), not temp+rename: a concurrent GET can
  serve a partially-written file **[I]**; a crash can leave a partial image.
- no fsync, no per-upload rate limit, no per-IP quota; open store abuse is
  bounded only by the 2 GiB cap and disk/CPU cost of the scan **[V]**.

### 3.4 `/img/token`, owner key, binding, XFF, TTL, direct LAN

Opt-in (token mode only). `/img/token` (`:1186-1215`) accepted proofs:

1. `client_is_bound()` (`:1174-1183`):
   - direct private peer with **no** `X-Forwarded-For` header → bound (LAN /
     loopback), or
   - IP in `_seen_auth_ips` within `IP_BIND_TTL` = 12 h (`:1150-1152`).
2. else if the request shows the pinned owner key in `Authorization`:
   `_owner_hashes()` non-empty and `key_is_owner(bearer)` → bind this IP and
   return the token immediately, **without any upstream call** (`:1205-1210`).
3. else `403 {"error":{"message":"Not on the owner's network","type":"auth_error"}}`.

`/img/token` never sends CORS. Open store → `200 {ok:true, token:"", auth:"disabled"}`
(no gate at all).

Owner-key pinning (TOFU) (`:1080-1144`):

- Accepted hash set = `OWNER_KEY_SHA256` env (comma-separated sha256 hexes,
  unioned) ∪ `ZEN_CONFIG_DIR/owner-key.sha256` (one line, 0600).
- On a successful upstream call (`status < 400`) the bridge calls
  `remember_auth_ip(bearer)`; `key_is_owner` pins the key's sha256 if no hash is
  known yet (`:1117-1144`), then the IP is added to `_seen_auth_ips` (bounded
  256, stale entries pruned) (`:1155-1171`).
- Constant-time compare with `hmac.compare_digest`; TOFU file creation is under a
  lock; if the pin fails the function returns False and binding stays disabled.
- Unknown keys cannot bootstrap through `/img/token` (pinned by
  `test_security.py` TOK cases); only the first real chat can pin.

XFF trust (`_client_ip` `:1029-1046`): XFF is trusted **only when the direct peer
is loopback** (the tunnel agent), and only its **last** entry (edge-appended).
Direct LAN hits ignore XFF. `client_is_bound` additionally requires no XFF for
the direct-private shortcut. `_is_private_ip` uses `ipaddress` correctly
(unwraps IPv4-mapped IPv6; includes ULA `fd00::/8`).

### 3.5 Forward mode

`X-Zen-Forward-Origin` (set by the userscript page hook) makes the bridge relay
the request to the named origin instead of the route table (`:1414-1428`).
Validation `_validated_forward_origin` (`:784-811`):

- absent header → not forward mode;
- duplicated/comma header → refuse "duplicated X-Zen-Forward-Origin header";
- unparsable → refuse;
- scheme must be **https** and hostname present;
- no embedded username/password;
- `_is_fetchable_public_url` must pass (public host; SSRF guard);
- returns `raw.rstrip("/")` as the origin.

On refusal the bridge returns `403 {"error":{"message":"Forward refused: <reason>","type":"proxy_error"}}`
and logs `[forward] refused (<reason>) from <ip>` (`:1417-1420`). The header
never travels downstream (stripped `:831`; test-pinned). Relay semantics:
`neutral=True` → no `x-opencode-session`, generic `PROXY_UA` tag, no
MissingSessionID retry; URL = origin + exact incoming path + raw query
(`:1424-1425`). The request still gets image intake first and still calls
`remember_auth_ip` on success (`:1477-1478`).

There is **no owner-key or auth check** on forward mode: any caller who can
reach the tunnel can make the bridge relay arbitrary requests to arbitrary
public https origins with their own headers/body. This matches the documented
"no key ceremony" design, but turns the bridge into an open (public-only) HTTP
relay and, combined with open CORS, a cross-origin relay for any website —
residual risk in §3.8.

### 3.6 SSRF / DoS guards inventory

| guard | where | notes |
|---|---|---|
| image fetch SSRF gate, every redirect hop | `:379-401`, `:484-492` | public IPs only; loopback only for own store |
| host allowlist (optional) | `:361-376` | bare hostnames; empty = all; **not re-applied on redirects** |
| redirect cap | `:486` | 3 hops |
| per-image byte cap | `:499-500` | 12 MiB, streamed |
| request body cap | `:225` | ≈18.4 MiB, Flask 413 |
| base64 pre-decode cap | `:1319-1322` | avoids decode memory spike |
| upload byte cap | `:1270-1272` | same 12 MiB |
| Pillow pixel guard | `:347-348` | warns at 50M, errors at 100M; no `verify()` |
| request-body streaming for multipart | `:1344-1349` | route streams the file part in 64 KiB chunks into the store; Werkzeug may spool parts to temp while parsing; the body cap still applies |
| negative cache / LRU bounds | `:334-339`, `:421` | bounded |
| token compare constant-time | `:1306` | non-ASCII header could raise TypeError → 500 (edge) |
| path traversal + dotfiles | `:1368`, `:1387` | test-pinned |
| forward target validation | `:784-811` | https/public/no creds/one value |

Missing: outbound response size cap (buffered mode buffers arbitrary `up.content`
`[I]`), outbound transformed-body size cap, per-IP rate limits, upload content
validation, DNS-rebinding-resistant fetch (resolution is checked, then
`requests` resolves again: TOCTOU) `[I]`, and re-validation of redirects for
proxied upstream calls (`allow_redirects` default).

### 3.7 Secrets, config files, permissions

| item | location | perms | notes |
|---|---|---|---|
| upload token | `ZEN_CONFIG_DIR/upload-token` (`:297`) | 0600 (`:306-309`) | only in token mode; outside public image dir by design |
| owner key pin | `ZEN_CONFIG_DIR/owner-key.sha256` (`:1085-1086`) | 0600 (`:1133-1137`) | sha256 only, no secret |
| provider keys | nowhere on the server | — | forwarded per request, never stored/logged |
| session file | `SESSION_FILE` default `~/.zen-proxy-default-session` | 0644 by default; start script `umask 077` | contains a UUID |
| logs | `~/logs/zen-bridge.log` (rotator) + stdout redirect | 0644 default | contain client IPs, upstream URLs, image URLs; no keys |
| image store | `IMAGE_DIR` | default umask | public-read via HTTP |
| userscript token | browser GM storage (not page localStorage) | — | userscript never writes it to DOM (US-3 fix) |

Start script (`start-zen-proxy.sh`): `umask 077` (line 1), sources optional
`start-zen-proxy.local.sh`, defaults `IMAGE_PUBLIC_HOST` to a placeholder, sets
`ZEN_DIR=$HOME/Documents`, `pkill -f zen-cors-proxy`, `nohup python3
"$ZEN_DIR/zen-cors-proxy.py" 8081`, prints healthz and log tail. Deployment
assumption: the repo is copied to `~/Documents`, not run from the checkout
(audit P3.5; still true) **[V]**.

### 3.8 Residual risks / tech debt (security & quality)

Severity is relative to the owner's threat model ("hobby tool on a tunnel").

| # | Risk | Evidence | Notes |
|---|---|---|---|
| R1 | Forward mode is an unauthenticated public HTTPS relay; any web page can use the tunnel as a CORS-readable proxy to any public origin with its own key | `:1414-1428`, CORS `*`; `test_security.py` explicitly asserts "relays with whatever key" | abuse/billing risk; fix = owner-key gate or explicit `FORWARD_ALLOW` list |
| R2 | A successful **forwarded** request calls `remember_auth_ip` and therefore can TOFU-pin the caller's key as owner before the real owner ever chats | `:1477-1478`, `:1514-1515`, `:1117-1144` | token mode only; impact = attacker gets upload token |
| R3 | Intake fetches run before routing/forward checks, unauthenticated → arbitrary public URL fetch / timing oracle / bandwidth DoS | `:1408` vs `:1417`/`:1430` | move transform after route validation, or gate on owner key |
| R4 | Image LRU has no byte cap (≈2 GB worst case) and no stats | `:334-339`, `:404-430` `[I]` | §6 fixes |
| R5 | Serial image fetches; 4 slow URLs can add >2 min to a request (each up to 8s connect + 30s read, plus redirects) | `:481-482`, `:563-604` | parallelize with per-request deadline |
| R6 | Upstream response fully buffered (no cap) in non-stream mode | `:1528` `[I]` | add response cap |
| R7 | DNS TOCTOU on image fetch; redirect hops skip the optional allowlist | `:395-401`, `:484-492` | pin resolved IP or use a resolver-aware client |
| R8 | Non-image uploads/`text/html` bodies stored and served as image MIME; no `nosniff` | `:1278-1282`, `:1400-1401` | add magic sniffing + headers |
| R9 | Open store accepts arbitrary bytes, zero-byte uploads (`"!!!"` base64 → 0-byte file, HTTP 200), no rate limit | `:1323-1335`; probe **[V]** | quota scan per upload is the only bound |
| R10 | `/` and `/v1` publish upstream base URLs + version | `:887-894` | keep `/healthz` minimal, trim info body |
| R11 | HTML upstream errors rewritten as "invalid API path" (401/403/5xx from WAF/portal) | `:1518-1527` **[V]** | must stop mislabeling (see §4) |
| R12 | `requests` follows upstream redirects silently (auth stripped cross-host, POST→GET on 301/302) | `:1461`, `:1501`, `:1509` `[I]` | a top 401 candidate |
| R13 | No request id / structured logging / redacted upstream-body capture | §1.11 | §4 |
| R14 | Dev server, threaded, no timeouts/limit; no graceful shutdown | `:1555` | Rust rewrite |
| R15 | Upload token compare can raise `TypeError` on non-ASCII header (500) | `:1306` `[I]` | encode/compare bytes |
| R16 | TOFU owner pin file/cache never invalidated without restart; env `OWNER_KEY_SHA256` changes need restart | `:1093-1114` | document/restart |
| R17 | Flat store identity by filename, no dedupe, sidecar orphans, O(n) quota scan | `:1218-1284` | §6 |
| R18 | Docs drift (version 2.7/2.5 vs code 2.9; SESSION_FILE path; log path; token location comment at `:211-212`; test docs) | §8.4 | fix during contract phase |
| R19 | Live shell tests stale/non-asserting; intake `CACHE_OK` is a no-op; no CI/pytest | §8 | fix before rewrite to protect parity |
| R20 | Userscript `testBridge` reads `d.upstreams` from `/healthz`, which no longer returns it → "uploads ready ()" | `janitorai-image-intake.user.js:1231` vs bridge `:914` | cosmetic stale UI |
| R21 | Userscript page-hook injection needs inline-script CSP allowance; if JanitorAI tightens CSP, auto-learn/forward silently stops (bridge sees no request) | `user.js:687-805` `[I]` | diagnostic: "no request id" + CSP error in console |
| R22 | Userscript forward mode is blocked by JanitorAI CSP when bridge origin isn't allowed (documented); failure surfaces as generic `NetworkError` | README `:114-120`, `CHANGELOG.md:17-25` | bridge never sees it |
| R23 | `/intake.user.js` is public and always full 65 KB (no ETag/conditional GET) | `:263-279` | minor |
| R24 | `grep TODO/FIXME` result: only one NOTE about the Flask reloader (`:1553`); no TODO/FIXME debt markers in the source | grep **[V]** | debt is structural, not annotated |

---

## 4. Reliability and diagnostics (the important section)

### 4.1 Why a 401 is opaque today

Relevant facts **[V]**:

- Request log line (`:1455-1457`):
  `POST /v1/chat/completions -> https://opencode.ai/zen/go/v1/chat/completions [opencode, session:abcd1234... via derived:api-key] stream=True 1234b`
  → shows method, path, upstream URL, slot, session prefix/source, stream flag,
  body bytes. **Not shown:** model, Authorization presence/value fingerprint,
  route *reason*, forwarded header names, redirect chain, retry count,
  `x-opencode-session` sent/not, upstream content-type.
- Response log line (`:1529-1530`, `:1494-1495`):
  `<- 401 https://... (59b, 0.1s)` → status, URL, response size, duration.
  **Not shown:** response body, response headers, whether the body was rewritten.
- In buffered mode the upstream body is passed through to the client, so the
  user *may* see the raw OpenCode error in JanitorAI — but only if the frontend
  displays it; the operator's log has nothing.
- In streaming mode a 401 body is streamed verbatim; in buffered mode an HTML
  401 is **replaced** by `{"error":{"message":"Upstream returned HTML (status
  401) — invalid API path: /chat/completions","code":401}}` — a lie about the
  cause (§4.2 D11).
- `/debug/last`, request ids, key fingerprints, model logging: none exist.

So the owner cannot answer even the first diagnostic question: *did OpenCode
actually return "Invalid API Key", or did JanitorAI/ a WAF / the bridge generate
it?* That is exactly what §4.4 fixes.

### 4.2 Every path that can surface a misleading 401/error

Legend for "Today from logs": **No** = nothing in logs identifies it;
**Partial** = one signal exists but it does not prove causation; **Yes** =
already identifiable.

| # | Failure surface | Mechanism / refs | Why misleading | Today from logs |
|---|---|---|---|---|
| D1 | Wrong slot via URL path | `resolve_route` path rule `:975-981`; base built `:1438-1439`; upstream 401 passed through `:1528` | JanitorAI shows the provider's 401 although the key was valid *for a different slot* | Partial: log line has slot + URL but not why/model |
| D2 | Wrong slot via `hemmingway_live_` key prefix | `:991-998` | same as D1; only Hemmingway has a prefix so unusual keys can surprise | Partial: slot appears, key prefix does not |
| D3 | Wrong slot via model self-routing (`deepseek-*`, `mimo-*`, `xiaomi-*`, `hemmingway-*` on a generic `/v1`) | `:1000-1014` | **Most plausible "valid key, 401"** on OpenCode: a preset/character model named e.g. `deepseek-chat` silently sends the OpenCode key to DeepSeek | **No**: model never logged, route reason never logged |
| D4 | Authorization missing/empty from client | `:814-837` forwards nothing; `pick_session_id` falls back to default session | upstream says invalid key; the key may never have left the browser (empty config field, blocked header) | No: auth presence not logged |
| D5 | Auth header dropped by whitelist (e.g. Azure `api-key`, custom `Authentication`) | whitelist `:833-837` | upstream 401 although the client sends a credential | No: forwarded header names not logged |
| D6 | Upstream base URL wrong (`_slot_base` appends `/v1` only to bare origins; path-bearing `UPSTREAM_URL` used verbatim) | `:71-80`, `:87` | e.g. `UPSTREAM_URL=https://opencode.ai/zen/go` → `.../zen/go/chat/completions`; provider answers 401/404 and the operator blames the key | Partial: URL is logged; no warning at startup |
| D7 | Upstream redirect chain followed silently; `requests` strips `Authorization` on cross-host redirect and turns 301/302 POSTs into GETs | `:1461-1463`, `:1501-1502`, `:1509-1511` use default `allow_redirects=True` `[I]` | final 401/404 from the redirect target, auth lost in transit; nothing in logs | No: `up.history` never recorded |
| D8 | Missing/invalid `x-opencode-session` | injection only if `"opencode" in base` `:99`, `:842-843`; retry `:1467-1476`, `:1503-1513` | OpenCode normally answers 400 MissingSessionID; if it (or a mirror) answers 401, it looks like a bad key. Stream-mode retry is silent | Partial: non-stream logs "still reports MissingSessionID"; stream does not; no "session sent" field |
| D9 | Forward mode to an OpenCode origin | `neutral=True` (`:1427`) suppresses session injection and the retry (`:1467` gate); U-A tag generic | a relayed request to OpenCode without `x-opencode-session` fails even though the key is fine; forward mode is sticky in GM storage | Partial: `[forward] METHOD path -> origin` line exists; no warning "forwarding to OpenCode" |
| D10 | Forward refusal fell through to a default upstream (older builds; fixed 2.6) | current `:1417-1420` refuses with 403 and reason | historical; keep test-pinned | Yes: `[forward] refused (...)` + 403 body names reason |
| D11 | HTML error page (Cloudflare/WAF/auth portal/login redirect) from a non-stream upstream | `ct = up.headers.get("content-type")`; `if "text/html" in ct:` replace body with "invalid API path" JSON `:1518-1527` **[V]** | tells the user the API path is wrong when the real cause is 401/403/5xx/WAF; the original page is discarded | No: upstream content-type/body not logged |
| D12 | HTML 200 page (ngrok warning, captive portal, login page) in buffered mode | same rewrite; status kept 200 | JanitorAI sees HTTP 200 with an error JSON instead of a provider reply → "empty/invalid response" confusion | No |
| D13 | Non-stream drops all upstream headers | `:1517-1531` only CORS + CT | `WWW-Authenticate`, `Retry-After`, `x-request-id`, `cf-ray`, rate limits lost → no way to correlate with provider support | No |
| D14 | Stream vs buffer inconsistency | stream returns raw error/HTML + upstream headers; buffer rewrites HTML and drops headers `:1488-1499` vs `:1517-1531` | same upstream failure looks different depending on `stream` flag; support/debug confusion | No |
| D15 | Transport errors | 502 "Connection to upstream failed: <e>"/504 timeout/502 generic `:1533-1544` | detail exists server-side; JanitorAI may show generic network error | Yes: `[ERROR] Upstream connection failed: ...` |
| D16 | Host HTTP proxy env (`HTTPS_PROXY`) or VPN MITM changes/strips auth | `requests` defaults `trust_env=True`, no logging of effective proxies `[I]` | 401 from the proxy/interceptor, indistinguishable from provider 401 | No |
| D17 | `MAX_CONTENT_LENGTH` 413 | Flask default HTML 413, **no CORS** `:225` **[V]** | browser/JM shows a CORS/network error, not "request too large" | Partial: Werkzeug access log shows 413; no bridge JSON |
| D18 | Request never reaches the bridge (CSP `connect-src`, mixed content, wrong base path incl. `/v1` in the base field, ngrok interstitial, tunnel down) | no route executes; userscript `testBridge` probes `/healthz` `[I]` | generic `NetworkError`/"unreachable"; could look like an auth problem in JanitorAI | No, *absence* of any request log line is the only signal |
| D19 | Userscript manual bridge base includes `/v1` | `bridgeBase()` strips trailing `/` only (`user.js:510-512`); then `/healthz` → `/v1/healthz` 404, uploads → `/v1/img/upload` 404 | "Test failed"/"upload failed HTTP 404"; easy to misread as provider auth issue | No |
| D20 | Forward origin header contains a path | `fwd_origin + flask_req.path` (`:1425`) duplicates paths | target 404 (or 401 from a wrong route) | No |
| D21 | Image fetch failures (vision quietly missing) | `[imgintake] fetch failed...`/host skipped/blocked `:466-513` | model receives the link as text; owner wonders why vision is broken; not a 401 but same "silent degradation" class | Partial: warning lines exist, but no per-request summary of attached vs skipped |
| D22 | Upload-token 401 conflated with provider 401 | `/img/upload` 401 JSON (`:1306-1310`); userscript maps only upload 401→BAD_TOKEN (`user.js:643`) | toasts showing "401" may be the store, not the provider | Yes for uploads (`[imghost] upload rejected...`), no for chat |
| D23 | `/img/token` 403 because no successful chat yet bound the IP | `client_is_bound` `:1174-1183`; userscript retries once then asks for a message (`user.js:589-621`) | user believes auth/key is broken; actually binding needs one successful chat (or owner-key proof) | Partial: `[imghost] token bootstrap refused ...` |
| D24 | Owner key changed but pin not rotated → chats still work (keys aren't stored) but upload token bootstrap fails | TOFU pin file `:1085-1144`; README `:229-238` | "401"/403 mix after switching keys | Yes: pin warning at bootstrap; bootstrap refusal log |
| D25 | `/models` 401 due to wrong slot | same as D1, via `/models` route | JanitorAI model list fails with 401 | Partial: request log |
| D26 | 400 MissingSessionID retried silently in stream mode | `:1467-1476` has no log | a retried failure is invisible; harder to correlate | No |
| D27 | `resolve_route` 404 for unrecognized-but-valid API paths (e.g. `/v1/files` isn't in `strip_api_prefix`) | `:958-962` | user sees 404/network error, not "path unsupported" | Yes: `404 GET/POST ...` log |
| D28 | Body rewrite side effects | `maybe_transform_body` re-serializes; duplicate JSON keys collapse; content-length recalculated | unlikely to cause 401, but can cause provider 400; only success count is logged, not "rewritten=true" | Partial |

### 4.3 OpenCode "Invalid API Key" — ranked code-level hypotheses

The bridge cannot currently prove any of these; §4.4 is designed to
discriminate them. Ranking is based on code reachability and the owner's setup
(OpenCode GO at `https://opencode.ai/zen/go/v1`, bridge works for other things):

| rank | hypothesis | how it produces a 401 with a valid key | discriminating signal to add |
|---|---|---|---|
| H1 | Model-name self-routing sent the request to DeepSeek/Xiaomi/Hemmingway while the OpenCode key was in `Authorization` | D3 | log model + route reason + slot; per-slot "last successful key fingerprint" |
| H2 | `UPSTREAM_URL` override in `start-zen-proxy.local.sh` points at a different base than the owner thinks (leftover Xiaomi/mirror URL), while JanitorAI holds the OpenCode key | D6 | startup/doctor route map: effective base per slot + warning if override shape looks off |
| H3 | Forward mode is on in the userscript (persisted GM setting) and OpenCode is the target; relay is neutral (no `x-opencode-session`) and OpenCode rejects it | D9, D8 | log forward mode + session-injected flag; doctor warns "forward mode targets OpenCode" |
| H4 | Upstream redirect to another host dropped `Authorization` (or a WAF/auth portal answered) | D7, D11 | record `up.history` chain + final URL; capture raw error body/headers; stop relabeling HTML |
| H5 | Host proxy env / VPN MITM altered the request | D16 | log effective `requests` proxy settings; doctor: direct-vs-proxy probe |
| H6 | Key pasted with whitespace/newline, expired plan, or provider-side entitlement incorrectly mapped to "Invalid API Key" | external | raw body + response headers + key fingerprint prefix so the owner can compare with OpenCode's own UI |
| H7 | Missing `x-opencode-session` (normally 400) presented as 401 by a mirror/proxy | D8 | capture sent-header bool and raw status/body |
| H8 | Image intake bloated/rewrote the body and provider rejected it (more likely 400/413, not 401) | §2, D28 | body size + attached-image count + rewrite flag |

### 4.4 Proposed diagnostics design

Design goals: (a) every response carries a correlation id; (b) the last N
upstream exchanges are inspectable with **raw** upstream status/headers/body
(redacted), from the CLI/UI and from the userscript; (c) a self-test mode tells
the owner which slot/key/base is wrong before a chat is blamed; (d) nothing
sensitive is exposed publicly.

#### 4.4.1 Per-request id

- Generate a `req_id` (16 hex, or `ULID`) at the top of **every** handler
  (proxy, upload, token, userscript) and a monotonic `attempt_id` per upstream
  attempt.
- Log format: `req=<id> ...` on every existing log line; add a structured JSON
  log mode (`LOG_FORMAT=json`) for machine parsing.
- Response headers (non-secret): `X-Zen-Request-Id`, `X-Zen-Slot`,
  `X-Zen-Route-Reason`, `X-Zen-Upstream-Status`, `X-Zen-Key-Fp` (first 8 hex of
  sha256(bearer)), `X-Zen-Session-Source`, `X-Zen-Intake` (attached/skipped
  counts).
- Add `Access-Control-Expose-Headers: X-Zen-Request-Id, X-Zen-Slot,
  X-Zen-Upstream-Status, X-Zen-Key-Fp` so JanitorAI's page JS / the userscript
  page-fetch fallback can read them (GM requests can read all headers anyway).

#### 4.4.2 Sanitized ring buffer of recent upstream exchanges

In-memory `deque(maxlen=200)` (or `500` if cheap), each entry capped (~8 KiB of
captured body) so worst case is a few MB. Appended after every upstream attempt
(success or failure), including transport errors.

```jsonc
{
  "req_id": "9f3a1c2d4b5e6f70",
  "ts": "2026-12-02T19:31:02.412Z",
  "duration_ms": 183,
  "client": {"ip": "203.0.113.9", "xff": "203.0.113.9", "direct_peer_loopback": true},
  "request": {
    "method": "POST", "path": "/v1/chat/completions", "query": "",
    "slot": "opencode", "route_reason": "default",
    "neutral_forward": false, "forward_origin": null,
    "model": "deepseek-chat", "stream": true,
    "body_bytes": 18422, "messages": 27,
    "intake": {"attached": 2, "skipped": 0, "rewritten": true},
    "auth": {"present": true, "scheme": "Bearer", "key_fp": "a1b2c3d4"},
    "session": {"source": "derived:api-key", "prefix": "f0fb4008",
                "opencode_header_sent": true}
  },
  "attempts": [{
    "upstream_url": "https://api.deepseek.com/v1/chat/completions",
    "history": [{"status": 302, "location": "https://api.deepseek.com/"}],
    "status": 401,
    "resp_headers": {"content-type": "application/json", "www-authenticate": "Bearer",
                     "x-request-id": "…", "cf-ray": "…"},
    "resp_body": "{\"error\":{\"message\":\"Invalid API Key\",...}}",   // redacted + truncated
    "error_kind": null, "retried": false
  }],
  "hints": ["key fingerprint has never succeeded on this slot",
            "model 'deepseek-chat' self-routed this request away from /v1"]
}
```

Redaction rules (mandatory): never store the `Authorization` value or any
`X-Upload-Token`/query `api_key|key|token|sig`; redact `ry-…`/`sk-…`/long
high-entropy tokens with `[redacted]`; store the key fingerprint only; capture
**error bodies by default**, not successful ones (roleplay/PII); add
`DEBUG_CAPTURE_BODIES=errors|all|none` (default `errors`).

#### 4.4.3 Endpoints

| endpoint | auth | content |
|---|---|---|
| `GET /debug/last?n=20&errors=1` | owner-only* | newest ring-buffer entries (summary list), `errors=1` filters status>=400 or transport error |
| `GET /debug/requests/<req_id>` | owner-only* | one full entry incl. upstream body/headers |
| `GET /debug/config` | owner-only* | effective route map (slot → base host+path, aliases, session_header, key prefix, model prefixes), effective env (secrets masked: token "set/not set", owner pin fingerprint prefixes), store path/quota, PIL/image flags, warnings list, version/uptime |
| `GET /debug/store/stats` | owner-only* | store/cache stats for the control UI (§6.6) |
| `GET /debug/ping` | public | `{ok:true, req_id}` (no config leakage) |

\* Owner-only = direct loopback/private peer with no XFF **or** a request
bearing the pinned owner key / a dedicated `ZEN_DEBUG_TOKEN` (constant-time,
persisted 0600). Never CORS-open; return `404` (not 403) to outsiders to avoid
fingerprinting.

`/debug/config` must include a **warnings** array, e.g.: override base has a
non-`/v1` path; `IMAGE_PUBLIC_HOST` unset; Pillow missing; token mode open but
`DEBUG` exposed; forward mode seen recently; owner pin exists but no successful
chat seen since restart; `HTTPS_PROXY` set; conflicting `PORT` env/argv; session
file unreadable.

#### 4.4.4 `--doctor` / self-test mode

`zen-bridge doctor [--slot SLOT] [--key KEY|--key-stdin] [--json]`
(standalone CLI in the same binary, does **not** start the server):

1. Config validation: parse env/TOML, print effective route map, flag
   `UPSTREAM_URL` shapes (`bare host → /v1 appended`, path override used
   verbatim), `SESSION_FILE` mismatch, store writability, permissions of
   secret files, port availability.
2. For each configured slot: `GET {base}/models` (or `/v1/models`) with the
   supplied key or none; record status, headers subset, raw body (redacted);
   classify: ok / auth-401 / not-found / waf-html / tls / dns / timeout. Print
   the slot's expected key-prefix/model-prefix so the owner can see mismatches.
3. `GET /healthz` against a locally started ephemeral instance (bind
   `127.0.0.1:0`): verifies CORS preflight, 404 shape, `/img/<bad>` 404,
   `MAX_CONTENT_LENGTH` 413, upload round-trip into a temp store, intake
   transform on a synthetic 1×1 PNG link served by a local fixture server
   (no external network), SSE passthrough through a local echo upstream.
4. Forward mode: validate an origin, print refusal reasons for bad inputs; warn
   if OpenCode is a forward target.
5. Exit non-zero on failures; `--json` output mirrors the `/debug/config`
   schema so the control UI can show it.

Also add `GET /debug/selftest` (owner-only) that runs the subset that does not
need a key: config, store, transform, CORS, routing. Keep it cheap.

#### 4.4.5 In-userscript "What failed?" panel

Add a collapsible panel/section in the existing settings sheet
(`janitorai-image-intake.user.js:1143-1263`):

- last N interactions with the bridge (healthz/test, `/img/token`, upload,
  and — for forward mode — the last reroute): URL host, status, timestamp,
  parsed bridge error message, `X-Zen-Request-Id` (via `GM_xmlhttpRequest`
  response headers; the header must be exposed for the page-fetch fallback),
  duration, ngrok-interstitial detection.
- "copy diagnostics" produces JSON with: script version, learned/pinned status,
  bridge origin, open/token store state, whether hooks were injected (CSP
  signal), forward mode on/off, last errors, request ids. **Never** include the
  upload token or provider key.
- Explain D18/D19/D22/D23 states in human terms (e.g. "the bridge never saw this
  request — check tunnel/CSP/base URL" vs "the bridge saw it and the provider
  answered 401 — request id …").
- Add a "Test upstream chat" button (opt-in, explicitly warns it spends a tiny
  model call) that sends a 1-token chat through the bridge and shows slot +
  upstream status + raw error body; this is the single most useful button for
  H1–H8.

#### 4.4.6 Making the 401 specifically diagnosable

On any upstream 4xx/5xx, the bridge should capture and expose (owner-only):

- exact upstream URL (method, path, query with credentials redacted), **slot**,
  **route reason**, **model**, **stream**, **attempt count**, **redirect
  history**, **session header sent (bool)**, **key fingerprint prefix** and
  whether that fingerprint ever succeeded on that slot, **raw upstream body**
  (truncated), **upstream response headers** (content-type, `WWW-Authenticate`,
  `Retry-After`, `x-request-id`, `cf-ray`, provider-specific).
- A human `hints[]` array derived from the above, e.g.:
  - "401 with a key fingerprint that has never succeeded on slot X; last
    successful fingerprint on X: Y" (D2/D3/D4),
  - "model 'deepseek-chat' self-routed this request; slot was chosen by model
    prefix, not by path" (H1),
  - "forward mode was used; no x-opencode-session sent; OpenCode target" (H3),
  - "upstream redirect chain dropped Authorization per HTTP library rules"
    (H4/D7),
  - "upstream returned HTML (content-type text/html); body preserved, not
    rewritten as 'invalid API path'" (D11).
- Preserve the upstream body/status to the client (do not replace), but add
  `X-Zen-Request-Id`/`X-Zen-Upstream-Status` headers and (optionally) a JSON
  `meta.zen_debug` object only when `DEBUG_ENRICH_ERRORS=1`; default = headers
  only, to avoid breaking client parsing.
- Store a compact "last 401" summary separate from the ring buffer so it
  survives buffer churn: `GET /debug/last401` returns the most recent 5 distinct
  401s with all fields above.
- Log line on every 401:
  `req=… 401 slot=… reason=… model=… url=… keyfp=… session_sent=… cf=… body="…"`
  (body truncated to ~2 KiB and redacted).

Implementation order (Python quick win): request id + response headers + ring
buffer + `/debug/last` + `/debug/config` + 401 logging/capture + forward
warning + doctor `--slots`. Estimated 300–500 LOC in the current file (or a
small `zen_diag.py` module) and 0.5–1 week with tests. Doing this **before** the
rewrite gets the owner actionable data for the OpenCode 401 now and produces the
fixtures the Rust port needs.

---

## 5. Multimodal generalization design

### 5.1 Constraints

- JanitorAI is text-only; the only channel is markdown links inside message
  text (`README.md:8-9,177-198`). Therefore "multimodal" must keep the
  **link-in-text** contract: users paste/insert a link, the bridge fetches and
  converts it to provider-native parts, provider sees parts.
- Some providers accept only `image_url` parts (OpenAI chat completions), some
  accept `input_audio` (OpenAI), some accept `file`/`input_file` (Responses
  API), most accept none of the exotic ones. Capabilities must be **declared per
  slot/model**, never guessed; unsupported → keep the link as text (graceful
  fallback) and note it in diagnostics.
- The bridge cannot become a general file server; arbitrary documents must not
  be public-read like images are today.

### 5.2 Proposed syntax (backwards compatible)

Keep the existing image forms **exactly** as-is:

```
![alt](https://host/a.png)            # existing markdown image  → image_url
https://host/a.png                    # existing bare image URL → image_url
```

Add an explicit media-link family, kind keyword required so ordinary markdown
links are never hijacked:

```
[audio](https://host/voice.ogg)
[video](https://host/clip.mp4)
[file:report.pdf](https://host/r.pdf)
[file](https://host/r.pdf)             # name derived from URL basename
```

EBNF-ish:

```ebnf
media_link = "[" kind [ ":" name ] "]" "(" url ")";
kind       = "audio" | "video" | "file";
name       = 1*( printable - "]" );   (* used for provider filename/extension *)
url        = "https://" …             (* same URL token rules as images      *)
```

Rationale: `![...]` is already taken by images and rendered by JanitorAI /
userscript as an image; `[audio]`/`[file:…]` reads naturally, is typeable, and
does not collide with normal links because of the required keyword. Optional
aliases for future-proofing: `[media:audio](url)`, `[media:file:name](url)` —
the parser may accept them but the userscript buttons emit the canonical short
form. If even that is considered too hijack-prone, require a leading `!`
(`![audio](url)`) — but note the userscript renderer currently treats every
`![…]` as an image; the canonical form avoids touching that code path.

The userscript gains attach buttons/menus for audio/file (and a "paste media
link" action) emitting the canonical markdown; drag & drop of non-image files
currently is deliberately ignored (`user.js:1052-1058`) and should become
kind-aware.

Parser contract: extraction is token-based on the same text the userscript
inserts; never rewrite ordinary `[label](url)` links; unknown/unsupported kinds
are left untouched. Update `_extract_urls` → `extract_media_refs(text) ->
Vec<MediaRef {kind, url, name, span}>` and `_strip_urls_from_text` → strip only
the exact matched spans for successfully converted refs (safer than regex
re-stripping).

### 5.3 Content-part registry keyed by MIME/ext

Internal registry (config-driven in Rust; constant table in the interim):

| media kind | accepted MIME/ext | primary part shape | fallback |
|---|---|---|---|
| image | `image/png,jpeg,webp,gif` (+ magic sniff) | `{"type":"image_url","image_url":{"url":"data:<mime>;base64,…","detail"?}}` | bytes unchanged if Pillow/Rust encoder unavailable |
| audio | `audio/wav,wav,mp3,mpeg,ogg,opus,flac,m4a` | OpenAI chat: `{"type":"input_audio","input_audio":{"data":"<b64>","format":"wav-or-mp3"}}` (formats limited; transcode only if explicitly enabled) | provider-specific `{"type":"audio_url","audio_url":{"url":…}}` if capability declares it; else text link |
| file | `application/pdf`, `text/plain,md,csv,json`, docx/epub (zip) | provider file part (`{"type":"file","file":{"filename","file_data":"<b64>"}}` for Responses-compatible; `input_file` variants) **or** extracted text part | text extraction (pdf/docx/txt) inserted as `{"type":"text","text":"[attached file: name]\n<extracted>"}`, wrapped with provenance markers and truncated; else text link |
| video | `video/mp4,webm,…` | no standard OpenAI chat part in practice | keep link; future: first-frame PNG via ffmpeg behind a feature flag + capability opt-in |

The registry maps `(kind, sniffed MIME, extension)` → `PartSpec`, so a renamed
file (`report.pdf` that is actually a ZIP) fails sniffing and falls back rather
than being sent as a PDF. Provider capability caps live next to the slot config
(§5.4).

### 5.4 Per-provider capability caps and graceful fallback

Add to each slot (env/TOML, defaults conservative):

```toml
[providers.opencode.capabilities]
images = { parts = 4, max_bytes = 12_000_000, max_dim = 1568,
           formats = ["png","jpeg","webp","gif"] }
audio  = { parts = 1, max_bytes = 25_000_000, formats = ["wav","mp3"],
           part = "input_audio" }
files  = { parts = 2, max_bytes = 50_000_000,
           formats = ["pdf","txt","md"], part = "file", extract_text_fallback = true }
video  = false
```

Rules:
- Capability is per slot, optionally overridden per model prefix/name (e.g.
  `models."openai/gpt-4o"` supports images+audio; a `deepseek-chat` model
  supports none → all media stays text).
- If a model is unknown, default to **images only**, because that is the one
  capability the current feature already relies on.
- Fallback is always "leave the link visible, log why": a per-request
  `X-Zen-Intake-Skipped: audio=1(reason=unsupported),file=1(reason=too_big)` and
  a ring-buffer note; optionally a text prefix `[media not attached: audio]` —
  default off to avoid polluting roleplay prompts.
- Never silently drop content: if conversion fails, the original markdown
  remains in the text (same rule as images today).

### 5.5 Pipeline changes (language-agnostic; Rust mapping later)

```
for each message (user/assistant only):
  refs = extract_media_refs(text)                 # images first, then audio/file/video
  refs = refs.filter(dedupe by canonical url)
  plan = budget.plan(refs, newest_first=True, caps=slot.capabilities)
  for ref in plan:
     fetched = fetch(ref.url)                     # SSRF gate, caps, redirects, cache
     mime, bytes = sniff(fetched)                 # magic bytes win over headers/ext
     spec = registry.resolve(ref, mime, ext)      # may extract text / transcode
     if spec unsupported/over cap: skipped += 1; continue
     parts.push(spec.part); attached += 1; store.put(bytes, mime)
  rewrite text: strip only converted refs; prepend text part if non-empty;
  append media parts (stable order: text, then refs in reading order)
```

Budgeting: global per request and per media kind; count pre-existing parts
already in message content; global byte cap (e.g. 32 MiB) and estimated token
cap (e.g. 8k image tokens) in addition to part counts; newest-first; dedupe
before fetch; per-request deadline (e.g. 20 s) with parallel fetches and
cancellation. Token estimate for images: `ceil(w/512)*ceil(h/512)` tiles is the
common approximation (or `w*h/750`); treat as configurable heuristic, store it
in diagnostics only.

### 5.6 Budget / token math (guidance)

- Images dominate tokens: 1568 px max side ≈ up to ~4 k tokens; 4 images ≈
  up to ~16 k tokens. Expose `IMAGE_INTAKE_MAX_DIM=1568` and the PartSpec
  estimated tokens so the UI can warn.
- Audio: token cost is provider-specific (OpenAI ≈ seconds-based); cap seconds
  by duration sniff if feasible, otherwise by bytes.
- Files/text extraction: hard cap extracted characters (e.g. 50k chars ≈ 12k
  tokens) and mark truncated.
- Keep the 4-part default for images; providers reject >4 image parts
  (`:216-218`).

### 5.7 Security for non-image media

Reuse every image guard, plus:

- **MIME sniffing** (magic bytes) for all fetched content; declared ext/MIME is
  advisory only. Reject mismatch (`report.pdf` that is HTML/JS/ZIP → fallback).
- **Zip archives** (docx/epub): enforce entry count, per-entry and total
  decompressed size, compression-ratio ceiling (zip-bomb guard), path safety
  when extracting (no `..`), timeouts. Prefer streaming extraction.
- **PDF**: parsing is the biggest new attack surface. v1 recommendation: do
  **not** parse PDFs in-process; either rely on provider file APIs or text
  extraction behind a strict feature flag with time/memory limits and a
  dedicated worker/process. Never render PDFs server-side.
- **Audio/video**: no transcoding by default; container sniffing only. Optional
  ffmpeg-based extraction must run sandboxed with timeouts and resource limits
  (separate feature/binary dependency).
- **Malware-ish uploads**: keep non-image uploads out of the public image store;
  require token mode + non-public storage + `Content-Disposition: attachment`
  and `nosniff` on download; never execute or render fetched content; optional
  ClamAV hook out of scope.
- **SSRF**: identical gate, applied before and after every redirect; pin the
  resolved IP or re-check at connection time (avoid DNS rebinding).
- **Store exposure**: arbitrary documents uploaded by one user must not become
  world-readable; signed/short-lived URLs or owner-only reads.

### 5.8 Caching interaction

- Fetch → sniff → sha256 → CAS (same design as §6); media parts cached by
  content hash + derived variant (downscaled image, transcoded audio, extracted
  text keyed by `(hash, extractor_version)`).
- URL→hash map dedupes identical media referenced through different URLs.
- Negative cache with backoff; never cache a partial/oversized fetch.
- Huge media: stream to CAS temp file, don't buffer whole bodies in RAM.

### 5.9 API / config sketch

```
POST /v1/chat/completions            (unchanged contract; new parts appear only
                                      when the slot declares support)
GET  /v1/media/capabilities          owner-only, read-only: slot → caps registry
GET  /debug/intake?req=<id>          per-request intake decisions (attached,
                                      skipped, reason, bytes, est tokens)
POST /img/upload                     unchanged for images; new optional `kind`
                                      field; non-image kinds require token mode
GET  /files/<id>                     owner-only downloads for non-image media
```

Config additions (see §5.4): capability tables per slot, budgets
(`MEDIA_MAX_PARTS`, `MEDIA_MAX_BYTES_TOTAL`, `MEDIA_FETCH_DEADLINE_MS`),
extraction toggles (`MEDIA_PDF_EXTRACT=off`), sniffing allowlist.

### 5.10 Test plan for multimodal

1. Parser unit tests: images unchanged; `[audio]`, `[file:name.pdf]`,
   `[file]`, `[video]` extracted; ordinary `[label](url)` untouched; malformed
   brackets left alone; dedupe and reading order; strip only converted refs.
2. Snippet tests per media kind with tiny fixtures (1×1 PNG, 0.1 s WAV, tiny
   PDF, text file, docx zip bomb fixture, oversized MP4 header) asserting part
   JSON shapes and fallbacks.
3. Capability matrix tests: slot declares images-only → audio/file/video stay
   text and `X-Zen-Intake-Skipped` reports reasons; slot declares audio →
   `input_audio` shape; file-capable → file part or text extraction.
4. Budget tests: global part/byte/token caps, newest-first, pre-existing parts
   counted, failed fetch does not consume budget permanently (bug fix).
5. Security tests: SSRF on each hop for each kind, MIME mismatch, zip bomb
   rejection, PDF extraction disabled by default, oversized media, never
   public-read non-image.
6. Integration: mock upstream asserts exact request JSON per provider profile;
   dual-run against Python once images are ported.
7. Fuzz: media-link grammar + URL tokenizer (proptest/cargo-fuzz).

---

## 6. Caching redesign

### 6.1 Current caches and gaps

| cache | implementation | bounds | gaps |
|---|---|---|---|
| intake URL→data URL | `OrderedDict` LRU, in-memory, per process | 128 entries, no byte/TTL limit | no dedupe across URLs → same image fetched/stored twice; base64 strings in RAM; 2 GB worst case; no stats; no single-flight; lost on restart |
| failure cache | dict url→timestamp, 60 s TTL | 1024 entries | no backoff/escalation, no persistence, no distinction DNS/404/blocked; fetch failures can be retried for the same URL within one request? (pass-level dedupe mostly prevents) |
| store quota | full directory scan on each upload, evict by mtime | 2 GiB default | O(n) per upload; sidecars counted and orphaned; no dedupe; filename identity; no index/stat endpoint; no GC of variants |
| HTTP cache of `/img/<name>` | `Cache-Control: immutable` only | forever | no `ETag`/`If-None-Match`/`Last-Modified`/304; clients re-download after cache eviction; no HEAD-specific logic; immutable is fine for content-addressed names but current names are upload ids |
| negative HTTP cache | none | — | 404/413s not cached |
| userscript preview cache | `Map` URL→blob URL in page | session | not bridge-side |

### 6.2 Content-addressed storage (CAS) design

```
<data_dir>/
  blobs/<sha256[:2]>/<sha256>.<ext>          # canonical bytes, read-only
  blobs/<sha256[:2]>/<sha256>.meta.json      # optional sidecar (mime, size, dims, pages, created)
  variants/<sha256[:2]>/<sha256>.<variant>.<ext>
  aliases/<id>                               # optional; or a DB table
  bridge.sqlite3
  tmp/
```

- Hash = sha256 of raw bytes (stream while writing to `tmp/`, then atomically
  rename into `blobs/`). Path is content-derived → immutable, safe to cache
  forever, dedupe is free.
- Upload flow: stream → hash → sniff → cap → if blob exists, discard temp and
  create/reuse alias; else rename into place. Two concurrent identical uploads
  race harmlessly (rename is atomic; or use a lock file per hash).
- Identity/API: keep the existing public URL shape `/img/<id>.<ext>` working
  for links already pasted into chats. Two options: (a) new canonical
  `/img/<sha256[:32]>.<ext>` plus an `aliases` table for legacy ids; or (b)
  always create a new short alias id pointing at the blob, preserving the
  current id semantics and returning the same URL for repeated uploads of the
  same content (dedupe at alias level). Recommendation: (b) for compatibility,
  with the CAS hash exposed in metadata and the control UI.
- Metadata SQLite schema (WAL, one writer or a pool):

```sql
CREATE TABLE blobs(sha256 TEXT PRIMARY KEY, ext TEXT, mime TEXT, size INTEGER,
                   width INTEGER, height INTEGER, pages INTEGER,
                   created_at INTEGER, last_access_at INTEGER);
CREATE TABLE aliases(id TEXT PRIMARY KEY, sha256 TEXT NOT NULL,
                     ext TEXT NOT NULL, created_at INTEGER, orig_name TEXT,
                     FOREIGN KEY(sha256) REFERENCES blobs(sha256));
CREATE TABLE variants(sha256 TEXT, variant TEXT, out_sha256 TEXT, size INTEGER,
                      created_at INTEGER, PRIMARY KEY(sha256, variant));
CREATE TABLE urls(url TEXT PRIMARY KEY, sha256 TEXT, status TEXT, http_status INTEGER,
                  mime TEXT, size INTEGER, checked_at INTEGER,
                  fail_count INTEGER, next_retry_at INTEGER);
CREATE TABLE store_stats(k TEXT PRIMARY KEY, v INTEGER);  -- cached totals
```

- Quota becomes incremental: keep `total_bytes` in `store_stats`; on insert
  increment, on eviction decrement; evict by `aliases.created_at` (oldest URL
  first) or blob LRU (`last_access_at`) until under cap. Blob is deleted only
  when no alias/variant references it (refcount via SQL count or a counter).
- Variants keyed by `(sha256, variant)` where variant encodes
  `maxdim=1568,format=jpeg,q=85` etc. Intake encoding writes derived variants
  and reuses them; no repeated Pillow work.
- HTTP: `/img/<id>.<ext>` → resolve alias → serve blob/variant with
  `ETag: "sha256"` (or short form), `Cache-Control: public, max-age=31536000,
  immutable`, `Last-Modified` from blob created_at, support `If-None-Match`
  → 304 and `If-Modified-Since`; HEAD returns headers only; add `nosniff` +
  `Content-Disposition: inline` for images / `attachment` for documents.
- Stats endpoint/UI: total/used bytes, blob count, alias count, dedupe saved
  bytes (`sum(alias sizes) - sum(blob sizes)`), variant savings, memory-cache
  hit rate, URL-cache hit/miss/negative counts, evictions, GC runs, largest
  objects, orphan candidates.
- GC: periodic or on-demand; delete unreferenced blobs/variants/temp files;
  orphan sidecars from the old store; never delete aliases that still appear in
  a live URL unless quota demands (oldest-first).
- Negative URL cache: store status/fail_count/next_retry_at; exponential
  backoff (60 s → 1 h cap); respect `Retry-After`; clear on successful fetch;
  distinguish blocked-by-SSRF (long TTL) from transient network errors.
- Migration from the flat store (one-time command):
  1. walk `IMAGE_DIR`, match the safe name regex;
  2. hash each file, dedupe into blobs, insert `blobs` + `aliases(id=<old filename
     stem/name>, sha256, ext)`;
  3. import sidecar `orig/mime/at` into alias/blob metadata; delete sidecars
     after verification;
  4. keep the old directory as a read-only fallback or symlink aliases to blobs;
     verify every existing `/img/<id>.<ext>` still resolves byte-identically;
  5. dry-run + report (files scanned, blobs created, duplicates found, bytes
     saved), then atomic swap; keep a timestamped backup.
- In-memory layer: byte-budgeted LRU keyed by blob/variant hash (not URL) for
  hot intake reads; single-flight map for concurrent URL fetches; expose metrics.

---

## 7. Rust rewrite plan

### 7.1 Goals / non-goals

**Goals:** single static-ish binary, no Python/Pillow runtime; robust HTTP
server (axum/tokio) with correct streaming/backpressure/timeouts; first-class
diagnostics; CAS image store with dedupe and a control UI; multimodal media
registry with capability caps; keep every current public contract working
during migration; tests + CI.

**Non-goals (v1 rewrite):** replicating Flask's accidental quirks; admin UI
over public TLS; server-side ASR/OCR/video transcoding; replacing the
userscript; JanitorAI bulk-edit agent (separate project).

### 7.2 Target architecture

```
zen-bridge (one crate/binary)
  main.rs            clap subcommands: serve | doctor | migrate-store | check-config
  config/            env + TOML (figment/clap), validation, effective config snapshot
  http/              axum routers: public (0.0.0.0:PORT) + admin (127.0.0.1:ADMIN_PORT)
    meta.rs          /, /healthz, /v1 (info), /intake.user.js (include_str!)
    proxy.rs         catch-all handler: intake → route → upstream → stream/buffer
    store.rs         /img/token, /img/upload (multipart), /img/<name>, /files/<id>
    debug.rs         /debug/last, /debug/requests/:id, /debug/config, /debug/selftest, /debug/store/stats
    admin.rs         embedded static UI + JSON API (session/CSRF)
  routing.rs         slots, aliases, strip_api_prefix, resolve_route -> RouteDecision{slot,suffix,reason}
  upstream/          reqwest client (rustls, no env proxy by default, explicit timeouts),
                     header build/whitelist, session derivation, redirect policy + history capture
  intake/            media ref extraction, transform, budget planner, strip/rewrite
  media/             fetch (SSRF-aware), sniff, image encode (image crate), audio/file extractors
  store/             CAS, sqlite metadata (rusqlite bundled), multipart ingest, quota/GC, migration
  auth/              owner pin/key fingerprints, IP binding, token gate, admin token, CSRF
  net/               client IP/XFF trust, private-IP classification, SSRF resolver gate
  diag/              request ids, ring buffer, redaction, structured tracing, doctor checks
  assets/            embedded userscript/UI via include_str!/include_bytes! (or rust-embed)
```

Crate choices (versions to confirm at implementation time; all rustls-only):
`axum` + `tower`/`tower-http` (cors/trace/limit/compression), `tokio`,
`reqwest` (rustls, stream, gzip), `serde`/`serde_json` (consider
`preserve_order` for body parity), `image` (decode png/jpeg/gif/webp; gradient
ops), WebP encoding via `webp` crate or `libwebp` (uncertainty — confirm
licensing/features), `sha2`, `base64`, `uuid` (v5 parity), `tracing` +
`tracing-subscriber` (+ JSON layer), `clap`, `figment`/`config` or plain
`serde`+TOML, `rusqlite` (bundled) or `sqlx`, `mime_guess`, `infer` (magic
sniff), `subtle` (constant-time), `bytes`, `futures`, `parking_lot`/`dashmap`,
`rust-embed` or `include_str!`, `tempfile`, `walkdir`, `thiserror`, `anyhow`.
No OpenSSL; `ring`/rustls.

### 7.3 Python → Rust module map

| Python (refs) | Rust location | notes |
|---|---|---|
| `VERSION`, `PORT`, env reads (`:52-58`, `:215-260`) | `config.rs` | typed config, validation, `--check-config` |
| `_slot_base`, `UPSTREAMS`, custom slots (`:71-147`) | `config/providers.rs` + `routing.rs` | keep insertion order + aliases |
| `resolve_route`, `strip_api_prefix`, `looks_like_chat_request` (`:934-1020`) | `routing.rs` | return `RouteDecision{slot, suffix, reason}` — the missing diagnostic |
| `build_upstream_headers`, `pick_session_id`, `derive_session_from_auth`, `bearer_token` (`:711-854`) | `upstream/headers.rs`, `upstream/session.rs` | UUIDv5/SHA-256 parity; redirect policy here |
| `cors_headers`, `json_resp`, preflight (`:857-901`) | `http/cors.rs`, `http/error.rs` | custom layer for `/img` no-CORS + expose headers |
| `proxy_passthrough` + retry (`:1404-1544`) | `http/proxy.rs` | stream via `Body::from_stream`, history capture |
| root/healthz/base_info/models (`:904-1026`) | `http/meta.rs` | keep JSON shapes |
| `transform_chat_payload`, `maybe_transform_body`, `_extract_urls`, `_strip_urls_from_text`, `_message_text`, `_apply_attachments` (`:517-682`) | `intake/transform.rs`, `intake/extract.rs`, `intake/budget.rs` | fix known bugs, add media kinds |
| `fetch_image_data_url`, `_encode_image`, caches (`:334-514`) | `media/fetch.rs`, `media/image.rs`, `cache.rs` | resolver-pinned SSRF, parallel + deadline |
| `_host_allowed`, `_is_fetchable_public_url`, `_is_private_ip` (`:361-401`, `:1049-1068`) | `net/ssrf.rs` | shared by intake, forward, doctor |
| `key_is_owner`, `_owner_hashes`, `remember_auth_ip`, `client_is_bound`, `_client_ip` (`:1029-1183`) | `auth/owner.rs`, `net/client_ip.rs` | keep TOFU semantics (or gate forward) |
| `img_token`, `img_upload`, `_persist_image_bytes`, `_enforce_image_quota`, `_SAFE_IMAGE_NAME_RE`, `img_get` (`:1186-1401`) | `http/store.rs`, `store/cas.rs`, `store/quota.rs` | multipart via axum `Multipart`; new CAS |
| `serve_userscript` (`:263-279`) | `http/meta.rs` + embedded asset | ETag from build/version |
| logging setup (`:149-167`) | `diag/logging.rs` | tracing JSON + human, file rotate optional |
| `if __name__` main (`:1547-1556`) | `main.rs` | `serve`, `doctor`, `migrate-store` |

### 7.4 Hard parity areas (plan for each explicitly)

| area | current behaviour (refs) | difficulty | parity approach |
|---|---|---|---|
| SSE streaming | stream if `stream:true` or `Accept: text/event-stream`; upstream headers copied minus TE/CE/CL/connection; no buffering (`:1443-1499`) | high | `reqwest` `bytes_stream` → `axum::body::Body::from_stream`; test with slow-chunk mock; verify no `Content-Length`, chunked flush, client-disconnect drop, status/error passthrough |
| buffered responses | upstream fully buffered; HTML rewritten to "invalid API path" (`:1500-1531`) | medium | **do not port the mislabeling**; preserve raw error bodies, capture headers; decide intentional deviation and document |
| multipart uploads | `request.files` first file; 64 KiB streamed write; JSON base64 alternative (`:1295-1357`) | medium | `axum::extract::Multipart` with body limit + field fallback; byte-for-byte response JSON |
| image encode parity | Pillow open/resize/LANCZOS/JPEG q85/PNG alpha/passthrough rules; decompression bomb threshold; 1.5 MB passthrough cutoff; **upscale bug** (`:433-460`) | very high | encoded bytes will differ from Pillow; compare decoded pixels (RMS) not bytes; replicate rules except fix upscale; explicit decisions for EXIF orientation (current code ignores it), CMYK→RGB, animated GIF (current flatten-on-resize) |
| Flask error/CORS semantics | OPTIONS 204 + echo; `/img` no CORS; JSON 404; 413 HTML no CORS; 405 HTML | medium | reproduce response shapes for status codes clients/tests rely on; fix 413 to JSON+CORS as an intentional improvement with a documented compatibility note |
| JSON shapes/tests | `{error:{message,type[,code]}}`, `{ok,path,url,id,size}`, `{ok,v}`, `{ok,token,auth}`, INFO_BODY fields | medium | contract doc + golden corpus (§7.5); serde structs with `deny_unknown_fields` only where safe |
| routing precedence & encoding | path > header > key > model > default; `strip_api_prefix`; percent-decoded Flask paths | high | table-driven tests + fuzz; decide `%2F` handling explicitly (reject encoded slashes like Werkzeug) |
| headers/UA/session | whitelist, privacy strips, UA tag rules, x-opencode-session only for opencode, session precedence | medium | port rule tables; UUIDv5/hex parity tests |
| redirects/proxies | `requests` follows redirects, `trust_env` proxies, gzip | high risk | explicit `ClientBuilder`: redirect policy (capture history, decide re-auth policy), `no_proxy` by default + opt-in env proxy, gzip/brotli features, timeouts `(connect,read)` |
| data URL/base64 | one-line base64, mime from Pillow/guess | low | same format; tests compare prefix+decoded bytes |
| path/permissions on disk | POSIX paths, 0600 files, umask reliance | low | `dirs` crate, explicit perms on Unix, no-op on Windows; atomic writes |

**Parity hazards to decide up front:**
- EXIF orientation: Pillow code here does **not** call `exif_transpose`; a Rust
  port that applies orientation by default would change prompts. Keep ignoring
  it (or make it a config flag).
- GIF animation: resize path currently flattens to one frame; decide "keep
  parity" vs "improve".
- JPEG encoder differences: Pillow vs `image` crate produce different bytes and
  slightly different quality; token counts unaffected but golden byte tests
  would fail. Compare dimensions/mime/decoded-pixel RMS.
- `json.dumps` vs `serde_json`: key order (use `preserve_order`), escaping,
  ensure_ascii (Python responses default to `\uXXXX` for non-ASCII; serde emits
  UTF-8) — parsed-JSON comparisons only, or match exactly where tests compare
  bodies.
- Flask's `MAX_CONTENT_LENGTH`/413, 405, OPTIONS behaviour; Werkzeug path
  decoding rules.
- `requests`-specific: header casing on wire, connection reuse, chunk sizes
  (not part of API contract; state in contract as unspecified).

### 7.5 Testing strategy

1. **Contract first** (`docs/contract/bridge-v2.9.md`): every route, method,
   status, header, JSON schema, error shapes, streaming semantics, CORS rules,
   env vars; mark unspecified/accidental behaviour.
2. **Golden corpus**: a `tools/record.py` script (new, dev-only) that starts the
   **current Python bridge** on an ephemeral port against a local mock upstream
   and a local fixture image server, sends ~60–100 requests (happy/error/SSRF/
   redirects/stream/multipart/token/forward) and stores
   `(request.json, response status/headers/body, upstream-seen request.json)`
   under `tests/corpus/`. No secrets, no external network.
3. **Dual-run harness** `tools/duel.py`: run Python and Rust with identical
   env/temp dirs/mock upstreams; replay the corpus against both; compare status,
   selected headers (ignore Date/Server/Content-Length if body-normalized),
   parsed JSON (with image data URLs compared by decoded-bytes hash), and the
   upstream-seen request body/headers. Normalize only documented differences.
4. Port the 4 hermetic suites 1:1 as Rust integration tests (`tests/`), then
   add the gaps (§8.3) as new tests that are first written against Python (red
   or expected-fail), then Rust.
5. Property/fuzz tests: route resolver, prefix stripper, media extractor,
   header whitelist, base64/size caps.
6. Load/soak: concurrent SSE streams, slow clients, many uploads, quota
   eviction under concurrency, file-descriptor limits.
7. CI: `cargo fmt/clippy -D warnings/test`, `cargo audit`, Python legacy tests,
   jsdom test, dual-run corpus (nightly/full), cache policy check.

### 7.6 Cross-platform and deployment

- Linux first (owner's box), macOS should work; Windows optional — avoid
  hardcoded `/`, use `dirs`, Unix-only perms behind `cfg(unix)`, SQLite bundled.
- Deployment: single binary + config file + data dir. systemd unit with
  `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=read-only` unless
  data dir under home, `ReadWritePaths=<data>`, `PrivateTmp=yes`,
  `Restart=on-failure`; logs to journald (tracing) plus optional file. Keep
  `umask 0077` semantics for secret files.
- Network: API listener `0.0.0.0:8081` behind a tunnel (ngrok/cloudflared/
  tailscale); admin listener `127.0.0.1:8082` only. No TLS in-process; document
  that the tunnel terminates TLS and should be the only public ingress. Public
  URL detection/validation (`IMAGE_PUBLIC_HOST`) with doctor warning.
- Upgrade path: replace binary, run `migrate-store --dry-run` then migrate,
  restart, verify `/healthz`, `/debug/config`, old `/img/<id>` links, dual-run
  parity report.
- Keep a one-command rollback (old binary + old data dir backup).

### 7.7 Phased incremental migration (effort/risk, one developer)

Effort assumes the owner's part-time hobby pace; ranges are person-weeks.

| phase | work | effort | risk | exit criteria |
|---|---|---|---|---|
| P0 | Python diagnostics quick win (§4.4 core: req id, headers, ring buffer, `/debug/last`, `/debug/config`, 401 raw capture, doctor slots) | 0.5–1 wk | low | owner can reproduce/diagnose the OpenCode 401; corpus logging exists |
| P1 | Contract + golden corpus + CI skeleton; fix/annotate docs drift | 0.5–1 wk | low | `docs/contract` reviewed; corpus replays green on Python |
| P2 | Rust skeleton: config, meta routes, CORS/preflight, routing/slots, header/session, upstream client, buffered+stream proxy, error passthrough; dual-run harness | 2–3 wk | **high** (SSE/header/redirect parity) | duel harness passes proxy/meta cases; can serve real chats manually |
| P3 | Rust intake parity: extraction, budget/dedupe, SSRF-aware fetch, image encode rules (fix upscale), caches; parallel fetches + deadline | 2–3 wk | high (encoder parity, GIF/alpha/EXIF decisions) | corpus intake cases + pixel-level comparisons pass |
| P4 | Rust store/auth: multipart/JSON upload, token/TOFU/binding, CAS + SQLite + migration, ETag/304, quota/GC | 1.5–2.5 wk | med-high (data migration) | old URLs resolve; dedupe stats correct; auth matrix tests pass |
| P5 | Rust diagnostics + control UI (embedded), doctor, store/cache screens | 1.5–2 wk | med | owner uses UI for a real 401 investigation |
| P6 | Multimodal: syntax, registry, caps, audio/file extraction, security, tests | 2–4 wk | med | capability matrix + fallback tests; feature-flagged per slot |
| P7 | Shadow/dual-run bake, cutover, decommission Python | 0.5–1 wk + 2–4 wk bake | med | parity report clean, rollback rehearsed, Python removed |

Total ≈ 9–15 dev-weeks plus bake time; the highest risks are P2/P3 parity and
P4 migration. Sequencing note: P0 can and should start now; P2/P3 can proceed in
parallel with P4 after the contract exists.

### 7.8 What to do first (concrete)

1. **Patch diagnostics into Python** (P0) and capture the next OpenCode 401 with
   raw upstream body/headers + request id. This may answer H1–H8 immediately
   and makes the rewrite testable.
2. Freeze the **contract + corpus** (P1), including intentional deviations
   (fix HTML mislabeling, fix upscale, single JSON 413, re-auth policy on
   redirects).
3. Record a **repro bundle** for the 401: exact JanitorAI settings (base URL
   path, model name, forward toggle), bridge log lines, `/debug/last` entry.
4. Fix the live shell tests or replace them with the corpus/duel harness.
5. Scaffold the Rust binary behind the dual-run harness rather than rewriting in
   place; keep the Python bridge serving until P7.

### 7.9 Control UI — placement, auth, screens

**Recommendation: same Rust service/binary, separate localhost-bound admin
listener** (e.g. `127.0.0.1:8082`), never the public API port, with embedded
static assets. It shares config/state/diagnostics without IPC; nothing extra to
deploy; the public tunnel stays API-only.

Auth model:
- Admin listener binds loopback by default; optional `ADMIN_BIND`/`ADMIN_TOKEN`
  for remote use over tailscale/SSH tunnel (documented, explicit).
- Owner token: `ZEN_ADMIN_TOKEN` env or generated + persisted 0600, constant-time
  compare; session cookie `HttpOnly; SameSite=Strict; Secure` (Secure only when
  behind TLS/loopback proxy; allow config); short idle timeout; logout.
- CSRF: double-submit token or `SameSite=Strict` + custom header check for
  mutations; no CORS on admin; `X-Frame-Options: DENY`, CSP for embedded UI.
- No admin credentials in URLs/logs; audit log of admin mutations.

Main screens:
1. **Overview** — health/version/uptime, requests/min, last error, store size
   and dedupe ratio, cache hit rates, provider status chips, "run doctor" button.
2. **Providers & routes** — slot table (base host/path, aliases, session header,
   key prefix, model prefixes, last success / last 401, request counts), route
   simulator (paste path/headers/body → which slot/suffix and why), forward-mode
   status, warnings (override shapes, OpenCode forward risk).
3. **Requests / Diagnostics** — live tail of the ring buffer: req id, time, path,
   slot/reason, model, status, duration, bytes, key fp; click → full exchange:
   upstream raw status/headers/body (redacted), redirect chain, session,
   intake summary, "what failed?" hints; filters `errors=1`, slot, status.
4. **Store / Images** — quota usage, blob/alias counts, dedupe savings, browse
   and preview images, delete/GC, orphan sidecars, migration status, export.
5. **Intake / Cache** — effective settings, per-request attach/skip log, LRU
   contents and byte usage, negative URL cache with "retry now", purge.
6. **Config / Env** — effective config with source (env/file/default), masked
   secrets, validation warnings, restart-required markers.
7. **Doctor** — run self-tests (config, each slot `/models`, store write/read,
   CORS preflight, SSE echo, image transform, auth matrix), show pass/fail with
   copyable JSON.
8. **Logs** — tail/download recent logs, log level switch.
9. (Later, separate) JanitorAI mapping/bulk-edit tooling — not part of the
   bridge UI.

Admin UI is embedded with `include_str!`/`rust-embed`; keep it dependency-free
(vanilla JS/TS build artifact or server-rendered templates) to preserve the
single-binary goal.

---

## 8. Test coverage matrix, gaps, and what runs cleanly today

### 8.1 What was run here (environment specifics)

Environment observed: Python 3.15.2 (`/usr/bin/python3`) has **no Flask**;
Flask 3.1.3 / requests 2.34.2 / Pillow 12.3.0 are available under
`~/.local/lib/python3.14/site-packages`. To run the suites read-only I used
`PYTHONPATH=$HOME/.local/lib/python3.14/site-packages python3 …` (a local
environment workaround, not a project feature; a normal `pip install -r
requirements.txt` environment should work). Node v22.23.1 with `jsdom` already
in `node_modules/` ran the render test directly.

| suite | command run | result | needs |
|---|---|---|---|
| `test_imgintake.py` | `PYTHONPATH=… python3 test_imgintake.py` | **PASS** — 6 cases + `CACHE_OK` (no-op, see §2.10) | Flask, requests; no network (fetcher monkeypatched) |
| `test_security.py` | `PYTHONPATH=… python3 test_security.py` | **PASS** — 63 `OK` checks, exit 0 | Flask, requests; DNS resolution for the SSRF allow case (`example.com`) |
| `test_bootstrap_unit.py` | `PYTHONPATH=… python3 test_bootstrap_unit.py` | **PASS** — 7 assertions + OK | Flask, requests; no network (mock upstream) |
| `test_render_smoke.js` | `node test_render_smoke.js` | **PASS** — 52 passed, 0 failed | Node + `jsdom` (present in `node_modules`) |
| `test_imghost.sh` | not run | **stale/likely fail** | needs live bridge; reads `${ZEN_DIR}/zen-images/.upload-token` (token moved to `ZEN_CONFIG_DIR`, and open store is default) |
| `test_json_upload.sh` | not run | **stale/likely fail** | same stale token path; GNU-only `base64 -w0` |
| `test_live_intake.sh` | not run | **live only, no assertions** | needs running bridge + outbound network; asserts nothing |
| `test_bootstrap.sh` | not run | **live only, stale expectations** (fake key binding no longer binds after the owner-key fix) | needs a tunnel; placeholder `NGROK` |

Hermeticity caveat **[V]**: importing the bridge installs the rotating file log
handler at `~/logs/zen-bridge.log` and reads/creates
`~/.zen-proxy-default-session` before the tests' temp dirs take effect. Running
the suites appends real lines to the owner's log (observed). Importing also
writes a `__pycache__/zen-cors-proxy.*.pyc` into the repo (gitignored). No CI
config exists; no pytest/unittest; suites are plain scripts with asserts.

### 8.2 Coverage matrix (✓ tested / ~ partial / ✗ untested)

| Area | imgintake | security | bootstrap | render | live shell |
|---|---|---|---|---|---|
| intake extraction (md/bare/malformed) | ✓ | — | — | — | — |
| role handling (system untouched) | ✓ | — | — | — | — |
| dedupe / 4-cap / reading order / newest mention | ✓ | — | — | — | — |
| last-N | ✗ | — | — | — | — |
| list-content (multimodal input) branch | ✗ | — | — | — | — |
| failed-fetch link retention / budget refund | ✗ | — | — | — | — |
| SSRF gate / private IP classification | — | ✓ | — | — | — |
| host allowlist bare-host check | — | ✓ | — | — | — |
| redirect validation / allowlist-on-redirect | ✗ | — | — | — | — |
| image encode / downscale / alpha / GIF / bomb | ✗ | — | — | — | — |
| LRU / negative cache / self-store loopback | ~ (`_localize_url` only) | — | — | — | — |
| upload multipart + JSON + token + size caps | ✗ | ✓ (oversize/token) | — | — | ~ stale |
| store serving / name regex / no-CORS / cache headers / quota | — | ✓ (C1,C3,quota) | — | — | ~ stale |
| owner TOFU / owner set / binding / XFF / TTL | — | ✓ | ✓ | — | ~ stale |
| forward mode validation / neutral headers / refusals | — | ✓ | — | — | — |
| route slots / key prefix / model self-route | — | ✓ | — | — | — |
| health/info/intake.js/404/405 | — | ~ (CORS only) | — | — | ✗ |
| streaming / SSE / MissingSessionID retry | ✗ | ✗ | ✗ (mock non-stream) | — | ✗ |
| upstream error passthrough / HTML rewrite / 401 | ✗ | ✗ | ✗ | — | ✗ |
| header forward matrix / redirects / proxies | ✗ | ~ (auth travels) | ✗ | — | ✗ |
| userscript renderer / drag-drop / edit mode | — | — | — | ✓ | — |
| userscript learn / verify / pin / heal | — | — | — | ✓ | — |
| userscript forward mode hooks | — | — | — | ✓ | — |
| userscript auto-bind / token bootstrap | — | — | — | ~ (token stored; no `X-Upload-Token` header assertion on upload) | — |
| userscript settings/password-manager hygiene | — | — | — | ✓ | — |
| upload error taxonomy / ngrok interstitial / 413 UX | — | — | — | ✗ | — |

### 8.3 Gaps (prioritized; add before/with the rewrite)

1. **Streaming parity**: no test that SSE chunks pass through unbuffered, that
   status/headers survive, that the MissingSessionID retry works in both modes,
   or that client disconnects are handled. Highest risk for P2.
2. **Upstream error semantics**: 401/403 body passthrough, HTML detection and
   (future) non-mislabeling, header preservation, redirect history. Directly
   relevant to the owner's problem.
3. **Header/session matrix**: whitelist, privacy strips, UA tag rules, session
   precedence (UUIDv5), key prefix routing, model self-routing, `X-Upstream`.
4. **Image encode**: downscale, alpha→PNG, GIF flattening, upscale bug, pixel
   bomb, Pillow-absent passthrough, non-image content-type.
5. **Fetch hardening**: redirect to private host, allowlist escape via redirect,
   cap enforcement, negative cache, single-flight, non-image MIME, DNS re-check.
6. **Upload correctness**: `"!!!"` currently returns 200 + 0-byte file (should be
   400) **[V]**; multipart path untested; 413 body/CORS untested; open-store
   default untested end-to-end.
7. **Intake list-content branch**, last-N semantics, budget-not-refunded,
   pre-existing image part counting.
8. **CORS/preflight/405/413/HEAD** exact response shapes.
9. **Live/deployment tests**: replace the stale shell scripts with corpus +
   dual-run; they currently give false confidence and would fail a stranger.
10. **Hermeticity**: tests should not write to `~/logs`/`~/.zen-proxy-default-session`
    (support `LOG_DIR`/`SESSION_FILE` test overrides, or lazy logging init).
11. **Userscript upload assertions**: assert `X-Upload-Token` is sent and the
    error taxonomy (401/404/413/ngrok) is surfaced; `testBridge` expectation of
    `/healthz.upstreams` is stale.
12. **No CI/pytest/coverage**, no lockfile committed for Python, no Node
    lockfile committed (`package-lock.json` gitignored).

### 8.4 Dead code, duplication, tech debt in the source

**Python (`zen-cors-proxy.py`):**
- Duplicate MIME table: `_IMG_MIME_BY_EXT` defined twice (`:233-235` and
  `:1360-1362`); second definition shadows the first at import (functionally
  identical, but a maintenance trap).
- `MissingSessionID` retry duplicated stream/buffered with different detection
  (`up.json()` vs substring on `up.text`) and different logging (`:1467-1476`
  vs `:1503-1513`).
- `_apply_attachments` string/list branches duplicate the fetch+log loop; the
  list branch fetches every URL **twice** (`:579-603`).
- Request body JSON is parsed up to 5× per request: `maybe_transform_body`
  (`:673`), `resolve_route` (`:1005`), `pick_session_id` (`:751`), `wants_stream`
  (`:1447`), and `looks_like_chat_request` inside `strip_api_prefix` for bare
  root posts (`:928`). After a rewrite the body can be multi-MB of base64 — this
  is real CPU.
- `_cache_get` uses string sentinels `"hit"/"negative"/"miss"` instead of an
  enum (`:404-414`).
- `_persist_image_bytes` docstring says returns `(name, total)` but returns
  `(name, mime, total)` (`:1253-1284`); callers ignore the mime.
- `root_models()` is a one-line delegate (`:1023-1026`).
- `_slot_base`'s `default.strip()` with empty defaults is awkward; custom-slot
  loop repeats the config dict (`:130-146`).
- `_strip_urls_from_text` double-escaped lookaround regex (`:540`) — bug.
- `_encode_image` can upscale (`:445-448`) — bug.
- `healthz` still leaks version and `/`/`/v1` leak upstream bases
  (`:887-894`) — residual from audit L1.
- Stale code comments/docs: `:211-212` says upload token is generated under
  `IMAGE_DIR` when unset (now config dir + open default); `:22-28` header
  docstring lists env defaults partially; `:69` says "never sent to other
  providers" for x-opencode-session (only the injected one).
- Same `Authorization` string fetched from `flask_req.headers` multiple times;
  minor.
- No `try/except` around the intake transform in the request path; an unexpected
  transform exception would surface as a 500 before the upstream call.

**Userscript (`janitorai-image-intake.user.js`):**
- `testBridge` reads `d.upstreams` from `/healthz`, which no longer returns it
  (`:1231` vs bridge `:914`) — stale status text.
- Manual bridge base with `/v1` path is not normalised/validated
  (`bridgeBase()` `:510-512`) — common misconfiguration (§4.2 D19).
- Userscript ↔ bridge URL extraction regexes are hand-duplicated
  (`:78-80` vs bridge `:326-332`) — drift risk.
- `@connect *` with a dynamic host; documented, but broad (audit US-5).
- Page-hook injection depends on inline-script CSP allowance; silent failure
  mode (§4.2 R21).
- Auto-bind observed key stays in memory only (good), but the "nonce" is
  readable from the injected script tag in principle; threat model is the page
  itself which already owns the key — acceptable, note only.

**Docs/scripts:**
- README version drift: intro v2.7 (`README.md:28`), env table UA 2.5
  (`:250`), healthz example 2.5 (`:210`) vs code 2.9; SESSION_FILE default
  mismatched (`:251` vs code `:56`); log path description approximate
  (`:268-270`); test section lists only some scripts.
- `start-zen-proxy.sh` assumes the project is deployed under `$HOME/Documents`
  and kills by process-name match (`:13-16`).
- `AUDIT-REPORT.md` line refs are against bridge 2.2 (1152 LOC) — historical,
  do not use for navigation.
- `.gitignore` ignores `package-lock.json` (audit recommended committing for
  `npm ci`) and `zephyr_send_images.user.js` (third-party 196 KB file in the
  working tree, ignored but present).

---

## 9. Open questions and uncertainty

1. **OpenCode 401 root cause** — cannot be verified without a live key/network.
   The §4.3 ranking is hypothesis; the diagnostics design is what settles it.
   The strongest code-level candidates are model self-routing (H1), wrong
   `UPSTREAM_URL` override (H2), forward-mode neutral relay (H3), and silent
   redirects (H4).
2. **Live SSE behaviour through Flask + tunnel** — code streams; end-to-end
   flush/buffering with ngrok/cloudflared/nginx is unverified **[?]**.
3. **JanitorAI frontend behaviour** — not in this repo. How it displays
   provider 401 bodies, whether it sends `stream:true` by default, how its
   proxy-config field and CSP evolve, and its DOM/API internals (needed for the
   future mapping/bulk-edit tool) are unknown **[?]**. The userscript's
   selectors (`[data-testid="virtuoso-item-list"]`, `.ql-editor`,
   `user.js:77-100,443-469`) are the only evidence and are fragile.
4. **Pillow version parity** — tests here used Pillow 12.3.0 (borrowed Python
   3.14 site-packages); the project only requires `>=10`. JPEG/PNG outputs can
   differ between Pillow versions, so golden byte comparisons are unsafe;
   compare decoded pixels/dimensions.
5. **`requests` defaults** — redirect/additional behaviour is stated from
   library semantics, not observed live (no network use for the proxy path in
   this exploration).
6. **Memory worst-case estimates** — 128 cached data URLs × up to ~16 MB is a
   reasoned upper bound; real prompts rarely hit it, but there is no byte cap.
7. **Production deployment layout** — README/start script assume `~/Documents`
   deployment; the owner's actual tunneled host layout (and whether the live
   copy matches this checkout) was not inspected (read-only).
8. **Rust encoder licensing/availability** — WebP encode crate choice and
   `image` crate codec coverage need confirmation at implementation time.

---

## Appendix A — environment / config reference

All read at import time; no validation beyond `int()` / `.lower()`.

| var | default | code | note |
|---|---|---|---|
| `PORT` | `8081` (or `argv[1]`) | `:53` | env wins over argv |
| `LOG_LEVEL` | `INFO` | `:58` | invalid values fall back to INFO via `getattr` |
| `PROXY_USER_AGENT` | `janitorai-bridge/<VERSION>` | `:54` | used as UA tag |
| `SESSION_FILE` | `~/.zen-proxy-default-session` | `:55-57` | README says `~/.config/zen-proxy/session` (stale) |
| `UPSTREAM_URL` | `https://opencode.ai/zen/go/v1` | `:87` | opencode slot override |
| `HEMMINGWAY_URL` | `https://hemmingway.io/v1` | `:102` | |
| `DEEPSEEK_URL` | `https://api.deepseek.com/v1` | `:111` | |
| `XIAOMI_URL` | `https://api.xiaomimimo.com/v1` | `:120` | |
| `CUSTOM1_URL`, `CUSTOM2_URL` | unset | `:133-146` | slot absent when unset |
| `IMAGE_INTAKE` | `1` | `:215` | `0/false/no` disables |
| `IMAGE_INTAKE_MAX_IMAGES` | `4` | `:218` | per request |
| `IMAGE_INTAKE_MAX_DIM` | `1568` | `:219` | 0 = never resize |
| `IMAGE_INTAKE_MAX_BYTES` | 12 MiB | `:220` | fetch + upload cap; drives MAX_CONTENT_LENGTH |
| `IMAGE_INTAKE_MAX_PIXELS` | 50,000,000 | `:347-348` | Pillow bomb guard (warning threshold) |
| `IMAGE_INTAKE_HOSTS` | empty = all | `:226-229` | comma list, bare hostnames |
| `IMAGE_INTAKE_CACHE` | `128` | `:230` | LRU entries |
| `IMAGE_INTAKE_LAST_N` | `0` (all) | `:231` | applies to eligible messages |
| `IMAGE_PUBLIC_HOST` | unset | `:243` | upload URL base + loopback shortcut |
| `IMAGE_UPLOAD_TOKEN` | unset = open | `:292-314` | `on` generates+enforces; value enforces |
| `IMAGE_DIR` | `~/Documents/zen-images` | `:241-242` | |
| `IMAGE_DIR_MAX_BYTES` | 2 GiB | `:248-249` | 0 = unlimited |
| `ZEN_CONFIG_DIR` | `~/.config/zen-proxy` | `:254-255` | token + owner pin |
| `USERSCRIPT_FILE` | `janitorai-image-intake.user.js` next to the script | `:258-260` | served at `/intake.user.js` |
| `OWNER_KEY_SHA256` | unset | `:1080` | comma-separated sha256 hex, unioned with TOFU pin |

Start-script/test-only: `ZEN_DIR` (`start-zen-proxy.sh:13`), `BASE`, `NGROK`,
`IMAGE_PUBLIC_HOST` placeholder (`:11`). `ZEN_PROXY` env is supported by
`test_imgintake.py:15` to point at an alternate server file.

## Appendix B — diagnostic schemas (concrete starting point)

`GET /debug/config` (owner-only, 200):

```json
{
  "version": "2.10", "uptime_s": 1234,
  "warnings": ["UPSTREAM_URL path does not end in /v1", "IMAGE_PUBLIC_HOST unset"],
  "slots": {
    "opencode": {"base": "https://opencode.ai/zen/go/v1",
                 "aliases": ["/zen/go", "/zen"], "session_header": true,
                 "key_prefix": null, "model_prefixes": [],
                 "last_success": {"req_id": "...", "ts": "..."},
                 "last_error": {"req_id": "...", "status": 401, "ts": "..."}},
    "custom1": null
  },
  "intake": {"enabled": true, "max_images": 4, "last_n": 0, "max_dim": 1568,
             "max_bytes": 12582912, "cache_entries": 12, "pil": true},
  "store": {"mode": "open", "dir_exists": true, "bytes": 123456,
            "max_bytes": 2147483648},
  "auth": {"token_configured": false, "owner_pin_present": true,
           "owner_fps": ["a1b2c3d4", "..."], "bound_ips": 2},
  "forward": {"seen_recently": false},
  "proxy_env": {"http_proxy": null, "https_proxy": null}
}
```

`GET /debug/last?n=20&errors=1` (owner-only): array of the §4.4.2 objects,
summaries only; `GET /debug/requests/<req_id>` returns the full entry.

`GET /debug/selftest` (owner-only): `{"ok": true, "checks": [{"name":
"store_write", "ok": true, "detail": "..."}], "req_id": "..."}`.

`GET /debug/last401`: `{"count": 1, "items": [{...same fields as the 401
diagnostic object...}]}`.

## Appendix C — evidence commands used (read-only)

```bash
# suites (environment workaround; see §8.1)
PYTHONPATH="$HOME/.local/lib/python3.14/site-packages" python3 test_imgintake.py    # ALL_OK
PYTHONPATH="$HOME/.local/lib/python3.14/site-packages" python3 test_security.py      # 63 OK, exit 0
PYTHONPATH="$HOME/.local/lib/python3.14/site-packages" python3 test_bootstrap_unit.py # OK
node test_render_smoke.js                                                           # 52 passed

# in-process probes (Flask test_client + importlib, temp IMAGE_DIR/ZEN_CONFIG_DIR):
#  - 413 response: HTML, no ACAO
#  - POST /img/upload {"data":"!!!"} -> 200, 0-byte file
#  - non-stream 401 passthrough; text/html 401 -> synthetic "invalid API path" JSON
#  - stream requested -> no Content-Length, chunked body via generator; 401 raw
#  - forward refusal 403 names reason, target not contacted
#  - intake fetch fires before 404 route resolution and before forward refusal
#  - budget not refunded: 4 planned urls, 3 fetch failures -> 1 image attached
#  - last-N applies to eligible messages only
#  - _encode_image: 3000x1000 -> 1568x523 JPEG; RGBA -> PNG; small passthrough;
#    1000x1000 >1.5 MB -> 1568x1568 JPEG (upscale bug); large GIF -> 1-frame PNG
#  - resolve_route("v1/chat/completions") vs "/v1/chat/completions"
#  - CORS preflight: /v1 echoes requested headers; /img grants nothing
```

No server was started, no tunnel/ngrok/curl to a live host was used, no
packages were installed, and no existing project file was modified.

## Appendix D — symbol index (bridge)

| symbol | lines | purpose |
|---|---|---|
| `VERSION`, `PORT`, `PROXY_UA`, `SESSION_FILE`, `LOG_LEVEL` | 52-58 | constants/config |
| `_slot_base` | 71-80 | base URL normalisation (`/v1` append) |
| `_OPencode_URL`, `UPSTREAMS`, custom loop, `DEFAULT_PROVIDER` | 87-147 | provider registry |
| logging setup | 149-167 | stdout + rotating file |
| `app`, `HOP_HEADERS`, `GENERIC_UA_SUBSTRINGS` | 169-183 | Flask app + header rules |
| image intake config | 215-235 | env + MIME table (first copy) |
| store config | 237-260 | dirs, public host, quota, config dir, userscript path |
| `serve_userscript` | 263-279 | `/intake.user.js` |
| `_load_or_create_upload_token` | 282-317 | token mode |
| `_localize_url`, `IMG_MARKDOWN_RE`, `IMG_BARE_RE` | 320-332 | loopback + extraction regexes |
| caches + PIL setup + fetch headers | 334-358 | LRU/negative cache, Pillow guard |
| `_host_allowed`, `_is_fetchable_public_url` | 361-401 | SSRF gates |
| `_cache_get`, `_note_failure`, `_cache_put` | 404-430 | cache API |
| `_encode_image` | 433-460 | resize/format |
| `fetch_image_data_url` | 463-514 | download + cache |
| `_extract_urls`, `_strip_urls_from_text`, `_message_text` | 517-554 | text utilities |
| `_apply_attachments` | 557-604 | per-message rewrite |
| `transform_chat_payload`, `maybe_transform_body` | 607-682 | intake entry points |
| `get_default_session`, `derive_session_from_auth`, `pick_session_id`, `bearer_token` | 685-781 | session/auth helpers |
| `_validated_forward_origin`, `build_upstream_headers` | 784-854 | forward validation + headers |
| `cors_headers`, `handle_preflight`, `json_resp` | 857-901 | CORS/JSON |
| `root`, `healthz`, `base_info` | 904-920 | meta routes |
| `looks_like_chat_request`, `strip_api_prefix`, `resolve_route`, `root_models` | 923-1026 | routing |
| `_client_ip`, `_is_private_ip` | 1029-1068 | client identity |
| owner pin block | 1080-1144 | TOFU owner keys |
| `remember_auth_ip`, `client_is_bound` | 1150-1183 | IP binding |
| `img_token` | 1186-1215 | token bootstrap |
| `_enforce_image_quota`, `_persist_image_bytes`, `_img_upload_response` | 1218-1292 | store write |
| `img_upload` | 1295-1357 | upload route |
| MIME table (duplicate), `_SAFE_IMAGE_NAME_RE`, `_static_headers`, `img_get` | 1360-1401 | store read |
| `proxy_passthrough` | 1404-1544 | the proxy |
| `__main__` | 1547-1556 | dev-server entry |
