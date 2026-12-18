> **2026 rewrite, now live.** The project is **JanitorAI Zen**: a composer-first browser layer
> (JanitorKit 2.0) plus a Rust companion service (`zen` 3.0) with a loopback control panel,
> multimodal intake, sha256 image dedupe and request diagnostics. The live tunnel runs the Rust
> companion; the Python bridge 2.11 remains in the repo as the reference and one-command rollback.
> Start at [`docs/PLAN.md`](docs/PLAN.md); the browser layer has its own
> [`browser/README.md`](browser/README.md), the Rust contract is
> [`docs/protocol/bridge-v3.md`](docs/protocol/bridge-v3.md), and the JanitorAI DOM/API maps live in
> [`docs/jai/`](docs/jai/DOM.md).

Hi! So i made this server + userscript to fix two problems!

First was that the JanitorAI proxy doesn't directly work with OpenCodeGO and https://hemmingway.io/ (their AI model), so at first i made it to fix those two.

Although i quickly realized that i wanted image upload to be functional in JanitorAI too, and managed to cook this up with Pi (GLM 5.3 Flash and DeepSeek Flash v4.1).
It works pretty well, so i decided to open source it!

Won't deny AI wrote this, i just wanted something working. And this isn't plug and play, since JanitorAI's back end is purely text only. The server handles
everything JanitorAI can't, while trying to work with nothing but a link from JanitorAI's side.

Basically you just need:

