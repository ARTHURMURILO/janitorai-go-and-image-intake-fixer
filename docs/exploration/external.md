# External landscape: JanitorAI, providers, hands channels, Rust

Research snapshot: **2026-12-02**. Public sources only; no account was used, no authenticated
page or private API was called. Nothing in the repo was modified except this doc.

Confidence tags used inline:

- **[confirmed]** seen in a primary source (official docs, the site's own HTTP response) or in a
  public repo.
- **[inferred]** reasoned from several secondary sources, from absence of evidence, or from how
  this repo already behaves (tests + `CHANGELOG.md`).
- **[owner]** consistent with this repo's observed production behaviour (the userscript and
  bridge code) but not independently verifiable without logging in.

---

## 1. JanitorAI platform facts

### 1.1 What it is today

JanitorAI Inc. runs `janitorai.com`: 18+-only character roleplay chat, free by default on its
own model (JLLM), with a paid `janitor+` tier and optional bring-your-own OpenAI-compatible
proxy. Mobile apps exist (public beta Feb 2026). **[confirmed]** [[site]](https://janitorai.com/)
[[help: subscription FAQ]](https://help.janitorai.com/en/article/faq-subscription-janitorai-1o8ccf2/)
[[news]](https://janitorai.com/news/announcements). The platform is **text-only in chat**:
there is no native image/voice input to the model and no generation; the official June 2026
announcement calls voice and images *future plans*. **[confirmed via community mirror of the
official announcement]** [[janitorai.best]](https://janitorai.best/en/)
[[features]](https://janitorai.best/en/features/). `janitor+` costs $12.99/mo, 5x context
**[confirmed]** [[help: subscription FAQ]](https://help.janitorai.com/en/article/faq-subscription-janitorai-1o8ccf2/)
[[janitorai.best]](https://janitorai.best/en/);
`janitor+ Router` (31 Jul 2026) is the first-party, subscriber-only way to use third-party
models without your own key **[confirmed]** [[help: Router]](https://help.janitorai.com/en/article/janitor-router-1dyrzul/).

### 1.2 Frontend stack and chat-page structure

- **Cloudflare is in front.** Browser-like HTTP clients get the real page (HTTP 200);
  `web_fetch`-style clients get the "Security Verification" interstitial (HTTP 403). Response
  headers on the anonymous homepage include `server: cloudflare`, `cf-ray`, `cf-cache-status`,
  `vary: Cookie, Authorization, …` and a full CSP. The ToS also names Cloudflare as a
  third-party security provider. **[confirmed]** [[janitorai.com]](https://janitorai.com/)
  [[ToS §16]](https://hub.transparency.berkmancenter.org/policy_index/Janitor%20AI/Terms%20of%20Service?date=10%2f17%2f2026).
- **React SPA, not Next.js (as served to anonymous users).** The HTML contains React
  `data-suspense-id="…"` hydration markers and a single Vite-style hashed module bundle from
  `frontend-production-assets.b-cdn.net/index-*.js`; no `_next/…`, `__NEXT_DATA__` or
  `self.__next_f` markers appear. Separately, the anonymous CSP lists
  `https://mcmzxtzommpnxkynddbo.supabase.co` and `wss://jani.com` / `wss://mobile.jani.com`,
  i.e. a Supabase backend and a dedicated WebSocket host. Stack aggregators claim
  Next.js/React/Supabase/Vercel, but the Next.js part is **unconfirmed and contradicted by the
  served HTML**; treat "React SPA + Supabase + Cloudflare + a CDN-hosted bundle" as the working
  model. **[confirmed observation]** [[janitorai.com]](https://janitorai.com/); **[aggregator
  claims]** [[w3techs]](https://w3techs.com/sites/info/janitorai.com)
  [[runsonwhat]](https://www.runsonwhat.com/company/janitorai.com).
- **Login:** five methods — Google, Apple, X.com, Discord, email+password — plus a Cloudflare
  **Turnstile** widget (`challenges.cloudflare.com`, site key `turnstile_owmrz_180` in the
  anonymous login HTML). **[confirmed]** [[login page]](https://janitorai.com/login);
  18+ gate **[confirmed]** [[ToS §2]](https://hub.transparency.berkmancenter.org/policy_index/Janitor%20AI/Terms%20of%20Service?date=10%2f17%2f2026).
- **Chat page (owner-observed, community-corroborated):** route `/chats/<id>`; the message list
  is a **react-virtuoso** virtualized list with `[data-testid="virtuoso-item-list"] >
  div[data-index]`; the input/editor is Quill (`.ql-editor`) plus `textarea[placeholder]` /
  `contenteditable`; CSS-module class prefixes such as `_messagesMain_`, `_messageBody_` and
  `_botChoicesContainer_` appear. `data-testid` can disappear in updates; a community script
  keeps a fallback path for exactly that. **[owner]** [[this repo's userscript, lines
  ~78/438](https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/blob/main/janitorai-image-intake.user.js)];
  **[community]** [[JanitorV5 script](https://greasyfork.org/sv/scripts/576844-janitorv5/code?version=1850809)]
  (Cloudflare may challenge bots; it is indexed and public).
- **Chat transport:** the page POSTs an OpenAI-style chat-completions body (messages array,
  streaming) to whichever proxy origin is configured; the bridge then rewrites image links into
  `image_url` parts and relays. Text streaming is an official toggle, i.e. SSE-style streaming
  exists end-to-end. **[owner + inferred from bridge behaviour]** [[README](../../README.md)]
  [[help: text streaming]](https://help.janitorai.com/en/article/faq-text-streaming-5ux0hd/);
  not publicly documented by JanitorAI.
- JanitorAI renders **only its own media CDN image links** inside messages; other image links
  stay plain anchors so the userscript's renderer has a job. **[owner]** [[userscript header
  comment](https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/blob/main/janitorai-image-intake.user.js)].

### 1.3 The "proxy" / custom OpenAI-compatible model feature

- Documented in the help center: in a chat, gear → **API Settings → Add Configuration**, filling
  *Config Name*, *Model Name*, *Proxy URL*, *API Key*, then Test/activate. The official example
  points Proxy URL at an OpenRouter chat-completions endpoint. **[confirmed]**
  [[help: TL;DR proxy quickstart]](https://help.janitorai.com/en/article/tldr-quickstart-proxy-instructions-1x0fptu/).
- Proxy **profiles** (multiple saved configurations) arrived ~Jul 2025 and "copy proxy configs"
  in Oct 2025; the proxy URL is a single origin/endpoint per active config. **[confirmed]**
  [[community OpenRouter tutorial]](https://janitorai.com/characters/95dc37e1-f050-4bb8-ba2b-d198b154eaa1_character-open-router-tutorial)
  [[official news]](https://janitorai.com/news/announcements).
- JanitorAI's CSP ties the page to the configured proxy origin: only that origin is allowed by
  `connect-src`, so in-page rerouting of chat calls to another host is blocked at the browser.
  This repo already encodes the workaround (point JanitorAI at the bridge; let the bridge point
  at the provider; use path "route slots"). **[owner]** [[README](../../README.md)]
  [[CHANGELOG](../../CHANGELOG.md)].

### 1.4 Do chat messages support images natively today?

**No.** There is no model-side image input and no file upload in chat. What exists:

- **Media Library** (profile menu) with a moderation pipeline; accepted links look like
  `https://ella.janitorai.com/media-approved/<id>.webp`. Putting `![alt](that-url)` in a message
  *renders* the image in the transcript for humans, but it is still only text in the payload.
  Chat uploads are blocked/erratic (community reporting attributes it to card-network KYC
  pressure; June 2026). **[community]** [[image-in-chat guide]](https://janitorai.com/characters/edffaa50-642a-45ab-858a-187cb7d0cd80_character-pm-bot-creation-template)
  [[another public guide]](https://janitorai.com/es/characters/ea5a00e9-0746-47b5-8795-2baed8ca052b_character-cool-feature-i-found)
  [[blocked uploads report]](https://www.roborhythms.com/janitor-ai-no-image-uploads/).
- **Media/generation:** image generation is not part of chat; official 24 Jun 2026 announcement
  lists voice and images as plans. **[community mirror of official announcement]**
  [[janitorai.best]](https://janitorai.best/en/).
- Image hosts visible in JanitorAI's CSP: `ella.janitorai.com`, `pics.janitorai.com`,
  `janitorsunite.b-cdn.net`, `kim.janitorai.com`, and an R2 bucket. **[confirmed]**
  [[janitorai.com]](https://janitorai.com/). The "4 ella links" cap this repo mentions is an
  observed Media-Library/message limit, not documented **[owner]** [[README](../../README.md)].

**Implication for the rewrite:** the bridge is not working around a provider quirk, it is the
only way multimodal input happens. JanitorAI will keep reducing every attachment to a URL in a
text field; the rewrite should treat "URL that the bridge can dereference and prove" as the
wire format and keep the local image store as the source of truth.

### 1.5 Is there an official API for users/creators?

**No public/creator API was found.** The help center has no developer/API category; the ToS
license prohibits reverse engineering and unofficial clients but *explicitly* exempts
"configuring an API proxy in your settings", which is the one sanctioned integration surface.
`janitor+ Router` is the official model-access product, not an API. **[confirmed]**
[[help center]](https://help.janitorai.com/en/)
[[ToS §4 and §6]](https://hub.transparency.berkmancenter.org/policy_index/Janitor%20AI/Terms%20of%20Service?date=10%2f17%2f2026);
absence of docs **[inferred]**.

The one official extension point worth knowing: **Scripts** — a sandboxed per-character JS
framework (triggers/events/lorebooks) with help-docs and community script templates. It runs
inside JanitorAI's character pipeline, not in the DOM and not with arbitrary page access, but it
is the sanctioned "logic in a character" mechanism. **[confirmed]**
[[help: Scripts]](https://help.janitorai.com/en/category/scripts-1qzakwc/).

### 1.6 Rate limits, auth, login, Cloudflare

- **No published rate limits** for proxy configs; the proxy's limits are the provider's. JLLM
  context is ~8–9k tokens (Janitor+ 5x); the help article titled *Rate Limit/Network Error* is
  proxy troubleshooting, not platform quotas. **[confirmed]**
  [[tokens help]](https://help.janitorai.com/en/article/tokens-your-ais-memory-budget-brmwx3/)
  [[rate-limit help]](https://help.janitorai.com/en/article/error-rate-limitnetwork-error-49600v/).
- **Cloudflare is also the login/anti-bot layer**, not just CDN: Turnstile on sign-in,
  "Access Restricted" community reports, and the `cf_clearance` cookie are all consistent. Any
  planned automation that needs to be logged in inherits this. **[confirmed for Cloudflare +
  Turnstile]** [[login]](https://janitorai.com/login); "Access Restricted" is a community
  observation **[inferred]** [[roborhythms]](https://www.roborhythms.com/janitor-ai-account-restricted/).
- The anonymous CSP's `connect-src` has no localhost entry and no wildcard; it does include a
  few first-party/partner endpoints (e.g. `wss://janitorai.com`, `https://api.openai.com/v1/chat/completions`,
  `https://openrouter.ai/api/v1/models`). Header varies on Cookie, so the **logged-in CSP with a
  custom proxy origin is likely augmented** — this repo observes exactly that — but it could not
  be captured here without logging in. **[confirmed header, owner-reported variant]**
  [[janitorai.com]](https://janitorai.com/).

---

## 2. Community / reverse-engineering landscape

All public repos, read via GitHub API/raw on 2026-12-02. Stars/push dates are for judging
maintenance, not quality.

| Project | What it does | Signal | Reliability |
|---|---|---|---|
| [GeminiForJanitors](https://github.com/vu5eruz/GeminiForJanitors) | Python proxy that exposes Google AI Studio as a JanitorAI custom proxy; tunnel + adaptive cooldown | 43★, pushed 2026-08 | Good reference for proxy-shape compatibility and cooldown handling; niche |
| [scrapitor](https://github.com/daksh-7/scrapitor) | Local proxy that captures JanitorAI chat request payloads as JSON, parses character sheets, exports SillyTavern JSON; Svelte dashboard + tunnel | 21★, pushed 2026-06 | Best public proof of the request payload shape; creator-scraper angle, not chat-side |
| [janitor-exporter](https://github.com/itsfantomas/janitor-exporter) | Tampermonkey suite: export chats, character cards (Tavern V1 PNG), personas | 24★, pushed 2026-05 | Maintained userscript; documents local data shapes |
| [janitorai-downloader-exporter](https://github.com/berry-thelight/janitorai-downloader-exporter) | Browser extension: download/read/export chats (epub/txt/md/jsonl) | 16★, pushed 2025-03 | Works, but stale |
| [Butler](https://github.com/CherrysButler/Butler) | Kotlin/Compose unofficial JanitorAI client (Android/Windows) | 23★, pushed 2026-11 | Actively maintained despite being explicitly "unofficial client" |
| [Hampter](https://github.com/Meph1sto666/hampter) | Rust wrapper for JanitorAI's API; Cloudflare-aware | small crate, last release 2025 | Documents auth/session internals: `cf_clearance` + bearer + refresh token (refreshed ~every 30 min), `x_app_version`, `api_key`; login/signup deliberately not implemented ("Cloudflare") |
| [metachar](https://github.com/kubernetes-bad/metachar) | Chub.ai + JanitorAI scraper | 40★, last push 2024 | Stale |
| [janitor-sucker](https://github.com/Zoshiao/janitor-sucker) | Firefox-profile automation to download characters/images into Sucker/SillyTavern | pushed 2026-01 | Documents the 403/"Access Restricted" profile-block failure mode; automation-heavy |
| [AI-Horde-Gateway](https://github.com/Akimitsujiro/AI-Horde-Gateway) | Node proxy bridging JanitorAI to AI Horde's async API | pushed 2026-05 | Useful precedent for a queue/async bridge |
| [custom-proxy-for-janitorai](https://github.com/newnameformat/custom-proxy-for-janitorai) | Guide site for proxy configs | pushed 2026-08 | Docs, not code |
| JLLM-Wrapper (5eroo) | Unofficial JLLM account/login/chat wrapper | listed on [ecosyste.ms](https://repos.ecosyste.ms/topics/jllm) | **Repo returned 404 on 2026-12-02** — do not depend on it |
| JanitorV5 + "Janitor AI – All-in-One Data Toolkit" (GreasyFork) | UI/chat tools; Virtuoso scraping; Data Toolkit "handles HttpOnly auth via network capture" | actively updated 2026 | Most-maintained layer is userscripts; fragile DOM/selector churn |

**What is actually known about the internals** (all from the public projects above, not from
logging in):

- **Request format:** JanitorAI's proxy call is OpenAI chat-completions JSON; the system
  message carries character card + lorebook + memory, followed by history. This is why a
  transparent bridge works at all. **[inferred from bridge + scrapitor]**.
- **Streaming:** SSE-style chunked generation exists (text-streaming toggle, Hampter's
  `MessageChunk::from_line` line parser). Proxies must pass the stream through, not buffer.
  **[confirmed]** [[help: text streaming]](https://help.janitorai.com/en/article/faq-text-streaming-5ux0hd/)
  [[Hampter](https://github.com/Meph1sto666/hampter)].
- **Auth/session:** `cf_clearance` + a bearer token + a refresh token (rotated ~30 min) and an
  app-version header; the cf cookie is bound to the User-Agent that produced it. Login itself is
  Cloudflare-gated. **[community, from Hampter]**.
- **Data shapes:** character get/query, chat get/create/delete, message send/edit/delete,
  persona get, tags, reviews are all exercised by Hampter; scrapitor parses character sheets out
  of captured payloads. Hidden character definitions can be extracted by proxies — which is why
  some creators disable proxy access, and a reputational/ethical hazard for any "secondary
  agent" that reads them. **[community]** [[Hampter](https://github.com/Meph1sto666/hampter)]
  [[creator announcement about proxy scraping]](https://janitorai.com/characters/296a1c8f-7853-447b-8b34-f3d9ee586149_character-announcement).

### 2.1 ToS / community-rules text that matters

From the ToS (last updated 2026-10-08, mirrored by Harvard's Transparency Hub):

> §6 … You further agree not to: (i) **use automated systems, bots, or scripts to access the
> Platform without authorization**; … (vi) access or use the Platform through an **unofficial
> client** … An unofficial client is any software or service not provided or expressly
> authorized by JanitorAI that **signs in to your Account or sends requests to the Platform on
> your behalf**. The following are not unofficial clients: using janitorai.com in a web browser,
> including as an installed web app or with accessibility tools or a password manager; signing in
> with a sign-in method we offer; and **configuring an API proxy in your settings** …
> Using an unofficial client or a modified app is a **material violation** of these Terms.

> §4 … This license does not include the right to sublicense, modify, adapt, translate,
> **reverse engineer, decompile, disassemble, or create derivative works** based on the Platform.

> §10.2 … Grounds for termination include … violation of these Terms, **accessing the Platform
> through an unofficial client**, …

[[ToS mirror](https://hub.transparency.berkmancenter.org/policy_index/Janitor%20AI/Terms%20of%20Service?date=10%2f17%2f2026)]
[[canonical URL](https://janitorai.com/term)].

**Risk reading for this project:**

- Bridge / custom proxy: **explicitly carved out** by the ToS. Lowest risk.
- The existing userscript: **grey**. It runs inside the real browser session, does not log in,
  and sends requests only to the bridge — but it is literally a script reading the Platform, and
  the "without authorization" qualifier is undefined. No public enforcement action against
  JanitorAI userscripts was found during this scan; that is absence of evidence, not permission.
- A future **secondary LLM agent that performs chat edits in the page**: **high risk** — it is
  automated action on the Platform, likely also an "unofficial client", and the ToS penalty is
  account deletion. Design it as *agent proposes → user confirms* in a local control UI, and
  never let it post unattended. Also do not build anything that harvests hidden character
  definitions.

---

## 3. OpenAI-compatible multimodal reality (Dec 2026)

Capability is **per model, not per provider**. A registry keyed `(base_url, model_id)` with a
`source` URL and `checked_at` is the only design that survives provider docs churn.

| Provider / base | `image_url` (+ `detail`) | `input_audio` | `file` / PDF | video | Model notes |
|---|---|---|---|---|---|
| OpenAI `https://api.openai.com/v1` | **Yes.** URL or base64 data URL. `detail`: `low`/`high`/`auto` (newer models also accept `original`; patch-based tokenisation). | **Yes.** `input_audio` = base64 `data` + `format` `wav`/`mp3`, audio-capable models. | **Chat Completions: PDF only**, via `file_data` (base64) or `file_id`; other file types need Responses API. | No chat video part | Vision/cost details in [vision guide](https://developers.openai.com/api/docs/guides/images-vision) and [image cost calculator](https://developers.openai.com/api/docs/guides/image-cost-calculator); [audio](https://developers.openai.com/api/docs/guides/audio); [PDF inputs](https://developers.openai.com/api/docs/guides/pdf-files); [Chat API reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) |
| Gemini via OpenAI-compat `https://generativelanguage.googleapis.com/v1beta/openai/` | **Yes.** Base64 data URL or Google Cloud Storage URI; all blob types accepted by the compat layer. | **Yes.** `input_audio` with URI/blob; Gemini accepts all valid MIME types (OpenAI-style wav/mp3 also fine). | Not part of the documented compat surface; use native Files API. **[inferred from absence]** | No documented chat part | [Gemini OpenAI compatibility](https://ai.google.dev/gemini-api/docs/openai); [Google Cloud compat parameter table](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/migrate/openai/overview?hl=en) |
| Anthropic via OpenAI-compat `https://api.anthropic.com/v1/` | **Yes.** `image_url.url` supported; `detail` is ignored. | **No** — `input_audio` returns 400. | **No** — `file` returns 400. | No | [OpenAI SDK compatibility](https://platform.claude.com/docs/en/cli-sdks-libraries/libraries/openai-sdk) |
| OpenRouter `https://openrouter.ai/api/v1` | **Yes** (chat completions and Responses `input_image`); URL or base64. Provider/model limits vary. | **Yes, but via `/api/v1/responses` only**: `input_audio` base64 + format; direct URLs not supported. | **Yes**: PDFs on both Responses and Chat Completions; optional `file-parser` plugin (OCR `mistral-ocr` $2/1k pages, or `pdf-text` free). | Video understanding via model-specific inputs; see video docs. | [Multimodal overview](https://openrouter.ai/docs/guides/overview/multimodal/overview), [images](https://openrouter.ai/docs/guides/overview/multimodal/image-understanding), [audio](https://openrouter.ai/docs/guides/overview/multimodal/audio), [PDFs](https://openrouter.ai/docs/guides/overview/multimodal/pdfs), [video](https://openrouter.ai/docs/guides/overview/multimodal/videos), [compatibility](https://openrouter.ai/docs/guides/features/compatibility); use `architecture.input_modalities` from `GET /api/v1/models` as machine-checkable metadata |
| DeepSeek `https://api.deepseek.com/v1` | **Yes on `deepseek-flash` only** (`deepseek-v4-pro` is text-only). URL ≤8192 chars, base64 data URL, or Files-API `file_id`; formats JPEG/PNG/GIF/WebP; `detail`: `low`/`high`/`original`/`auto`. | No. | Chat accepts `file` parts carrying `file_id`/`file_data`, but that is the Files-API path for hosting **images**, not a documented general PDF/chat-file surface; use the separate Files/OCR tool APIs. | No | [Vision guide](https://api-docs.deepseek.com/guides/vision); limits: 48 MiB body, 32 MiB/image inline, 64 MiB via `file_id`, 600 images/request, max 8192 px/side (4096 when ≥15 images), images only in user/system/tool messages (assistant → 400). [Models & pricing](https://api-docs.deepseek.com/quick_start/pricing/) |
| Xiaomi MiMo `https://api.xiaomimimo.com/v1` | **Yes** on `mimo-v2.6-flash` / `-pro` / `-pro-ultraspeed`: public URL ≤50 MB or base64; JPEG/PNG/GIF/WebP/BMP. `detail` not part of the documented schema. | **Yes**: `input_audio` mp3/wav, URL or base64; same three models. | Not documented as a chat `file` part. | Video-understanding docs exist for the V2.6 family. | [Image understanding](https://mimo.mi.com/docs/en-US/quick-start/usage-guide/multimodal-understanding/image-understanding), [audio understanding](https://mimo.mi.com/docs/en-US/quick-start/usage-guide/multimodal-understanding/audio-understanding), [video understanding](https://mimo.mi.com/docs/en-US/quick-start/usage-guide/multimodal-understanding/video-understanding); v2.5 model IDs retired 2026-10-21 |
| Hemmingway `https://hemmingway.io/v1` (also `https://wise.hemmingway.io/v1` for Unlocked) | **Yes, data URL only.** A remote `http(s)` link is refused with 400 — the bridge must inline base64. Text parts + `image_url` parts only; any other part type is refused. Up to **4 pictures per request**; PNG/JPEG/WebP/GIF. No `detail` field. | No. | No. | No. | [API docs](https://hemmingway.io/docs) — ~1 token per 32×32 px, 64–1600 tokens/image, images >~1280×1280 scaled down, `usage.prompt_tokens_details.multimodal_tokens`, 4 MB body; [endpoint/blog](https://hemmingway.io/blog/openai-compatible-api/); models `hemmingway-1.5` (default) and `hemmingway-1`, 262k context |
| OpenCode Zen/Go `https://opencode.ai/inference/go` (legacy `.../zen/go` still live) | **Model-dependent; not documented for chat.** Docs explicitly document multimodal parts only for the *Decision/System One* models (`state` accepts `image_url`, `input_audio`, `video_url`, `file`). The chat/completions catalogue is described as text/coding models; community tooling routes images only to vision-capable models. | Decision models only in docs. | Decision models only in docs. | Decision models only in docs. | [Go docs](https://opencode.ai/docs/console/go/), [Console models](https://opencode.ai/docs/console/models/); [OpenCode issue: transcribe images when model lacks vision](https://github.com/anomalyco/opencode/issues/48332); community vision helper delegates to an image-capable OpenCode Go model via the SDK ([npm](https://www.npmjs.com/package/@pawprint0706/opencode-vision-helper)) |

### 3.1 Practical fallback when the model is text-only

1. Registry entry wins over hope. Known-image model → send `image_url`. Known-text → never send
   image parts.
2. Unknown model → **probe once** with a tiny image (1×1 PNG, `detail: low`) and cache the result
   in SQLite keyed by `(base_url, model)`, with a manual override in the control UI.
3. On rejection (`400` mentioning `image_url`/`unknown variant`/`content`), **remember it** and
   retry the same request without images only after explicit user consent — silent retries hide
   cost and regressions.
4. Degradation shape: replace each image part with a text placeholder that preserves the link
   (`[image: <alt> — https://…]`), so the user can see what the model did not. Optionally run a
   cheap vision "captioner" model (MiMo Flash / OpenAI small / Gemini Flash via OpenRouter) and
   add a one-line description as text; label it as a caption.
5. Respect per-provider caps: bridge already caps at 4 (default); Hemmingway rejects a 5th,
   DeepSeek allows 600 — the registry needs `max_images` too.

### 3.2 Token-cost implications (documented, not guessed)

- Images are billed as **input tokens for as long as they remain in history**, so the existing
  `IMAGE_INTAKE_MAX_IMAGES` / `IMAGE_INTAKE_LAST_N` / dedupe policy is the main cost control.
  **[confirmed]** [[README §Caveats](../../README.md)].
- Hemmingway documents the cleanest formula: ~1 token per 32×32 px, 64–1600 per image, max at
  ~1280². OpenAI documents patch-based tokenisation + a calculator; DeepSeek tokenises by
  dimensions and exposes `usage` details; Xiaomi reports `prompt_tokens_details.image_tokens`.
  **[confirmed]** sources in the table above.
- `detail: low` (OpenAI/DeepSeek/OpenRouter) is the cheapest knob; Anthropic ignores `detail`;
  Hemmingway has no detail field and charges by pixels, so **downscaling before send is the only
  lever** there — the bridge already downscales to `IMAGE_INTAKE_MAX_DIM` (1568).
- Caching base64/encoded images by content hash matters: the same history is re-sent every turn,
  and providers charge the same image tokens every time (image content caching is not universal).

### 3.3 The spurious OpenCode GO 401

This is a **key-lifecycle incident, not (only) a bridge bug**. Evidence:

- Around 2026-10-17/18 OpenCode expired every personal API key; a Go request then answers
  `401 {"error":{"type":"authentication_error","code":"api_key_expired", …}}`. Re-signing in
  does not renew it; new keys are created under **Settings → Service accounts** and use an
  `oc_sk_` prefix. The console UI moved ahead of the docs. **[community, measured]**
  [[audit report](https://raw.githubusercontent.com/madappgang/claudish/057cf5082cf28e1b7f5ae7d959c3b19f5cf5d23f/ai-docs/reports/opencode-keys-and-provider-links-20261020.md)];
  [[GitHub #56620](https://github.com/anomalyco/opencode/issues/56620)];
  [[PR #56670 adds a recovery hint for expired Go keys](https://github.com/anomalyco/opencode/pull/56670)].
- Go's API semantics: invalid/missing key → **401**; valid key not covered by a Go
  subscription → **403 EntitlementError**; every chat request needs a stable
  `x-opencode-session` header, otherwise **400 MissingSessionID**. **[confirmed]**
  [[Go docs](https://opencode.ai/docs/console/go/)].
- Host split: official docs now put Go under `https://opencode.ai/inference/go` (chat base
  `…/go/openai/v1`), while the legacy `https://opencode.ai/zen/go/v1` was still live in Oct 2026
  and was the only host returning a model list in that audit. The model-list path is
  `…/go/v1/models` per docs; that audit measured it 404 while `/zen/go/v1/models` answered 200.
  So: probe both, and prefer a configurable base with a recorded source. **[confirmed docs +
  community audit]**.

**Action for the bridge:** log the upstream error `code` (not just status), never fall back to a
default upstream on auth failure (this repo already fixed exactly that in 2.6 —
[[CHANGELOG](../../CHANGELOG.md)]), and surface "key is valid but has no Go entitlement" as 403,
so the owner stops chasing "Invalid API Key" that is really expiry/entitlement/route.

---

## 4. Browser automation / debugging options

| Option | Login/session | DOM introspection | Network + SSE | Screenshots | Security / ToS | Fit here |
|---|---|---|---|---|---|---|
| **(a) Tampermonkey dev harness** — a second userscript (or debug mode) that snapshots DOM + fetch/XHR/SSE + console and POSTs to the bridge | Reuses the real tab; zero new login | Best: live DOM, `data-index`, computed styles, React fiber expandos via `unsafeWindow` | Wrapping `fetch`/`XMLHttpRequest`/`EventSource` in-page; SSE via `Response.clone()` + stream tee | No real screenshot; can capture DOM/geometry | No automation of actions; still a script on the page (ToS grey) | **Primary** |
| **(b) Playwright persistent context / CDP attach** — `connectOverCDP('http://127.0.0.1:9222')` or `launchPersistentContext` with a copy of the profile | Reuses a logged-in Chrome session; Chrome needs `--remote-debugging-port` and, on recent versions, a **non-default `--user-data-dir`** [[Chrome remote-debugging change](https://developer.chrome.com/blog/remote-debugging-port)] and a CDP client such as [`connectOverCDP`](https://playwright.dev/docs/api/class-browsertype#browser-type-connect-over-cdp) | Full `page.evaluate`, selectors, accessibility tree | Full CDP network events, response bodies, WebSocket frames, HAR-style capture | Yes | Exposes the browser on a local port; automation is detectable and is "automated access" under ToS; high ban risk if used on the real account | **Fallback / offline mapping only** |
| **(c) Chrome DevTools MCP** ([repo](https://github.com/ChromeDevTools/chrome-devtools-mcp)) | Launches/attaches Chrome via Puppeteer; same profile constraints | Full DevTools: snapshot, evaluate, console | Network requests, console, traces | Yes | Google-supported, but still automation; MCP client sees everything in the browser | Good for a human-driven "map the DOM" session with an AI assistant |
| **(d) browser-use** ([repo](https://github.com/browser-use/browser-use)) | Own browser; can use persistent profiles | Accessibility/DOM extraction | Via Playwright/CDP | Yes | Autonomous agent loop; highest unpredictability and ToS exposure | Research only; not for the logged-in account |
| **(e) Stagehand** ([repo](https://github.com/browserbase/stagehand)) | Own browser; Playwright page | `act()`/`observe()`/`extract()` over DOM | Via Playwright/CDP | Yes | SDK, more controllable than a full agent but still automation | Possible engine for a *local shadow* UI, not live JanitorAI |

**Recommendation for this project:** ship **(a) as the primary mapping/debug channel**, with
**(b) as a manual fallback** for "I need a real network capture now" sessions. Do not build the
future agent on (d)/(e) pointed at the live account. Instead:

1. The agent runs **locally** against the bridge; its output is a proposed edit/action, shown in
   the control UI for one-click human approval.
2. The "hands" userscript executes only *approved, parameterised* actions (insert text at caret,
   click a known button) with visible rate limiting — same primitives the current script already
   uses, no free-form "computer use" on janitorai.com.
3. If the agent must debug UI, feed it the **snapshot bundle** (DOM landmark map + network log +
   screenshots from a separate Playwright session) rather than live control.

### 4.1 Concrete techniques

**Capture without breaking the app.** Always call through:

```js
const _fetch = window.fetch;
window.fetch = async function (...args) {
  const req = args[0]; const res = await _fetch.apply(this, args);
  try { record({ url: String(req?.url ?? req), method: req?.method ?? 'GET',
              body: redact(req?.body), status: res.status, at: Date.now() }); } catch {}
  return res;                                   // never return a clone to the page
};
```

For SSE, observe a **clone** and tee the stream, leaving the page's reader untouched:
`const [a, b] = res.clone().body.tee(); pipeToBuffer(b)` — `Response.clone()` and
`ReadableStream.tee()` are standard, so the page still gets the original body
[[MDN clone]](https://developer.mozilla.org/en-US/docs/Web/API/Response/clone)
[[MDN tee]](https://developer.mozilla.org/en-US/docs/Web/API/ReadableStream/tee). Same idea for
`XMLHttpRequest.prototype.open/send` and `EventSource` (wrap the constructor, mirror `onmessage`
into a log, don't replace handlers). The current userscript already patches both XHR and fetch
for URL learning — extend that, don't add a second competing patch.

**React fiber read (page realm).** React attaches internal Fibers to DOM nodes as expando keys
such as `__reactFiber$…` / `__reactProps$…`; React DevTools reads those keys
[[React DevTools source](https://github.com/facebook/react/tree/main/packages/react-devtools-shared)].
From a Tampermonkey script this usually needs `@grant unsafeWindow` and page-realm access
[[unsafeWindow docs]](https://www.tampermonkey.net/documentation.php?q=unsafeWindow):

```js
const key = Object.keys(el).find(k => k.startsWith('__reactFiber$'));
let f = el[key]; const chain = [];
while (f && chain.length < 12) { chain.push({ type: typeof f.type === 'string' ? f.type : f.type?.name,
  props: Object.keys(f.memoizedProps || {}) }); f = f.return; }
```

Use it for *landmark discovery* (component names/prop shapes), then bake stable selectors into
the script — never walk fibers on every render.

**DOM landmark map** (small JSON, versioned, safe to upload): for each visible message —
`role`, `data-index`, `virtualizedIndex`, text hash + first 120 chars, image links, bounding rect,
the selector chain that found it, and the editor's state (Quill present? placeholder?). Plus a
global `[data-testid]` inventory and page route. This is enough to rebuild a fixture page for
the agent without touching the live account.

**IDE-ish dev loop:** build the userscript with esbuild/Vite watch, serve it from the bridge at
`/intake.dev.user.js`, and have the page reload it manually — Tampermonkey's own update check
needs a `@version` bump (`@updateURL` docs [[here]](https://www.tampermonkey.net/documentation.php?q=meta:updateURL)),
so for dev prefer a second installed script whose `@updateURL` points at a dev URL, or a
build script that bumps the version each save.

---

## 5. The "hands" channel: page ↔ localhost

**Question:** can a userscript on `https://janitorai.com` talk to `http://localhost` /
`ws://localhost`, given JanitorAI's CSP and browser mixed-content rules?

**Short answer: not from page context; yes through `GM_xmlhttpRequest`.** Details:

1. **Page-context fetch/XHR/WebSocket/EventSource are CSP-bound.** The CSP `connect-src`
   directive governs all of them [[MDN connect-src]](https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Content-Security-Policy/connect-src).
   The anonymous JanitorAI CSP's `connect-src` has **no `localhost`/`127.0.0.1` entry**; a page
   `fetch('http://127.0.0.1:8081')` therefore fails with a CSP violation before the request
   leaves the browser. `new WebSocket('ws://127.0.0.1:…')` is governed by the same directive;
   there is no CORS preflight for WS, but CSP still blocks it. **[confirmed header]**
   [[janitorai.com]](https://janitorai.com/). The authenticated CSP probably adds the configured
   proxy origin **[owner]**, but not a localhost origin.
2. **Mixed content is *not* the blocker.** Loopback URLs are treated as secure origins
   ("potentially trustworthy"), so `http://127.0.0.1` from an HTTPS page is not a mixed-content
   request. **[confirmed]** [[MDN mixed content]](https://developer.mozilla.org/en-US/docs/Web/Security/Mixed_content).
3. **Local Network Access *is* a second gate.** Chrome and (from Edge 143) Edge require a
   user permission prompt for a public origin → loopback/private-network connection, with new
   `loopback-network`/`local-network` permission tokens. So even if CSP allowed it, a page fetch
   to `127.0.0.1` would prompt. **[confirmed]**
   [[Chrome LNA guide](https://developer.chrome.com/docs/modern-web-guidance/guides/security/local-network-access)]
   [[Edge LNA](https://learn.microsoft.com/en-us/deployedge/ms-edge-local-network-access)].
4. **`GM_xmlhttpRequest` is the escape hatch.** It is "dispatched by Tampermonkey's background
   context", not the page, so page CSP/CORS do not apply; `@connect` must list the host
   (`localhost` and IP addresses are supported values; `*` allows an "always allow" prompt).
   It supports `fetch: true`, `responseType: 'stream'`, `responseType: 'arraybuffer'|'blob'|'json'`
   and **chunked `onprogress` with the response text so far** (current versions), i.e. you can
   consume a streaming SSE response or use it for long-poll. **[confirmed]**
   [[GM_xmlhttpRequest](https://www.tampermonkey.net/documentation.php?q=GM_xmlhttpRequest)]
   [[@connect](https://www.tampermonkey.net/documentation.php?q=meta:connect)].
   There is **no `GM_WebSocket`** in the Tampermonkey API list
   [[API index](https://www.tampermonkey.net/documentation.php)]. A community project documents
   the same conclusion for a strong-CSP site: GM has no WS, so it tunnels WS semantics over
   `GM_xmlhttpRequest` (register/uplink/SSE stream)
   [[silkpulse CSP-bridge doc](https://github.com/2234839/silkpulse/blob/ffa0e64b2d74ed5e965235744b01895811ae09ae/docs/csp-bridge-userscript.md)].
   `GM_webRequest` is a request-blocking/redirect rule engine, not a transport
   [[docs](https://www.tampermonkey.net/documentation.php?q=GM_webRequest)].
5. **Companion extension** (fallback): a background service worker's `fetch` to
   `http://127.0.0.1` runs with the *extension* origin, not the page's, so page CORS/CSP do not
   apply when a host permission covers the URL; a **content script** still shares the page origin
   for network and is CORS-bound. **[confirmed]**
   [[extension.js cross-origin table](https://github.com/extension-js/extension.js.org/blob/71521fd02aa3cd31b47a59e45f668394b76bd9c1/docs/implementation-guide/cross-origin-requests.mdx)].
   A WebSocket from the MV3 background is plausible and is the usual workaround, but needs a
   probe on current browser versions; native messaging (extension ↔ Rust stdio) removes the TCP
   port entirely if that is preferred.
6. **Piggy-back on the proxy origin?** The page already *is* allowed to call the configured
   proxy origin (that is how chat works), so `https://<tunnel>/…` control calls from page context
   would pass CSP if that origin is in `connect-src` after login. Avoid it for control RPC: it
   puts endpoints on the public tunnel (anyone who knows the URL can poke them), and the local
   `http://127.0.0.1` bridge is not in CSP. Keep control endpoints on a second, loopback-only
   listener.

**Recommended channel design**

| Need | Primary | Fallback |
|---|---|---|
| Upload debug snapshots (DOM/network/console) | `GM_xmlhttpRequest` POST to `http://127.0.0.1:8081/debug/snapshot`, batched, compressed, redacted, token header | None needed |
| Long-lived RPC / commands to the page | `GM_xmlhttpRequest` **long-poll** `GET /rpc/poll?cursor=…&wait=25` (JSON), retries with backoff, resume on `visibilitychange`; add SSE over `fetch: true` + `stream` if it proves reliable on both Chrome and Firefox | MV3 companion extension background WebSocket to `ws://127.0.0.1:8765` |
| Fast push (sub-second) | optional SSE via GM stream | long-poll is acceptable for UI commands |

Operational rules for the bridge side: separate loopback listener, bearer token generated at
first run and pasted/paired once, `Origin: https://janitorai.com` check, no CORS `*` on control
routes, size/time caps, redact `Authorization`/cookies before storing a snapshot, debug routes
disabled by default, and no control routes on the public tunnel listener.

---

## 6. Rust ecosystem notes

### 6.1 Single-binary axum bridge + control UI + image store

Recommended shape (all stable, all Rust-first):

- **HTTP:** [axum](https://github.com/tokio-rs/axum) on [tokio](https://github.com/tokio-rs/tokio);
  [tower-http](https://github.com/tower-rs/tower-http) for `CorsLayer`, `TraceLayer`,
  `CompressionLayer` (exclude `/v1/*` SSE from compression), `ServeDir` or `rust-embed`.
- **Upstream:** [reqwest](https://github.com/seanmonstar/reqwest) with rustls; stream the
  upstream body (`Body::from_stream`) so JanitorAI never sees a buffered reply. Preserve SSE
  as-is; do not parse/re-serialize chunks.
- **Config/CLI:** [clap](https://github.com/clap-rs/clap) + a `config.toml`; `tracing` +
  `tracing-subscriber` (JSON logs, request ids); `thiserror`/`anyhow` for errors.
- **Data:** [serde](https://serde.rs)/`serde_json`; image fetch/transform with the
  [image crate](https://github.com/image-rs/image) (decode/resize; optional `webp` crate for
  encoding if needed); content hash with [sha2](https://github.com/RustCrypto/hashes) (or blake3).
- **Store:** content-addressed blobs (`<dir>/<ab>/<cd>/<sha256>.<ext>`) + [rusqlite](https://github.com/rusqlite/rusqlite)
  (WAL) for metadata, refcounts, quota accounting and eviction. Immutable cache headers for
  `/img/<id>` (this repo already does that in Python). [image crate] for decode limits
  (decompression-bomb guard mirrors `IMAGE_INTAKE_MAX_PIXELS`).
- **UI (embedded):** [askama](https://github.com/askama-rs/askama) (compile-time, type-checked
  templates) or [maud](https://github.com/lambda-fairy/maud) (inline Rust) + [htmx](https://htmx.org)
  and a few KB of vanilla JS, embedded with [`rust-embed`](https://docs.rs/rust-embed) or
  `include_str!/include_bytes!`. This keeps one binary, one build tool, no Node in the control
  path. If a richer SPA is wanted later, a Preact/Vite bundle can be `include_bytes!`d, but
  htmx-style server rendering is the right first move for an operator console.
- **Auth:** bearer token for the userscript/agent API; signed, HttpOnly session cookie + CSRF
  token for the control UI; constant-time compares ([`subtle`](https://github.com/dalek-cryptography/subtle));
  [tower](https://github.com/tower-rs/tower) middleware; optional
  [`tower_governor`](https://github.com/benwis/tower-governor) rate limits. Reuse the existing owner-key/pin model, it
  is already well designed in this repo.

### 6.2 Userscript bundling toolchain

- **Production:** [esbuild](https://github.com/evanw/esbuild) bundling to a single IIFE with a
  banner carrying `// ==UserScript==` metadata; TypeScript input; no runtime deps if possible.
  Version comes from `git describe`/`CARGO_PKG_VERSION` and is injected into both `@version` and
  the bridge's `/healthz`.
- **Dev/HMR-ish:** [vite-plugin-monkey](https://github.com/lisonge/vite-plugin-monkey) — it
  injects metadata, auto-collects `@grant`s, opens the dev userscript in the browser when
  metadata changes, and supports TM/Violentmonkey/Greasemonkey/ScriptCat. That is about as close
  to HMR as userscript dev gets.
- **Updates:** Tampermonkey only checks `@updateURL`/`@downloadURL` when `@version` changes
  [[docs]](https://www.tampermonkey.net/documentation.php?q=meta:updateURL). Choose exactly one
  owner for the script: either GitHub raw (this repo today) or the bridge
  (`https://<host>/intake.user.js`), not both. Serving from the bridge lets the Rust binary own
  the version, but then every bridge release must also ship a rebuilt script and bump
  `@version`; `@downloadURL none` disables update checks entirely if you ever want frozen
  installs.
- **Precedents worth reading:** [scrapitor](https://github.com/daksh-7/scrapitor) (local proxy +
  Svelte dashboard), [GeminiForJanitors](https://github.com/vu5eruz/GeminiForJanitors) (proxy +
  cooldown), [AI-Horde-Gateway](https://github.com/Akimitsujiro/AI-Horde-Gateway) (JanitorAI
  bridge), [Hampter](https://github.com/Meph1sto666/hampter) (Rust JanitorAI wrapper: auth
  refresh + SSE line parsing + types), and gateway capability registries from
  [LiteLLM](https://github.com/BerriAI/litellm) / [Bifrost](https://docs.getbifrost.ai/providers/supported-providers/opencode).

---

## 7. Prior art for overlaying web UIs and agent-in-page automation

- **Injecting a maintained UI into a third-party site:** Refined GitHub (feature registry,
  per-feature toggles, defensive selectors) [[repo](https://github.com/refined-github/refined-github)];
  SponsorBlock (content-script UI + local API + graceful fallback when the DOM changes)
  [[repo](https://github.com/ajayyy/SponsorBlock)]; Dark Reader (dynamic style injection done
  safely) [[repo](https://github.com/darkreader/darkreader)]. Pattern to copy: features as
  independent modules with a *selector health* check, not one monolithic script.
- **Resilient selectors / adapter registries:** prefer ordered fallback selectors and
  user-visible "adapter health", the same idea as Playwright's locator auto-waiting and
  role/text fallbacks [[locators](https://playwright.dev/docs/locators)]; for AI-driven mapping,
  Stagehand's `act/observe/extract` primitives show how to separate "what is on the page" from
  "what to click" [[repo](https://github.com/browserbase/stagehand)].
- **Agent frameworks with browser tools:** [Chrome DevTools MCP](https://github.com/ChromeDevTools/chrome-devtools-mcp)
  (DevTools as tools: network, console, screenshots, performance), [Playwright MCP](https://github.com/microsoft/playwright-mcp),
  [browser-use](https://github.com/browser-use/browser-use). They are the right *debugging*
  tools and the wrong *production* path for a site whose ToS bans automated access.
- **Provider capability registries:** OpenRouter's model metadata (`architecture.input_modalities`,
  `supported_parameters`) is the closest public model for a per-model multimodal registry
  [[models API]](https://openrouter.ai/api/v1/models); LiteLLM's provider/model map is the other
  reference implementation [[repo](https://github.com/BerriAI/litellm)].
- **JanitorAI-specific:** the JS "Scripts" framework (sanctioned, sandboxed) is the only official
  in-platform logic hook [[help](https://help.janitorai.com/en/category/scripts-1qzakwc/)]; the
  current userscript's renderer demonstrates the "cosmetic, self-healing, chat-only" approach
  this repo already validated in production [[file](https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/blob/main/janitorai-image-intake.user.js)].

---

## 8. Facts we could not confirm, and next probes

**Unconfirmed / needs the owner in the loop:**

1. The **authenticated CSP** (does JanitorAI inject the configured proxy origin into
   `connect-src`? does it include `wss://` for it?). Anonymous header captured; logged-in header
   not.
2. **Exact chat request/stream contract:** endpoint path(s), SSE event names, what the page
   sends when "Text streaming" is off, error shapes. Bridge logs show OpenAI JSON, but the
   definitive capture is one HAR from the owner.
3. Whether `ws://`/`wss://` from page context to the configured proxy origin would pass the
   authenticated CSP (relevant only if the hands channel were re-designed to use WS).
4. JanitorAI **rate limits / Cloudflare tolerance** for userscripts and repeated control calls
   (none documented; empirical only).
5. **Media Library limits**: accepted formats/sizes, moderation behaviour, and whether any file
   upload in chat works at all in Dec 2026.
6. Native **image/voice support timeline** (official statement: "future plans"; no date).
7. OpenCode Go **per-model vision** for chat completions, and the canonical Go host after the
   Zen/Go split; the right key type after the Oct 2026 expiry (service-account `oc_sk_`).
8. Gemini's OpenAI-compat **file/PDF part** support (undocumented) and per-model audio support.
9. Xiaomi MiMo **video** input formats/limits and whether `detail` is accepted.
10. Whether `GM_xmlhttpRequest` streaming/long-poll behaves identically on Chrome + Firefox +
    Tampermonkey + Violentmonkey; whether Chrome LNA prompts can affect the GM background path
    (it should not, but that is the single most important hands-channel assumption to test).
11. Whether a WebSocket from an MV3 service worker to `ws://127.0.0.1` works under current
    Chrome/Edge + LNA.
12. React fiber/props visibility through the Tampermonkey sandbox without `unsafeWindow` on
    current builds.

**Recommended next probes (owner, ~30 minutes):**

- With the extension installed on `https://janitorai.com`: DevTools → Network → send one chat
  message → *Save all as HAR* (it contains the proxy URL, model, message array and whether
  `stream: true`); plus `curl -sI https://janitorai.com` while logged in with the proxy
  configured (captures the authenticated CSP header).
- Run the userscript debug build at `/chats/<id>` and let it POST one snapshot bundle to the
  bridge (route, `[data-testid]` inventory, message landmark map, last 10 network entries,
  Quill/editor state) — that becomes both the fixture for the agent and the first regression
  test.
- One provider-capability probe per slot with a 1×1 PNG and a 1-second WAV, recording the exact
  HTTP status/body: OpenAI, OpenRouter, DeepSeek (`deepseek-flash`), Xiaomi (`mimo-v2.6-flash`),
  Hemmingway, OpenCode Go. Persist the results as the registry's seed data.
- OpenCode: call `GET https://opencode.ai/zen/go/v1/models` and
  `GET https://opencode.ai/inference/go/v1/models` with the current key; then one chat request
  with `x-opencode-session` set and one without, and one with an image part — this distinguishes
  expiry vs entitlement vs host/session problems in one sitting.