1 - A server (any laptop or old pc works, although this is mostly aimed at Linux and i am unsure about Windows since i don't have a Windows machine)

2 - Ngrok (free to sign up for, and their URL system is a good stand in for a permanent deployment)

After setting those two up (Clanker instructions below) it should work fine. Compatible with desktop and mobile.

(LLM written instructions underneath)

# JanitorAI Image Intake: real images to your own proxy

Send **real images** (OpenAI-style multimodal `image_url` parts) through
JanitorAI to whatever model your proxy routes to. Two pieces that work
together:

1. **`zen-cors-proxy.py`**: a dependency-light CORS bridge you run on your own
   box (v2.7). It
   - converts image links inside chat messages into **real multimodal image
     parts** before forwarding upstream (the core feature), and
   - runs a **self-hosted image store** (`POST /img/upload`, `GET /img/<id>`),
     so the attach button uploads to *your* server (no JanitorAI Media
     Library, no moderation pipeline, no 4-link ella limit).
2. **`janitorai-image-intake.user.js`**: a Tampermonkey companion (JanitorKit 2.0)
   that adds attach buttons, drag & drop, and in-chat rendering of image
   links. Pure UX: the bridge works without it.

## Rust companion (live deployment)

```bash
export PATH=$HOME/.cargo/bin:$PATH
cargo build --release --workspace          # -> target/release/zen (single binary)
cargo test --workspace                     # 143 tests
target/release/zen doctor --key-stdin      # config + per-slot {base}/models probe
target/release/zen check-config --json     # effective route map
target/release/zen serve                   # public :8081 + loopback control panel :8082
# control panel: http://127.0.0.1:8082/control   userscript: /intake.user.js
```

Environment variables are documented in [`docs/protocol/bridge-v3.md`](docs/protocol/bridge-v3.md)
and mirror the Python bridge. The Rust companion keeps the same wire contract; `tests/duel` replays
a golden corpus recorded from the Python bridge against both. `zen migrate-store --dry-run` verifies
(and reports duplicates in) an existing flat image store before a cutover; the store itself keeps
working with old `/img/<id>` links and now dedupes identical uploads by sha256.
Deployment and rollback scripts: [`deploy/server/`](deploy/server/README.md).

## Quick start (5 minutes)

```bash
git clone https://github.com/ArthurMurilo/janitorai-go-and-image-intake-fixer
cd janitorai-go-and-image-intake-fixer
python3 -m pip install -r requirements.txt      # flask, requests (+Pillow optional)

# Tell the bridge its public URL (the host you will tunnel):
cp start-zen-proxy.local.sh.example start-zen-proxy.local.sh
$EDITOR start-zen-proxy.local.sh                # export IMAGE_PUBLIC_HOST=https://<your-tunnel>

./start-zen-proxy.sh                            # starts on :8081, prints healthz
```

Expose port 8081 with any tunnel (`ngrok http 8081`, `cloudflared tunnel …`),
then:

1. In JanitorAI: set the **custom/proxy base URL** to `https://<your-tunnel>/v1`
   and paste your provider key. Send one message, and replies prove the bridge
   works.
2. Install the userscript: open `https://<your-tunnel>/intake.user.js` in the
   browser (Tampermonkey offers to install), or install
   `janitorai-image-intake.user.js` from this repo. It updates itself from
   GitHub once installed.
3. Open a chat → the attach button lives in the composer (the 1.x floating cluster is replaced in
   JanitorKit 2.0; it remains only as a fallback). Your first chat message teaches the script your bridge URL
   (verified and pinned from then on); your device then binds itself
   automatically from the page's own API traffic, so throwaway messages are
   never needed again. Attach away.

### Why the bridge learns itself

No manual configuration: the userscript watches JanitorAI's own outgoing chat
request for the proxy host and accepts the evidence only when it is signed
with a per-page nonce. A candidate URL must then pass two more checks before
it is adopted:

1. the host looks like **your** tunnel or LAN (ngrok, tailscale `ts.net`, a
   private IP; a random ngrok or an unrelated API is rejected on sight), and
2. it **proves it is the bridge** by answering `/healthz` with the bridge
   shape, for example `{"ok": true, "v": "2.5"}`.

Once a good URL is learned it is **pinned**: nothing can silently repoint it
again, not a page script, not another ngrok, not localStorage. On every boot
the learned URL is re-checked, and one that answers like something else (the
"learned the wrong server" case) is forgotten automatically so learning can
start over. You can also forget it yourself from the Zen sheet (Forget bridge), or save a URL by
hand there when auto-learn cannot run (Advanced recovery field).

There is **no token to fetch on the default open store**: `/img/token`
reports `auth: disabled`, the ⚙ sheet says "open store (no token needed)",
and uploads just work. If you opt into token mode (below), `/img/token`
answers when your device shows the pinned owner key (the page already sends
it on every API call, and the script probes with it silently) or when the
device chatted recently, and rotating the token is just
`rm ~/.config/zen-proxy/upload-token` + restart.

### Use any API: forward mode

Point JanitorAI at whatever API you like (Xiaomi's `api.xiaomimimo.com`,
anything else) and tick **Route other APIs through my bridge** in the ⚙
sheet. Then:

- JanitorAI keeps its own proxy URL exactly as you set it (no swapping to
  ngrok, no losing your model list),
- the extension quietly reroutes those calls through your bridge, tagging the
  original origin, and
- the bridge relays them there, so you still get image intake, self hosting
  and the 4 image cap for **any** provider.

Forwarding needs **no key ceremony at all**: the relay uses exactly the API
key you gave JanitorAI, and the only requirement on the target is that it is
an https origin speaking the OpenAI compatible API. A refused forward answers
with a clear 403 naming the reason (instead of falling through to some
default upstream), and the toggle off means everything goes direct again.

> **CSP reality check:** JanitorAI's Content-Security-Policy only allows the
> origin configured as its proxy URL, so the page level reroute is blocked
> (`connect-src` violation, surfaced as a generic `NetworkError`) whenever
> the bridge URL is not itself in that policy. The CSP-proof way to use
> another API is the pattern below: point JanitorAI at the bridge and let
> the bridge point at the API, or better, use a **route slot** (see Routes
above): no in-page reroute exists to be blocked in the first place.

### Use any API, the CSP-proof way

Keep JanitorAI's proxy URL on your bridge (the one origin its CSP allows)
and repoint the bridge itself:

```bash
# ~/Documents/start-zen-proxy.local.sh (gitignored)
export UPSTREAM_URL="https://api.xiaomimimo.com/v1"   # any OpenAI compatible API
bash ~/Documents/start-zen-proxy.sh
```

`UPSTREAM_URL` replaces the default (OpenCode) slot, which is also the
fallback route: no key prefix matches provider keys, so any key lands there,
`/v1/models` and chat both relay to the new base, OpenCode's
`x-opencode-session` header switches off automatically for non-opencode
bases, and image intake keeps working because the chat still passes through
the bridge. Delete the line to revert.

## Routes: one tunnel, every API (why paths exist)

JanitorAI allows exactly one proxy origin per configuration (its
Content-Security-Policy lists that origin and only that one), so rerouting
requests inside the page can only ever go where the CSP allows. That is why
the bridge answers with **path slots**: one tunnel URL, one path per API.
You switch APIs by editing only the path in JanitorAI's proxy URL; the
server never changes, no restart happens, and no in-page reroute is needed
at all.

| slot | proxy URL path | API | env override (default) |
|---|---|---|---|
| opencode (default for a bare `/v1`) | `/v1` | OpenCode GO | `UPSTREAM_URL` (`https://opencode.ai/zen/go/v1`) |
| hemmingway | `/hemmingway/v1` (or `/hw/v1`) | Hemmingway | `HEMMINGWAY_URL` (`https://hemmingway.io/v1`) |
| deepseek | `/deepseek/v1` (or `/ds/v1`) | DeepSeek | `DEEPSEEK_URL` (`https://api.deepseek.com/v1`) |
| xiaomi | `/xiaomi/v1` (or `/mimo/v1`) | Xiaomi MiMo | `XIAOMI_URL` (`https://api.xiaomimimo.com/v1`) |
| subq | `/subq/v1` (or `/sq/v1`) | SubQ Savant | `SUBQ_URL` (`https://api.subq.ai/v1`) |
| inferx | `/inferx/v1` (or `/ix/v1`) | InferX (OpenAI-compatible, vLLM) | `INFERX_URL` (`https://model.inferx.net/endpoints/v1`; copy your tenant URL from the InferX Console) |
| custom 1 | `/custom1/v1` (or `/c1/v1`) | any OpenAI compatible API | `CUSTOM1_URL` (slot absent until set) |
| custom 2 | `/custom2/v1` (or `/c2/v1`) | any OpenAI compatible API | `CUSTOM2_URL` (slot absent until set) |

Example: set JanitorAI's Proxy URL to `https://<your-tunnel>/xiaomi/v1` and
paste your Xiaomi key in that same configuration. Appending
`/chat/completions` works too; the slot understands the full path, and even
a bare slot root maps to the completions endpoint.

**Keys stay in JanitorAI.** The bridge stores no API keys: whichever
`Authorization` header the active JanitorAI configuration sends is forwarded
untouched to whichever slot the path selected. Endpoint selected there means
that key is the right key, per config, nothing to copy anywhere.

**Model names self-route only if you opt in:** with `ZEN_MODEL_ROUTING=1` on a
generic `/v1` URL, `deepseek-*`, `mimo-*` / `xiaomi-*`, `hemmingway-*` and
`subq-*` model names find their own slot automatically. It is **off by default**
because an OpenCode-hosted `mimo-*` request must not be sent to Xiaomi with the
OpenCode key (the 2026-12-02 401 regression). Prefer the path slots above.

**Provider quirks are patched at the bridge, per slot.** SubQ rejects
non-`1` temperature, `logprobs`/`logit_bias`/legacy `functions`, `audio`,
remote image URLs and non-PDF file parts; the bridge forces temperature `1`,
drops those parameters, keeps inline images, and turns a disabled-reasoning
request into `reasoning_effort: "low"` (SubQ can never turn reasoning off).
InferX serves vLLM-backed endpoints: the bridge downgrades the `developer` role
to `system`, sends `max_tokens` instead of `max_completion_tokens`, and maps
thinking requests to `chat_template_kwargs.thinking.enabled` for DeepSeek/GLM
models. Applied rewrites are visible in `X-Zen-Compat` and `/debug/*`.

**Custom slots:** add `export CUSTOM1_URL="https://any.openai.compat/v1"`
to `start-zen-proxy.local.sh` and restart. Unset slots answer an honest 404
instead of silently pretending to be someone else.

## How sending works

Any `![alt](url)` or bare image URL (`.png/.jpg/.webp/.gif`) in a `user` or
`assistant` message is fetched by the bridge, downscaled/base64-encoded, and
rewritten into `[{"type":"text"},{"type":"image_url"}]` (OpenAI vision format)
before the payload reaches the provider.

- **Self-hosted links (default)**: 📎 uploads to your server and pastes
  `![name](https://<tunnel>/img/<id>.<ext>)`. The bridge re-reads its own store
  over `127.0.0.1`, so tunnel/CDN quirks never affect attachment.
- **ella links** (`ella.janitorai.com/...`) work through the bridge as before.
- **External links** (catbox, wallpapers.com, …) work too; the userscript also
  renders them inline in chat.
- **System messages are never touched**: character cards and lorebooks stay
  plain text.

### Multimodal links (opt-in)

When the bridge has `MEDIA_AUDIO=1` / `MEDIA_FILES=1`, links in this form are converted the same
way images are (fetched, base64, stripped from the text only when a part was built):

```
[audio](https://host/voice.wav)        → input_audio part (wav or mp3; no transcoding)
[audio:name](https://host/voice.ogg)   → same, name for logs
[file:report.pdf](https://host/r.pdf)  → file part (data URL) for providers that accept it
[file:notes.md](https://host/notes.md) → extracted text block (txt/md/csv/json)
```

Unsupported formats, oversized media and failed fetches stay as visible markdown links, and
`/capabilities` tells the userscript which kinds to offer. Audio is only meaningful on
audio-capable models (Xiaomi MiMo V2.6 family, OpenAI audio models); file parts are rare in
OpenAI-compatible chat APIs, so the text fallback is the practical default.

### The 4-image cap

Providers reject prompts with more than 4 image parts. So the bridge attaches
at most `IMAGE_INTAKE_MAX_IMAGES` (default 4) per request, **dedupes URLs**
across the whole history (the same image attaches once, at its newest mention),
and keeps the extras as plain text links. Links whose fetch failed are **not**
stripped, so a dead URL stays visible in the message.

## Endpoints

| route | auth | purpose |
|---|---|---|
| `POST /img/upload` | open by default (token optional) | multipart `file` **or** JSON `{name, data:<base64>}` → `{ok,path,url,id,size}` |
| `GET /img/<id>.<ext>` | public | serves a stored image (immutable cache, no CORS) |
| `GET /img/token` | owner-only (token mode) | hands over the upload token, or reports `auth: disabled` on an open store |
| `GET /intake.user.js` | public | serves the userscript for one-tap install |
| `POST /v1/chat/completions` | your provider key | the proxied API JanitorAI talks to |
| `GET /healthz` | public | `{"ok":true,"v":"2.5"}` |

### Who counts as "the owner" (token mode only)

Everything below applies only when you opt into the token system with
`IMAGE_UPLOAD_TOKEN=on` (or a fixed value). The default open store has
nothing to gate. When enabled, `/img/token` answers only when the caller is
provably one of your devices:

- a **direct LAN/loopback hit** (private peer, no proxy headers), or
- an IP that **recently completed an authenticated chat** through the tunnel
  (upstream answered `<400`), within a 12h TTL, and only when the key used is
  the **owner key** pinned on first success (`OWNER_KEY_SHA256` overrides;
  `~/.config/zen-proxy/owner-key.sha256` is the pin), or
- a request that simply **shows the owner key** in `Authorization`: it binds
  the caller and returns the token with **nothing forwarded upstream**, so no
  chat is sent, no model call is made and no tokens are spent. The userscript
  does this for you from the page's own API traffic.

Only the very first pin needs one real chat message: trust on first use
happens exclusively on a successful chat, so an unknown key can never
bootstrap itself. The same applies when you change the key you use in
JanitorAI: delete `~/.config/zen-proxy/owner-key.sha256` (or set
`OWNER_KEY_SHA256`) and send one message with the new key.

Fake keys never bind. `X-Forwarded-For` is trusted only from the loopback
tunnel peer, and only its last (edge-appended) hop. Devices behind one NAT
share a binding; a phone on mobile data binds itself automatically as soon
as its browser shows your key.

## Bridge env knobs

| var | default | meaning |
|---|---|---|
| `PORT` | `8081` (or `argv[1]`) | listen port |
| `LOG_LEVEL` | `INFO` | logging verbosity |
| `UPSTREAM_URL` / `HEMMINGWAY_URL` | built-in | override the opencode / hemmingway slot bases |
| `DEEPSEEK_URL` | `https://api.deepseek.com/v1` | deepseek slot base |
| `XIAOMI_URL` | `https://api.xiaomimimo.com/v1` | xiaomi slot base |
| `SUBQ_URL` | `https://api.subq.ai/v1` | SubQ slot base |
| `INFERX_URL` | `https://model.inferx.net/endpoints/v1` | InferX slot base (tenant-scoped URL from the Console) |
| `CUSTOM1_URL` / `CUSTOM2_URL` | *(unset = no slot)* | any OpenAI compatible endpoint for `/custom1`, `/custom2` |
| `PROXY_USER_AGENT` | `janitorai-bridge/<version>` | UA sent upstream (tagged, not spoofed) |
| `SESSION_FILE` | `~/.config/zen-proxy/session` | persisted session id |
| `IMAGE_INTAKE` | `1` | master switch |
| `IMAGE_INTAKE_MAX_IMAGES` | `4` | max images per request |
| `IMAGE_INTAKE_LAST_N` | `0` | attach only in the last N messages (0 = all) |
| `IMAGE_INTAKE_MAX_DIM` | `1568` | downscale longest side, 0 = off |
| `IMAGE_INTAKE_MAX_BYTES` | `12 MiB` | per-image byte cap (also the upload ceiling) |
| `IMAGE_INTAKE_MAX_PIXELS` | `50000000` | Pillow decompression-bomb guard |
| `IMAGE_INTAKE_HOSTS` | *(all public)* | optional host allowlist for intake |
| `MEDIA_AUDIO` | *(off)* | enable `[audio](url)` wav/mp3 → `input_audio` parts (per-model support!) |
| `MEDIA_FILES` | *(off)* | enable `[file](url)` PDF → `file` part, txt/md/csv/json → extracted text |
| `MEDIA_MAX_AUDIO` | `1` | audio parts per request |
| `MEDIA_MAX_FILES` | `2` | file/txt parts per request |
| `MEDIA_TEXT_MAX_CHARS` | `50000` | character cap for extracted text files |
| `IMAGE_INTAKE_CACHE` | `128` | LRU entries of fetched images |
| `ZEN_STREAM_IDLE_TIMEOUT` | `300` | streamed-response idle budget in seconds (upstream silence before the bridge closes the stream) |
| `IMAGE_PUBLIC_HOST` | *(unset)* | public base used in upload URLs; set it, or links come back relative |
| `IMAGE_UPLOAD_TOKEN` | *(unset = open)* | unset/`off`: open store, no token (default); `on`: generate one and enforce; any other value: enforce that value |
| `IMAGE_DIR` | `~/Documents/zen-images` | image storage |
| `IMAGE_DIR_MAX_BYTES` | `2 GiB` | store quota; oldest files are evicted past it (0 = unlimited) |
| `ZEN_CONFIG_DIR` | `~/.config/zen-proxy` | token + owner-key pin (kept out of `IMAGE_DIR` on purpose) |
| `USERSCRIPT_FILE` | `./janitorai-image-intake.user.js` | file served at `/intake.user.js` |
| `OWNER_KEY_SHA256` | *(unset)* | comma-separated owner key hashes; skips trust-on-first-use |

Restart: `./start-zen-proxy.sh` (kills the old instance first). Logs go to
`$ZEN_DIR/zen-proxy.log` and `~/.local/state`-style rotator path
`zen-bridge.log`: look for `[imghost]` / `[imgintake]` lines.

## Userscript

- **Composer-first**: the paperclip (attach) and Zen buttons live inside the chat composer's
  control row — no floating cluster. A floating fallback appears only if the composer cannot be
  found (site change), and it is reported in diagnostics.
- **Attachment chips** above the input show per-file upload state, remove and retry; the markdown
  the bridge reads is the source of truth.
- **Drag & drop / paste**: drop files or an image link anywhere in a chat, or paste an image from
  the clipboard; insertion respects the caret, including the in-place message editor.
- **Inline attachment tray**: image links render with a lightbox, audio links render as playable
  cards, file links as cards; dead links fall back to normal links. Inline reference icons keep the
  link words. Chats only.
- **Model-editor route harness**: inside Settings → API settings → proxy configuration, a "Zen
  route" card previews which bridge slot the URL + model would use (and why), plus an explicit
  tiny test request through the bridge with the key in the form (never stored or logged).
- **Zen sheet** (sparkle button): bridge status/version, manual bridge URL save/verify, store mode,
  attachment kinds, re-learn, capability refresh, redacted diagnostics, privacy-safe page-map
  capture.
- Mobile-safe: 44px targets where it matters, safe-area insets, bottom sheet; light/dark follows the
  site's CSS variables.

## Security notes

This bridge holds your provider key and stores images, so it is deliberately
paranoid (see [`AUDIT-REPORT.md`](AUDIT-REPORT.md) for the full audit and the
fixes that followed it):

- **Open by default, on purpose**: the store is public read and public
  write because it holds casual images, and abuse is bounded by a quota
  (`IMAGE_DIR_MAX_BYTES`, 2 GiB default) with oldest-first eviction on every
  upload. Set `IMAGE_UPLOAD_TOKEN=on` to swap in the full token, binding and
  owner-key system if you want the extra lock.
- `/img/<name>` serves **only** files the bridge itself created (strict name
  pattern), so `/img/.upload-token` (a real past exposure) is impossible now.
- Secrets live in `ZEN_CONFIG_DIR`, never in the publicly served image dir.
- `/img/*` sends **no CORS headers**: a random website cannot read the token
  endpoint out of your browser.
- In token mode, binding requires the owner's key (TOFU-pinned), so having
  *any* valid JanitorAI key is not enough to collect your upload token.
- Intake fetches are SSRF-gated: loopback, link-local (cloud metadata), and
  private ranges are refused, redirects are re-validated hop by hop, and the
  optional `IMAGE_INTAKE_HOSTS` allowlist matches bare hostnames.
- The userscript's bridge-learning events are **nonce-signed**, so a page
  script cannot repoint uploads (and your token) at a host it controls;
  localStorage learning is anchored to config-looking keys and https only.
- Preview fetches use `anonymous: true` (no cookies), enforce an `image/*`
  content type, a 20 MB cap, and never touch private-network hosts.
- The settings fields are invisible to password managers (no `type=password`,
  no credential-looking form), so browsers never offer to save your bridge URL
  and token as a janitorai.com login.
- Auto-learn only trusts nonce-signed events, tunnel/LAN hostnames, and a
  passing `/healthz` probe; a learned URL is pinned so nothing can repoint it.
- `@connect *` is required because the bridge host is user-specific; the only
  privileged calls are the health/token/upload calls to the bridge you learned.

## Caveats

- Vision happens **at the model**: the routed model must accept OpenAI
  `image_url` parts.
- Images ride in every request for as long as they stay in history, so tune
  `IMAGE_INTAKE_MAX_IMAGES` / `IMAGE_INTAKE_LAST_N` to control tokens.
- The chat renderer is cosmetic: if JanitorAI changes its DOM, previews may
  stop, though attachments (the bridge) are unaffected.

## Tests

```bash
python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
.venv/bin/python test_imgintake.py      # intake transform: dedupe, cap-4, localization
.venv/bin/python test_security.py       # one check per audit finding (C1…M4)
.venv/bin/python test_bootstrap_unit.py # token gate: bind, forgery, TTL, owner key
.venv/bin/python test_routing.py        # 2.10 routing + diagnostics (the 401 regression)
npm i && npm run test:render            # 1.x userscript renderer/drag-drop (jsdom)
cd browser && npm install && npm test && npm run build   # JanitorKit 2.0 + mock page

# live checks (need a running bridge; BASE/ZEN_DIR override the defaults)
./test_imghost.sh   ./test_json_upload.sh   ./test_live_intake.sh   ./test_bootstrap.sh
```

All Python suites are hermetic (they use temp dirs, not your real config) and
the live shell tests take `BASE=`/`ZEN_DIR=` overrides, so nothing is hardcoded
to a specific machine.

## License

MIT, see [LICENSE](LICENSE).
