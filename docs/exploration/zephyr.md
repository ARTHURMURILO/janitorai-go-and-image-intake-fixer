# Third-party reference analysis — ZephyrThePink's JanitorAI userscript v2.6.1

**File analysed:** [zephyr_send_images.user.js](../../zephyr_send_images.user.js) — 5,082 lines, ~201 KB, gitignored ([.gitignore:15-16](../../.gitignore)), MIT `@license`, author ZephyrThePink, GreasyFork script 561922.
**Method:** full static read (all 5,082 lines), no execution, no network, no changes to the file. Every claim below is labelled:
- **[D] Demonstrated** — directly visible in the code (the script does / assumes this).
- **[I] Inferred** — a reading of what JanitorAI must be doing; not proven by this file alone.

**Reference convention:** `L###` = line in [zephyr_send_images.user.js](../../zephyr_send_images.user.js) unless another file is named. Line ranges are inclusive of the section header where marked.

---

## 0. TL;DR — the ten things worth knowing

1. **It never uploads an image to JanitorAI and never sends real image parts to the model.** [D] Images are painted into the rendered message DOM as `<img src="data:…">` (or a stored IDB blob / a Gemini URL), and the *model* only learns about them through a **text caption appended to the outgoing JanitorAI chat request body** (`msg.message + "[Attached Image(s)…]"`, L1024-1033). It is a local, cosmetic sidecar — not multimodal intake.
2. **That caption trick is the single most valuable piece of JanitorAI intel in the file.** [D] The page-context fetch hook intercepts `POST` requests whose URL contains `generateAlpha` or `/messages` and whose JSON body has a `chatMessages` array; each element carries a `message` string and an `is_bot` flag (L987-1033, L1062). This is JanitorAI's **internal** chat-generation payload shape, not the OpenAI upstream shape our bridge sees.
3. **JanitorAI's composer is a plain `<textarea>`**, identified as `textarea[class*="_chatTextarea_"]` (L3131). [D] No Quill/contenteditable on the JanitorAI side in this script — `.ql-editor` appears only in the Gemini half (L88, L109-110).
4. **No JanitorAI upload/media-library/characters/persona/lorebook endpoints appear anywhere.** [D] The only network calls the script makes are to Google's `generativelanguage.googleapis.com` for captioning (L2042, L3567); JanitorAI traffic is only *observed/intercepted in-page*, never originated. Absence is not proof those endpoints don't exist — only that this script needs none of them.
5. **The Gemini side is remote-controlled through GM storage as a cross-tab mailbox** (`GEMINI_REMOTE_CMD` / `GEMINI_REMOTE_RESP`, L32-33, L46-58). [D] Same mechanism works across two different sites because Tampermonkey `GM_addValueChangeListener` is profile-wide. The protocol is effectively one-way per direction: `SEND_MESSAGE` (JanitorAI → Gemini) and `IMAGE_RESPONSE` (Gemini → JanitorAI); half the declared message types are dead code (L35-43 vs actual sends L228, L3971).
6. **"Screenshare" is one screenshot per send**, captured from a `getDisplayMedia` stream at the moment you click Send again (L3235-3304, L3088-3166). It is not a live share.
7. **"Generation" is consumer-Gemini-tab automation**, not an API: script writes the prompt into Gemini's Quill editor via `innerHTML`, clicks its send button, then scrapes new large `<img>` elements until a 120 s expectation window expires (L87-123, L126-223). Provider list has only this one live option (L1638-1705).
8. **Its UI is scattered across five native surfaces** — hamburger `_menuList_`, composer `_popoverList_`, sparkle/Commands `ul._list_28u69_`, per-message `_controlPanel_`, and an injected chat-input preview stack — plus its own modal and per-message gallery (map in §1.8). This is both a pattern library and a cautionary tale (duplicate attach surfaces, hardcoded CSS-module hashes).
9. **Durable assets we should reuse as *facts***: selector/testid inventory (§2.3), the `chatMessages` body shape (§2.2), the swipe-active detection by `translateX()` on `_botChoicesSlider_` (L855-883), and the virtualised-list reinjection strategy (L4535-4549, L4608-4686).
10. **No sign of native JanitorAI image support.** [D] The script had to invent post-send DOM decoration, a caption sidecar, and an "Attach img" popover item inserted before the native "Enhance msg" (L3223-3224). [I] JanitorAI remained text-only at this script's vintage; corroborated by our own README (`JanitorAI's back end is purely text only`, [README.md:8](../../README.md)).

---

## 1. Feature & architecture map

### 1.1 What it does, end to end

One userscript, two runtime halves selected by hostname:

| Half | Guard | Responsibility |
|---|---|---|
| Gemini host | `hostname.includes("gemini.google.com")` L63; `return` at L231 | Execute remote commands in a real Gemini web tab; scrape generated images back |
| JanitorAI client | `hostname.includes("janitorai.com")` L238 | All UI, image generation requests, captioning, local history, DOM injection |
| Shared | top of IIFE, L21-58 | GM-storage mailbox + message type constants |

Feature inventory (all [D]):

| Feature | Where | Notes |
|---|---|---|
| Attach image to a message (pre-send staging) | L2491-3228 | File picker → base64 → preview panel above composer → after send, injected into the just-sent message |
| Generate image | L3940-3972 + provider/settings L1638-1705 | Via remote Gemini tab; optional prompt editor / review modal |
| Auto-generation | L4424-4602 | On message-finish detection, optional trigger-word filter, optional user-message generation |
| Screenshare → screenshot | L3230-3417, L4939-4987 | Single frame captured on send, then flows through the attach path |
| Auto image captioning | L3530-3605 | Google Generative Language API with the user's own Gemini key |
| Caption injection into LLM requests | L845-1095 | Page-context `fetch` hook; text-only sidecar |
| Per-message gallery | L4090-4389 | Carousel, eye = caption visibility, per-image caption generate/edit/clear |
| Per-chat image history | L435-679, L2067-2251 | GM storage metadata + IndexedDB binaries; reinjected after re-render |
| Settings modal | L1544-2326 | 7 sections; persisted in `localStorage` |
| Menu integration | L2332-2397 | Adds "Image Generation" item to the chat hamburger menu |
| History-aware reinjection | L4608-4686 | Needed because v2.6.1's Virtuoso list is virtualised |
| Companion-script coordination | L244-270 | `window.__ZEPHYR_SCRIPTS__`, custom events, shared preview wrapper, z-index convention |
| Self-update | L17-18 | GreasyFork `@downloadURL`/`@updateURL` only; no in-script updater |

### 1.2 Module map (line ranges)

| Lines | Module | What lives there |
|---|---|---|
| 1-19 | Metadata | `@match` Gemini + JanitorAI chats, six `@grant`s, GreasyFork update URLs (MIT at L5) |
| 21-58 | Shared bridge | `CMD_KEY`/`RESP_KEY` (L32-33), `MSG_TYPES` (L35-43), `sendSignal()` (L46-58) |
| 60-232 | **Gemini host** | Remote command handler (L68-84), editor/send-button finders (L87-123), image watcher + boot (L125-229) |
| 234-270 | Companion coordination | Script registry, custom events, z-index notes (image-gen 50, QoL websearch 60) |
| 272-324 | Settings | `DEFAULT_SETTINGS` (L276-302), load/save via `localStorage["imageGenSettings"]` (L304-322) |
| 326-433 | IndexedDB store | `ImageGenDB` v1, store `images`, `idb://` refs, base64→IDB migration |
| 435-679 | Image history | Chat-id keying, character-name cache, CRUD, caption updates, IDB cleanup |
| 681-883 | Swipes | Dead consolidation routine (L687-837); active-swipe tracking (L840-843, L855-883) |
| 845-1095 | **Caption bridge** | TM→page custom events, `fetch` monkey-patch, `chatMessages[].message` rewrite |
| 1097-1528 | Settings modal CSS | Glassmorphism skin, gallery/preview/history/provider styles |
| 1530-2326 | Settings modal | 7 tab-like sections; providers, trigger words, contextual prompt, captioning, history, test |
| 2328-2397 | Hamburger menu injection | Native-class mirroring + fallback insertion order |
| 2400-2485 | Selectors + edit mode | All JanitorAI selectors (L2404-2413), hide gallery while a message is edited |
| 2487-3228 | **Pre-attach pipeline** | Pending images, preview panel, shared wrapper, caption-on-add, post-send injection, send-button interceptor, popover attach item |
| 3230-3417 | Screenshare | `getDisplayMedia` start, frame capture, button state, popover item, popover observer |
| 3422-3501 | Send-button lock + caption spinner | Disable send while captions generate, re-disable against React |
| 3503-3612 | Gemini client bridge | URL→base64 via `GM_xmlhttpRequest`, caption API calls, `IMAGE_RESPONSE` listener |
| 3614-3972 | Review flows | Review modal, prompt editor, caption editor, request dispatch |
| 3974-4084 | Text extraction | Reconstruct markdown-ish text from rendered message; swipe-aware lookup; prompt templating |
| 4086-4422 | Core injection | Gallery controls, image injection, message-finished finder |
| 4424-4602 | Auto-gen observer | Message-finished detection, dedupe, trigger words, dispatch |
| 4604-4686 | Reinjection | Rebuild galleries for visible virtualised messages |
| 4688-4858 | Per-message buttons | Manual generate/upload buttons in `_controlPanel_` |
| 4860-5057 | Sparkle/Commands menu | Second attach/screenshare surface |
| 5059-5080 | Init | Migrations, observers, `DOMContentLoaded` |

### 1.3 The Gemini bridge / remote-control mechanism [D]

**Mailbox:** two global GM keys, `GEMINI_REMOTE_CMD` and `GEMINI_REMOTE_RESP` (L32-33). `sendSignal(key, type, data)` first writes `null`, then after 10 ms writes `{id, type, ...data, timestamp}` (L46-58). The `null` write is deliberate: it forces a value-change event even when the next payload looks similar. Both sides subscribe with `GM_addValueChangeListener` (host L144, client L3608).

**Protocol actually exercised:**
- JanitorAI → Gemini: `SEND_MESSAGE {text}` only (L3971). `SET_TEXT` is handled by the host (L74-76) but never sent; `PING_GEMINI` likewise never sent.
- Gemini → JanitorAI: `IMAGE_RESPONSE {imageUrl}` (L188) and `GEMINI_READY` (L228). The client only consumes `IMAGE_RESPONSE` (L3609); `GEMINI_READY`, `GEMINI_PONG`, `TEXT_SENT`, `REQUEST_IMAGE` and `ERROR` all have no consumer (declared at L35-43).
- **No correlation id is carried on the response.** The client stores one `pendingRequest = {messageIndex, swipeIndex, timestamp}` in memory (L3505, L3970) and the host just says "an image URL". If two generations overlapped, or the user manually used the Gemini tab during the 2-minute window, the image can be attributed to the wrong request. [D] design limitation.

**Gemini host behaviour:**
- On any `SEND_MESSAGE`, sets `expectingImage = true` + timestamp (L144-156).
- `ignoreHistory()` records all existing `http(s)` image URLs to avoid re-sending old images (L131-141).
- `scanForNewImages()` runs only while expecting (L159-196): iterates every `document.querySelectorAll('img')`, skips images with `width < 200 && naturalWidth < 200`, skips URLs containing `googleusercontent.com/auth` or `profile`, upgrades `http:`→`https:`, de-dupes against `processedImages`, then sends exactly **one** URL and clears the expectation (L171-195). 120 s timeout (L126-129).
- `watchForImages()` uses a body `MutationObserver` (childList+subtree+`src` attribute), `visibilitychange` re-scans at 100/500/1000 ms (because background tabs are throttled), and a 2 s `setInterval` poll (L198-223). Boot at +2 s sends `GEMINI_READY` (L225-229).
- The prompt is injected by `setTextInGemini()`: on `.ql-editor` it sets `innerHTML = "<p>text</p>"`; otherwise `textarea.value = text`; then dispatches a bubbling `input` event (L105-115). Send is a programmatic `.click()` on `button[aria-label*="Send"]` after 600 ms (L76-80, L117-123). No API, no auth handling — it drives the consumer web UI.

**Client behaviour:** `sendToGemini()` records `pendingRequest` then `sendSignal(CMD_KEY, SEND_MESSAGE, {text})` (L3958-3972). The listener at L3608-3612 calls `handleIncomingImage()` (L3702-3782), which may download the URL to IndexedDB (L3707-3718), optionally show a review modal, then inject into the message wrapper found by `(messageIndex, swipeIndex)`.

### 1.4 Image generation flow (numbered)

1. **Trigger**: manual per-message button in `_controlPanel_` (L4729-4783), or auto-generation after a message finishes (L4433-4517).
2. **Prompt**: template from settings, `{{previousMsg}}`/`{{presentMsg}}` substituted from extracted message text; appends `(IMPORTANT: Generate an image based on this description. Output ONLY the image if possible.)` (L4054-4064).
3. **Optional prompt editor** if `editBeforeSending` (L3785-3855, L3940-3956).
4. **Request to host** via GM mailbox (L3958-3972).
5. **Gemini host** types it, clicks send, watches for a new large image, replies with URL (L68-84, L144-223).
6. **Client intake** (L3702-3782): optional download→IDB; optional review modal Accept/Regenerate/Discard (L3615-3699); inject into the target message (L4162-4389); write history; caption via Gemini API.
7. **Persistence/reinjection**: history for the chat is reloaded on page load and on DOM changes/scroll (L4608-4686).

Provider model is single-provider: `gemini-remote`; three "Coming Soon" placeholders (L1638-1705). If the Gemini tab isn't open, the request silently times out — there is no client-side error channel and no timeout on `pendingRequest`.

### 1.5 Screenshare flow

`startScreenshare()` calls `navigator.mediaDevices.getDisplayMedia({video:{cursor:"always", displaySurface:"monitor"}, audio:false})` and keeps the stream alive (L3235-3260); `onended` clears state. Nothing is captured continuously. On the next send click or Enter keypress, capture-phase document listeners call `captureScreenshotFromStream()` — an offscreen `<video>` + `<canvas>` → `canvas.toDataURL("image/png")` frame — and stage it as a pending attachment (L3088-3166, L3263-3304). The click is swallowed (`preventDefault`, `stopImmediatePropagation`) and the user must send again (L3097-3117, L3137-3157). Buttons live in both composer popover (L3336-3388) and sparkle panel (L4939-4987), with active/capturing CSS classes (L2670-2728, L3317-3333).

### 1.6 How images actually reach JanitorAI chats — the central finding

Explicit answers to the brief's questions (all [D] unless marked):

| Question | Answer |
|---|---|
| Upload to which host / API? | **None.** No JanitorAI upload endpoint, no `FormData`, no multipart, no request to any janitorai host anywhere in the script. |
| Base64? | **Local only.** `FileReader.readAsDataURL` / `canvas.toDataURL` produce `data:` URLs used as `<img src>` and stored in IndexedDB; never transmitted to JanitorAI. |
| JanitorAI media library? | **No.** Never referenced. |
| Markdown links? | **No.** The image is not inserted into message text at all (contrast: our userscript inserts `![name](url)` so the bridge can convert it). |
| JanitorAI internals? | **Only two**: (a) internal DOM class-module names/testids for finding messages, (b) the internal `chatMessages` request body, which it edits to add **caption text** (L983-1033). It does not call an internal API directly for images. |
| How does the model ever know? | Only if a **caption exists** (generated by the user's own Gemini API key or the per-image caption button) — then the caption is appended as text to the matching `chatMessages[i].message` on later requests (L1018-1033). If no API key / no caption, the model is completely blind to the image. |

Consequences worth internalising:
- The image is **per-browser, per-device decoration**. Another device opening the same chat sees nothing. Reload works only because the script re-injects from its own local history (L4608-4686).
- For **user messages**, the attachment is applied *after* the send (50 ms later, L3124, then 150 ms, L3040). The request that carries that very message therefore cannot include the caption; the caption reaches the model only on the **following** generation (assuming `chatMessages` index alignment — [I], see §2.2).
- Images attached to **bot messages** are pure UI — they are not part of the bot's server-side turn at all.
- `useLocalStorage` exists because Gemini's image URLs expire ("Fixes broken links", L1612): download with `GM_xmlhttpRequest`, base64, store in IDB (L3707-3718, L3508-3527).

Our project's approach (markdown link in message → bridge rewrites to real `image_url` parts, [README.md:177-191](../../README.md)) is fundamentally different and strictly stronger for the "model sees pixels" goal. Zephyr's caption sidecar is at best a degraded fallback, and a misleading one because the UI implies the image was sent.

### 1.7 Composer / editor manipulation

- **JanitorAI composer: untouched.** No text insertion, no cursor logic, no synthetic input events. The only composer-related actions are observing the send button (L3091) and the Enter key on `textarea._chatTextarea_` (L3129-3165), plus positioning the preview panel relative to `_chatInputInner_` (L2789-2811).
- **Gemini editor: manipulated by writing DOM.** Quill `.ql-editor` gets `innerHTML = "<p>"+text+"</p>"`, then `input` event (L109-115); alternative `textarea` path; send via `.click()` (L117-123). This bypasses Quill's model — it works only because the input event makes the React wrapper read the DOM. [I] fragile but evidently shipped.
- **Message editing (JanitorAI)** is only *detected*: presence of `_editPanel_` inside a message wrapper toggles galleries hidden/restored (L2419-2485). The script never writes into the message editor.

### 1.8 Where UI is mounted (surface map)

| Surface | Anchor / selector | Injected content | Lines |
|---|---|---|---|
| Chat hamburger menu | `[class^="_menuList_"]`, item class mirrored from first `[class^="_menuItem_"]` | "Image Generation" menu item → settings modal | L2332-2397 |
| Composer "+" popover | `[class*="_popoverList_"]` (native items include "Enhance msg") | `Attach img` then `Screenshare` list items | L3169-3228, L3336-3388, L3391-3417 |
| Sparkle / "Commands" panel | trigger `button[aria-label="Commands"]`, panel `ul[class*="_list_28u69_"]`, close `button[aria-label="Close command panel"]` | second Attach/Screenshare pair | L4860-5057 |
| Per-message control bar | `[class^="_controlPanel_"]`, button class `_controlPanelButton_prxth_8` | Generate Image + Upload Image icon buttons (copied native class) | L4729-4858 |
| Above composer | `[class*="_chatInputInner_"]` made `position:relative` | shared `.zephyr-attach-panels-wrapper` + preview thumbnails panel | L2789-2917 |
| Message body | `[class^="_messageBody_"]` inside each `li[class^="_messageDisplayWrapper_"]` | `.imagegen-gallery-container` (carousel + per-image eye/caption buttons) | L4162-4389 |
| Full-screen overlays | `document.body` | settings modal (z-index 21474836), review/prompt/caption editors (no toast system: user feedback is console logs + native `alert`/`confirm`) | L1123, L1544-2326, L3615-3938 |

Coexistence convention with other Zephyr scripts: announce in `window.__ZEPHYR_SCRIPTS__`, dispatch `zephyr-script-loaded`, share `.zephyr-attach-panels-wrapper`, reserve z-index 50 (L244-270, L253-258). Note version mismatch: script header says 2.6.1 (L4) while the advertised companion descriptor says 2.5.0 (L254).

### 1.9 Caching and persistence

| Data | Store | Key / shape | Lines |
|---|---|---|---|
| Settings | `localStorage` | `"imageGenSettings"` JSON; ~20 fields incl. API key in clear text | L304-322 |
| Image history metadata | GM storage | `imageGenHistory_chat_<chatId>` → array of `{id, messageIndex, swipeIndex, imageUrl, caption, visible, isUserMessage, timestamp}` | L435-593, L475-481 |
| Image bytes (base64) | IndexedDB `ImageGenDB` v1, object store `images` | key `img_<ts>_<rand>`, referenced as `idb://<key>` in history | L326-433 |
| Old-format migration | GM storage | legacy `imageGenHistory_<name>_<chatId>` → chat-id key | L484-519 |
| Base64→IDB migration | both | scans history for `data:` URLs and moves them | L409-433 |
| Gemini processed images | in-memory `Set` | per-tab only, reset on reload | L126 |
| Active swipes | in-memory globals | `window._imageGenLastActiveSwipes`, `window.imageGen*Timeout` | L788, L842, L902, L2479-2480, L4577-4596 |
| Gemini URL → base64 | no cache | one `GM_xmlhttpRequest` per image when local storage is on | L3508-3527, L3711 |

Notable: history is keyed **only by chat id**, not character, deliberately (L475-481); the character name is cached from `[class^="_nameText_"]` (L452-473). There is no SPA-route listener — `getCurrentChatId()` re-reads the URL each call, but the observers are bound to a chat container discovered once (L4519-4524). [D] navigation between chats without a full reload is not handled explicitly.

---

## 2. JanitorAI intelligence extracted (knowledge inventory)

### 2.1 Routes, identity, session assumptions

- Matched page: `https://janitorai.com/chats/*` only (L9). Runtime guard `hostname.includes("janitorai.com")` (L238); iframe guard (L25).
- Chat id from `location.pathname.match(/\/chats\/(\d+)/)` (L442-450).
- Character name from `[class^="_nameText_"]` (L460-468); chat id is the stable fallback.
- **Auth/session**: none handled. [D] The script never reads/writes cookies, JWT, `Authorization`, CSRF or localStorage session keys; it relies entirely on the page's own session for its own requests, and it makes **no** JanitorAI requests at all. (Contrast our userscript: it *observes* the page's `Authorization` to bind the bridge — [janitorai-image-intake.user.js:727-749](../../janitorai-image-intake.user.js#L727-L749).)
- No rate-limit evasion, no header tricks, no fingerprinting.

### 2.2 Internal API surface and payload shape

This is the highest-value extract in the file.

- Intercepted endpoint predicate: `url.includes('generateAlpha') || url.includes('/messages')` (L1062). [D] Response code paths: only `POST` with a truthy body (L1064) — i.e. **the script assumes the generation call is a POST**, consistent with streaming or non-streaming generation. It never parses the response, so SSE vs JSON is unknown from this file.
- Expected request body: JSON object with `chatMessages: [...]` (L983-990). Each element is assumed to have:
  - `message`: string — this is what the script appends captions to (L1030),
  - `is_bot`: boolean — used only in a log line (L1032).
- The script re-serialises the *whole* parsed payload (`JSON.stringify(data)`, L1037) and replaces `config.body` (L1073); unknown fields are preserved. Non-JSON bodies make `JSON.parse` throw and the request passes through untouched (L985, L1038-1041).
- **Index alignment assumption** [I]: caption lookup is keyed by DOM `data-index` and applied as `data.chatMessages[index]` (L1018). That implies `chatMessages` is an ordered 1:1 representation of the rendered message list (bot+user), with anything else (system prompt/persona) outside that array. Not verifiable from this file; flagged as an assumption risk.
- **Page-context injection**: because the TM sandbox cannot patch the page's `fetch`, it appends a `<script>` whose `textContent` is a stringified function, then removes the node (L947-1091). TM↔page data flows through custom events `imagegen-caption-data` / `imagegen-caption-request` with a 500 ms fallback (L851-852, L886-944, L968-980). This confirms the page-context hook technique works on janitorai.com in practice (our own script uses the same approach, [janitorai-image-intake.user.js:687-805](../../janitorai-image-intake.user.js#L687-L805)).
- No JanitorAI upload/media/character/persona/lorebook calls are made or referenced. [D] The only endpoint this script *knows* about on JanitorAI is the generation POST; everything else is DOM.
- **Explicit response/streaming gap** [D]: the hook only reads `config.body` on the way out and immediately calls the original fetch (L1069-1083). It never reads the `Response`, never touches a stream, and never parses SSE. Therefore this file says nothing about response shape, streaming, error codes, or character/persona/lorebook endpoints — those must be re-verified live, not inferred from here.

### 2.3 DOM landmark inventory

Selectors are CSS-module class prefixes (`[class^="_…"]`) — JanitorAI's build hashes the trailing fragment, so prefix matching survives rebuilds. Some places hardcode the full hash instead (see W2 in §3.9).

| Landmark | Selector / shape | Meaning | Stability | Lines |
|---|---|---|---|---|
| Chat root | `[class^="_messagesMain_"]` | Message viewport; observer root | prefix, good | L2405, L4520, L4855 |
| Virtual list | `[data-testid="virtuoso-item-list"] > div[data-index]` | One row per top-level message; `data-index` = global message index | testid, best | L2406, L4618 |
| Scroller | `[data-testid="virtuoso-scroller"]` | Scroll container for Virtuoso; used to re-inject on scroll | testid, best | L4538-4549 |
| Message wrapper | `li[class^="_messageDisplayWrapper_"]` | One message *swipe* variant (multiple per row for bot swipes) | prefix, good | L2412, L4040 |
| Message body | `[class^="_messageBody_"]` | Container receiving injected gallery | prefix, good | L2413, L3979, L4172 |
| Name container | `[class*="_nameContainer_"]` | Header block inside message body (skipped when finding text) | prefix | L3986 |
| Text blocks | `[class^="css-"]` descendants with `<p>/<ul>/<code>` | Rendered message markup (Emotion-style [I], build-dependent) | **weak** — build-dependent | L3996-4023 |
| Bot marker | `[class^="_nameIcon_"]` | Present ⇒ message is a bot message | prefix, good | L2411, L4450 |
| Swipe container | `[class^="_botChoicesContainer_"]` | Present on bot messages that have swipe alternatives | prefix, good | L2407, L4451 |
| Swipe slider | `[class^="_botChoicesSlider_"]` | Carousel rail; active swipe = round(abs(translateX)/100) | prefix + inline style | L2408, L869-874, L4036-4042 |
| Edit panel | `[class^="_editPanel_"]` | Message is in edit mode | prefix, good | L2409, L4454 |
| Control panel | `[class^="_controlPanel_"]` | Per-message action bar; used as "message finished" proof | prefix, good | L2410, L4464 |
| Control button class | `_controlPanelButton_prxth_8` | Native button class copied verbatim | **hardcoded hash** | L4760, L4788 |
| Composer inner | `[class*="_chatInputInner_"]` | Positioning host for preview stack | prefix, good | L2794 |
| Composer textarea | `textarea[class*="_chatTextarea_"]` | Main chat input; Enter-to-send detection | prefix, good | L3131 |
| Send button | `button[aria-label="Send"]` | Send control; disabled-lock and capture-phase intercept | aria, good | L3091, L3428 |
| Composer popover | `[class*="_popoverList_"]` | "+" menu list; native item text "Enhance msg" | prefix, good | L3398-3412, L3223-3224 |
| Chat menu list | `[class^="_menuList_"]` | Hamburger menu container | prefix, good | L2332 |
| Chat menu item | `[class^="_menuItem_"]` | Menu row, class copied onto injected item | prefix, good | L2333, L2346-2348 |
| Menu item content | `span[class*="_menuItemContent_"]` | Used to find native "Generation Settings" item | prefix | L2375-2376 |
| Menu item icon | `_menuItemIcon_1fzcr_81`, `_menuItemContent_1fzcr_96` | Hardcoded on injected item | **hardcoded hash** | L2351-2352 |
| Menu divider | `[class*="_menuDivider_"]` | Fallback insertion point | prefix | L2390 |
| TTS menu item | `#tts-menu-item` | Native/stability unknown [I]; preferred insertion neighbour | id | L2362 |
| Sparkle trigger | `button[aria-label="Commands"]` | Opens command/sparkle panel | aria, good | L5027 |
| Sparkle panel | `ul[class*="_list_28u69_"]` | Command list; items have classes containing `_item_` and `Divider` | **hardcoded hash fragment** | L5012, L5043, L4882-4887 |
| Sparkle close | `button[aria-label="Close command panel"]` | Dismisses panel | aria | L4868 |

### 2.4 Editor / rendering technology

- Composer: **plain `<textarea>`** with a CSS-module class (`_chatTextarea_*`) [D] (L3131). No evidence of Quill/Lexical/ProseMirror/contenteditable in the JanitorAI half.
- Rendered messages: block markup with generated `css-*` classes; text lives in `<p>`, lists in `<ul><li>`, inline `<em>/<strong>/<code>` (L3976-4023). The extraction routine converts those back to markdown-ish text (`*em*`, `**strong**`, `` `code` ``, `• ` bullets) — useful evidence of what JanitorAI's renderer supports/emits.
- Message body layout [I]: direct children are a name container (`_nameContainer_*`) and a dynamic text container (first non-name `div`, L3983-3992).
- Message editing: an `_editPanel_*` subtree is inserted in the message wrapper while editing (L2409, L2453-2464). The editor element inside is not inspected by this script.

### 2.5 React interaction techniques

The script contains **no React internals**: no fiber walk, no `__reactProps`, no synthetic-event tricks, no native value setter, no `execCommand`. It interacts exclusively through DOM/events. Its React-survival patterns are:

1. **Copy native classes** for visual parity: menu item clones `firstMenuItem.className` (L2346-2348); sparkle buttons clone a native `button[class*="_item_"]` class list and strip `Divider` classes (L4881-4888); message buttons use the native `_controlPanelButton_prxth_8` class (L4760).
2. **Inject after the click that causes React to render**, with staged retries: click listener on `Commands` then `tryInjectSparkleList()` at 0/50/150 ms (L5026-5034); comment "React needs a frame to render the panel" (L5030). Popover and control panel use `MutationObserver` instead (L3391-3417, L4844-4858).
3. **Fight React re-enables**: while captions generate, set `sendBtn.disabled = true` and keep a `MutationObserver` on the `disabled` attribute that re-disables it if React enables it (L3435-3466).
4. **Assume re-render destroys injected nodes**, so re-inject on mutations, scroll and a 2 s interval (L4519-4602, L4608-4686). Galleries are rebuilt from history; duplicate guard by `img.src` (L4218-4228).
5. **Capture-phase event interception** to pre-empt the site handler: `document.addEventListener('click', …, true)` + `stopImmediatePropagation` for Send while screenshare capture is pending (L3088-3166); `keydown` capture for Enter (L3129-3165).
6. **No SPA navigation handling** — no `popstate`/route listener; the main observer root is found once with a 1 s retry (L4519-4524). [D] A rebuild gap in the rewrite framework.
7. **Global namespace pollution** marks active state: `window._imageGenLastActiveSwipes`, `window.imageGen*Timeout` (L788, L2479-2480, L4577-4596). Avoid copying.

### 2.6 Virtualisation, swipes, edit mode

- JanitorAI's chat list is a **Virtuoso** virtualised list [D — author comments at L4536/L741, plus the `virtuoso-*` testids]: "JanitorAI uses Virtuoso which removes DOM elements when scrolling" (L4536), "JanitorAI virtualizes messages, so messages that scroll out of view are removed" (L741). Dom nodes disappear when out of view; `data-index` is the stable identity. Any DOM overlay must be re-created on scroll (L4535-4549) and on mutation (L4551-4601).
- Swipes: bot messages with alternatives have `_botChoicesContainer_` containing a `_botChoicesSlider_` whose `style.transform` is `translateX(-N00%)`; active swipe index = `Math.round(Math.abs(N)/100)` (L855-883, L4027-4052, L4391-4422). Each swipe is an `li._messageDisplayWrapper_`. When the user replies, JanitorAI collapses the swipes (comment L684-685: "locks the current swipe as the only one (becomes swipe 0)"). The author wrote a consolidation routine for this (L687-837) but **never calls it** — grep shows exactly one occurrence. [D] Dead code; `cleanupOrphanedSwipes` is a settings ghost (L301, L689).
- "Message finished" heuristic: `_controlPanel_` present **and** `_editPanel_` absent (L4418-4419, L4464-4474). This is what drives auto-generation and manual button insertion.

### 2.7 Image / multimodal handling facts

- JanitorAI's internal message payload is **text-only** as far as this script can tell: the only way it found to inform the model is appending caption text to the string (L1024-1033). [I] Strong evidence no image-part field exists in the internal request at this vintage.
- No observed JanitorAI upload/media/CDN host, no `ella` reference, no image message parsing. The script never selects `img` elements on the JanitorAI page (unlike the Gemini half); every message image you see from it is one it created itself.
- Images are kept **outside** the conversation: base64 in IDB, metadata in GM storage, bound to `(chatId, messageIndex, swipeIndex)`, with a `visible` flag that gates caption injection (L904-929) and an `isUserMessage` flag because user messages have no swipes (L585, L912-913).
- Captions are generated with the user's own Gemini API key against `https://generativelanguage.googleapis.com/v1beta/models/<model>:generateContent` using `inline_data: {mime_type, data}` + a text prompt (L3567-3585). A model picker lists `gemini-3-flash-preview` … `gemma-3n-e2b-it` (L1966-1993). Key is stored in `localStorage` in clear text (L306-318, L2306) — a privacy/security anti-pattern to avoid (contrast our repo's security posture, [README.md:291-323](../../README.md)).
- Body/URL handling: the Gemini image URL is downloaded with `GM_xmlhttpRequest` (`responseType: "blob"` → `FileReader.readAsDataURL`) when "Save Images Locally (IndexedDB)" is on (L1612, L3508-3527, L3707-3718), because Gemini `googleusercontent` links expire.
- Broken-link reality: **without** local storage, history stores the raw Gemini URL and reinjection will show a broken image when the URL expires — the author's own reason for the IDB option (L1612).
- No image compression/resizing, no MIME validation, no size cap anywhere on the JanitorAI side. Screenshots can be full-monitor PNGs (L3289-3300).

### 2.8 Rate-limit and flow control

[D] There is **no rate limiting, no request queue, no backoff, no token/limit awareness**. What exists is de-duplication and debounce:

- Auto-gen dedupe keyed on `(text, status, messageIndex, swipeIndex)` (L4489-4495); 300 ms debounce on mutations (L4594-4596).
- Reinject debounce 200 ms (L4583-4590); scroll debounce 150 ms (L4541-4547); active-swipe tracking 500 ms (L4577-4580).
- Gemini image poll every 2 s + on visibility, one image per request, 120 s expectation timeout (L159-223).
- 600 ms delay before clicking Gemini send (L76-80); 10 ms double-write for the GM mailbox (L48-56).
- Caption generation is serialised only by disabling the send button while any caption is in flight (`captionGenerationCount`, L3424-3501); multiple staged images can still fire concurrent API calls (L2919-3002).

### 2.9 Absences, assumptions, and non-evidence

Do **not** read these as JanitorAI facts:
- Absence of upload endpoints in this script ≠ absence of a media API. It simply never needed one.
- The `generateAlpha` / `/messages` URL substrings are the only endpoint names known here; their full paths, methods, streaming format, response headers and error codes are not in the file. It never parses a response.
- `chatMessages` shape is observed only from the request body of that one endpoint; field semantics beyond `message`/`is_bot` are untouched and therefore invisible.
- The 1:1 `data-index ↔ chatMessages` mapping is an assumption (§2.2).
- `#tts-menu-item`, "Generation Settings", "Enhance msg", "Commands" strings are scraped UI text, not a spec.
- No CSP handling, no auth, no character/persona/lorebook, no chat list/profile route logic, no mobile-specific behaviour, no i18n.

### 2.10 Signs of JanitorAI native image support

[D] None in the script. The evidence points the other way:
- Its **entire attach UX is a workaround layered after the send**: stage → send → 150 ms later find the last user message → inject `<img>` + local history entry (L3028-3082).
- It inserts `Attach img` at the top of the composer popover, explicitly **before the native "Enhance msg"** item (L3223-3224) — i.e. the popover had no native image item at that time.
- Its model-informing mechanism is *text captions* (L1024-1033) — there was nothing resembling image parts in the internal request.
- It never reads or reacts to native images in messages (no `img` selectors on JanitorAI; the only per-message image handling is for its own injected galleries).
- Corroboration from our side (not from this file): [README.md:8](../../README.md) states the backend is text-only, and [janitorai-image-intake.user.js:103](../../janitorai-image-intake.user.js#L103) notes JanitorAI renders only its own `ella` CDN images while external links stay plain anchors. Zephyr's code doesn't mention `ella` at all — its images are independent of that CDN.

[I] Therefore, any native image support, if it appeared later, must be re-verified against the current live DOM/API; this file is evidence for the text-only era only.

---

## 3. Techniques worth adopting (knowledge/patterns; MIT, see §5)

### 3.1 Adopt — cross-tab GM-storage bridge (concept, hardened)

`GM_setValue` + `GM_addValueChangeListener` works as a cross-origin, cross-tab mailbox without `postMessage`/CORS, exactly the shape a future browser-side agent/bridge might need (L32-58, L144-156, L3608-3612).
Adopt the *pattern*, not the code: add a namespace prefix + version + correlation id + explicit timeout/error channel. The current implementation is a fire-and-forget global mailbox with no correlation between `SEND_MESSAGE` and `IMAGE_RESPONSE`, dead message types, and no cleanup. The "write null, wait 10 ms, write payload" trick (L48-56) is a pragmatic way to force listeners to fire on repeated/similar payloads — but it doubles write traffic and is racy under load; a monotonic sequence number in the payload is cleaner.

### 3.2 Adopt — expectation-window + visibility/poll fallback for background tabs

The Gemini host only acts while expecting an image (L159-169), with a 120 s timeout, and re-scans on `visibilitychange` at 100/500/1000 ms plus a 2 s poll because background timers are throttled (L198-223). For any cross-tab or async renderer in our rewrite (e.g. waiting for a JanitorAI re-render or a bridge response), this "expectation window + visibility rescan + low-frequency poll" triple is robust and cheap.
Do not copy the unbounded global `img` scan: it is not scoped to a generation container and can pick up any large new image. A mutation-scoped query (or a specific result container) is safer.

### 3.3 Adopt — page-context hook + event bridge

Injecting a `<script>` with a stringified function is proven viable on both sites (Zephyr L947-1091; ours [janitorai-image-intake.user.js:687-805](../../janitorai-image-intake.user.js#L687-L805)). Zephyr's additions worth considering:
- request/response event handshake with a **500 ms timeout fallback** so the page hook never hangs a request (L968-980);
- only rewrite the body when data exists, otherwise pass the original call through untouched (`originalFetch.apply(this, args)`, L1083);
- wrap the whole hook in try/catch so a bug never breaks the page.
Our own hook already improves on this with generation/nonce guards and fetch+XHR coverage — keep that. Zephyr's version shows we are right to guard stale hooks: any injected wrapper must become a no-op if a newer generation installed (theirs has no such guard; ours does).

### 3.4 Adopt — selector & resilience patterns

- Prefer **testids** (`virtuoso-item-list`, `virtuoso-scroller`) and **aria-labels** (`Send`, `Commands`, `Close command panel`); fall back to CSS-module **prefix** matching (`[class^="_messageBody_"]`) which survives hash churn.
- Treat `data-index` as the canonical message identity; treat `_botChoicesContainer_` presence as "has swipes", `_controlPanel_` as "finished", `_editPanel_` as "editing".
- Keep a **fallback chain** for UI mount points: preferred native neighbour → known text label → divider → append (L2357-2396 is a nice concrete example of a 3-level insertion fallback).
- Mirror native class names for visual consistency, but copy them at runtime from a live native node (L2346-2348, L4881-4888) rather than hardcoding (see W2).

### 3.5 Adopt — reinjection/idempotency for virtualised lists

A persisted per-message overlay must be rebuildable from metadata and **idempotent**: scan visible `data-index` rows, rebuild only missing galleries, duplicate-guard (L4608-4686, L4218-4228), re-run on scroll/mutation with debounce, and never trust a signature cached across re-renders. Our renderer already does the self-healing variant ([janitorai-image-intake.user.js:398-426](../../janitorai-image-intake.user.js#L398-L426)); Zephyr's history model adds the useful bit: *persist the overlay's content* (messageIndex+swipeIndex+image+caption) so it can be re-created after reload, not just re-derived from message text.

### 3.6 Adopt — per-message action panel + swipe-aware gallery

The `_controlPanel_` is the natural home for per-message actions (generate/upload/open history). The gallery shows how to bind content to `(messageIndex, swipeIndex)`, show only the active swipe's content, and offer per-image toggles (visibility of its caption to the model) (L4162-4389). For the future "AI agent that edits chats", this is the same coordinate system an agent would need.
Caveat: generated images attached to a swipe are dropped when JanitorAI consolidates swipes; Zephyr's cleanup is dead code (L687-837). If we implement swipe-bound artifacts, implement consolidation properly and test it.

### 3.7 Adopt — upload/UX staging patterns

- Hidden `<input type=file>` + click-through, image preview strip above the composer, remove button, "add more" tile (L2813-2917).
- Save button disabled/glow state while an async caption is pending, with a counter and a MutationObserver to keep it disabled against React (L3426-3501).
- Review modal Accept/Regenerate/Discard before an externally generated image lands (L3615-3699) — good for "agent proposes, user approves" flows.
- Graceful "discard ⇒ clean up stored blob" behaviour (L3741-3760).
- IndexedDB for binaries + lightweight references in the metadata store (L326-433) — adopt this split; it is exactly what our rewrite will need if it caches generated/proposed images per chat.
- Caption visibility toggle (eye icon) is a clean UX for "what the model is allowed to know" (L4246-4268) — conceptually useful even in our real-multimodal world (e.g. per-image "include in prompt" toggles).

### 3.8 Adopt with care — auto-generation trigger logic

Message-finished detection by control panel, text extraction, dedupe tuple, trigger-word filter, optional user-message generation (L4433-4517) is a decent blueprint for any "on new message" automation. But it is polling-dom based, has no in-flight guard beyond dedupe, and no rate limit.

### 3.9 Warts and pitfalls (do not copy)

| # | Problem | Evidence |
|---|---|---|
| W1 | Caption sidecar pretends image was sent; model blind without API key; user-message captions only reach model on the next turn | L1024-1033, L3028-3082 |
| W2 | Hardcoded CSS-module hashes break on every JanitorAI rebuild: `_menuItemIcon_1fzcr_81`, `_menuItemContent_1fzcr_96`, `_controlPanelButton_prxth_8`, `ul[class*="_list_28u69_"]` | L2351-2352, L4760, L4788, L5012 |
| W3 | Dead code/settings: `consolidateSwipesInHistory` never called; `cleanupOrphanedSwipes` config no-op; `loadHistoryOnPageLoad` read but never gating anything (comment admits it) | L687-837, L301/689, L2077/4610 |
| W4 | Dead protocol types (`SET_TEXT`, `PING_GEMINI`, `GEMINI_PONG`, `TEXT_SENT`, `REQUEST_IMAGE`, `ERROR`) and no consumer for `GEMINI_READY` | L35-43 vs L228, L3609, L3971 |
| W5 | No correlation between generation request and image response; no client timeout; overlapping requests can cross-attach | L146-156, L188, L3505, L3958-3972 |
| W6 | Duplicated attach/screenshare surfaces (composer popover + sparkle panel) with patched state sync (`updateAttachButtonState` reassignment) and a module-level function-var patch | L5004-5009 |
| W7 | Race-prone post-send attach: click → 50 ms → send → 150 ms → "last user message" guess; can bind to the wrong message if render lags | L3120-3125, L3040-3043, L3004-3026 |
| W8 | Secrets in `localStorage` (Gemini API key) and history readable by any page script | L306-318 |
| W9 | Global `window.*` state instead of module scope; version mismatch 2.6.1 vs 2.5.0 | L254, L788, L2479, L4577 |
| W10 | No SPA chat navigation handling; observers bound to the first chat container | L442-450, L4519-4524 |
| W11 | No `@connect` for `GM_xmlhttpRequest` download of `googleusercontent.com`; strict managers may refuse the IDB download path (failure is caught and falls back to the expiring URL) | L1-19, L3508-3527 |
| W12 | No compression/MIME/size validation for screenshots/uploads; full-monitor PNGs are stored as-is | L3289-3300, L405-433 |
| W13 | Capture-phase `stopImmediatePropagation` on Send may fight other extensions/scripts (including our send guard) | L3097-3099, L3137-3139 |
| W14 | Auto-gen can re-trigger on text edits/swipe changes; no cooldown, no in-flight marker | L4489-4496, L4594-4596 |
| W15 | `@grant`s declared but unused (`GM_deleteValue`, `GM_addStyle`); i18n/hardcoded English strings | L13, L16 |
| W16 | No unload cleanup (observers, intervals, streams, media objects) — page lives long, state accumulates | whole file; cf. L220-222 |

---

## 4. Comparison with our project

Baseline: [janitorai-image-intake.user.js](../../janitorai-image-intake.user.js) (our side) + [zen-cors-proxy.py](../../zen-cors-proxy.py) (bridge). Zephyr = reference.

### 4.1 Feature table

| Dimension | Zephyr v2.6.1 | Our userscript + bridge | Verdict |
|---|---|---|---|
| Meaning of "send image to chat" | Local DOM overlay after send; no data leaves the browser; model sees caption text only (L1024-1033, L3028-3082) | Markdown `![name](url)` inserted into the message text; bridge rewrites it to OpenAI `image_url` parts **before** upstream ([README.md:177-191](../../README.md); [zen-cors-proxy.py:517-664](../../zen-cors-proxy.py#L517-L664)) | **Ours is real multimodal; Zephyr is cosmetic** |
| Where images live | IndexedDB (`ImageGenDB`) + GM history per chat; Gemini URLs expire without local copy (L326-433, L1612) | On our server (`POST /img/upload` → `/img/<id>.<ext>`, [zen-cors-proxy.py:1295-1365](../../zen-cors-proxy.py#L1295-L1365)); immutable URLs; no local cache | Ours durable/cross-device; Zephyr per-browser |
| Upload destination | None (Gemini-generated image URL or local file) | User-owned bridge, optional token + owner-key binding ([README.md:203-233](../../README.md)) | Ours |
| Generation | Yes: remote consumer Gemini tab via GM mailbox (L3503-3612, L3940-3972) | No | **Zephyr gap we may fill later** |
| Screenshare | Yes: one screenshot on send via getDisplayMedia (L3230-3417) | No | Zephyr gap |
| Auto-generation / trigger words | Yes (L4424-4517) | No | optional future |
| Captioning | Yes, via user's Gemini API key; captions injected as text (L3530-3605, L845-1095) | No captions needed — model gets pixels | Avoid captioning-as-send; captioning could still be useful metadata |
| Editor integration | None on JanitorAI; staged images only attach after send (L3004-3082) | Native-setter insertion into `<textarea>` at caret, handles `ql-editor` fallback and message-edit textareas ([janitorai-image-intake.user.js:438-503](../../janitorai-image-intake.user.js#L438-L503)) | Ours |
| UI placement | 5 native surfaces + modal + per-message gallery (L2332-2397, L3169-3417, L4729-5057, L4162-4389) | 3-button fixed cluster top-right + bottom sheet + in-message previews ([janitorai-image-intake.user.js:1076-1262](../../janitorai-image-intake.user.js#L1076-L1262)) | Ours is coherent; Zephyr richer but scattered |
| Settings | 7-section modal, ~20 fields, `localStorage` (L1544-2326) | 2 toggles + Advanced (base/token/test/log) in a sheet, GM storage ([janitorai-image-intake.user.js:1139-1262](../../janitorai-image-intake.user.js#L1139-L1262)) | Different scope; adopt "review modal" not "settings kitchen sink" |
| Hosting/bridge discovery | No bridge; requires a Gemini tab (manual provider choice) (L1638-1705) | Zero-config bridge learning (nonce-signed sniffer, host allowlist, `/healthz` verify, pinning; `localStorage` scan) ([janitorai-image-intake.user.js:687-937](../../janitorai-image-intake.user.js#L687-L937)) | Ours is stronger and safer |
| Auth/session handling | None; relies on page fetch (L1048-1084) | Observes page `Authorization` in page context to bind the bridge (never persists/logs the key) ([janitorai-image-intake.user.js:727-749](../../janitorai-image-intake.user.js#L727-L749), [:930-937](../../janitorai-image-intake.user.js#L930-L937)) | Ours deliberately deeper |
| Persistence | Per-chat GM metadata + IDB binaries; migration logic (L326-679) | Settings in GM; blob URL preview cache; no per-chat image cache | Borrow IDB-per-chat if we add generation/history |
| Permissions | `GM_setValue/getValue/deleteValue/addValueChangeListener/xmlhttpRequest/addStyle`; `@match` 2 sites (L10-16) | `GM_setValue/getValue/xmlhttpRequest/GM_info`; `@connect *`; `@match janitorai.com/*` (L11-22) | Both broad; Zephyr's grants partly unused |
| Robustness | Many observers + reinjection, but hash-hardcoded bits, races, no route handling (W1-W16) | Idempotent self-healing renderer, tolerant selectors, circuit breaker, message-edit exclusion, 2 s fallback scan ([janitorai-image-intake.user.js:293-433](../../janitorai-image-intake.user.js#L293-L433)) | Ours for renderer; Zephyr shows the per-chat persistence gap |
| Mobile | Desktop-ish modal 700 px, CSS exists but no safe-area/bottom-sheet; attach buttons in composer popover | Explicit mobile: 44 px targets, safe-area insets, bottom sheet ([janitorai-image-intake.user.js:1267-1421](../../janitorai-image-intake.user.js#L1267-L1421)) | Ours |
| Self-update | GreasyFork `@downloadURL`/`@updateURL` (L17-18) | GitHub raw `@updateURL`/`@downloadURL` ([janitorai-image-intake.user.js:16-17](../../janitorai-image-intake.user.js#L16-L17)) | Equivalent |
| License | MIT, `@author ZephyrThePink`, GreasyFork 561922 | MIT, `@author Arthur + Pi` | Compatible; attribution needed if code copies |

### 4.2 What our rewrite should learn

**Adopt (knowledge):**
1. **Chat request knowledge**: JanitorAI's internal generation POST uses `chatMessages[i].message` / `.is_bot` (L987-1033, L1062). Our bridge sees the *upstream* OpenAI shape, not this one. A future agent/framework that wants to *edit* chats will likely need to model both: the JAI internal shape and the upstream shape. This file gives the only inside view we have of the former.
2. **DOM map seed**: the selector table in §2.3 is a ready-made seed for the planned "map/override JanitorAI DOM+API" layer, including the stability ranking (testid > aria > class-prefix > hardcoded hash).
3. **Virtualised-list + swipes contract**: `data-index` identity, swipe index from `translateX`, `_controlPanel_` as finished-state, `_editPanel_` as editing. Our renderer already re-scans; add the *persisted per-chat metadata* (messageIndex/swipeIndex/content/caption) if we ever persist artifacts.
4. **Per-message control panel** as the UI integration point for new actions (future AI-agent "suggest edit / regenerate / attach" buttons) — rather than only the fixed header cluster.
5. **Review-before-apply modal** for anything an AI proposes (generated image, edited message) — cheap and valuable for the future agent.
6. **Cross-tab GM mailbox** if a browser-side helper ever needs to drive another tab (e.g. a scratch Gemini/other model tab); adopt with correlation ids and timeouts.
7. **IndexedDB + metadata split** for binary artifacts with lightweight references; cleanup on delete/discard.
8. **Fallback-chain insertion** (preferred neighbour → label match → divider → append) and runtime class mirroring for native-looking integrations.
9. **Expectation window + visibility/poll** for rendering waits in background tabs.
10. **Coexistence convention**: announcing a script registry/z-index/shared wrappers is a reasonable pattern if the owner keeps multiple companions; our rewrite could define a cleaner namespaced registry.

**Avoid (deliberately):**
1. **Fake "sent image"** — never paint an image as sent while the model is blind. Our bridge's real-parts path is the product; if a fallback is ever needed, label it explicitly (e.g. "caption-only") instead of silently overlaying.
2. **Post-send attach races** — for our rewrite, prefer pre-send insertion into the message text (we already do), or a proper pending-attachment queue tied to a request/response correlation, not a 150 ms timer.
3. **Hardcoded CSS-module hashes** anywhere in the framework; centralise selector definitions with prefix/testid/aria fallbacks and a single place to update.
4. **Multiple duplicate injection surfaces** — one attach entry point, one settings entry point.
5. **Secrets in `localStorage`**; keep our write-only token field and GM-storage pattern ([janitorai-image-intake.user.js:1183-1186](../../janitorai-image-intake.user.js#L1183-L1186)).
6. **Capture-phase `stopImmediatePropagation` on Send** as a general trick — it collides with our existing send guard and other scripts; if needed, use a narrower, cooperative guard.
7. **Dead settings/dead code** — every option in the settings sheet must be wired and tested (our render smoke test is a good place to enforce this).
8. **No route-change handling** — our renderer already gates on URL+editor; the rewrite must add a route listener and re-bootstrap observers on SPA navigation.
9. **Global `window.*` state and a thousand console logs** — the file is chatty (`console.log` on nearly every path); the rewrite should have levelled logging (our `debugLog` toggle is the right direction).
10. **Dependence on a second site (gemini.google.com)** for a core feature — brittle, ToS-sensitive, and unrequestable by our bridge; if generation is ever wanted, prefer a server-side provider in the Rust bridge.

### 4.3 Anything that changes our plan

- **No native image/media pipeline to chase.** Zephyr confirms the text-only era; our bridge-level `image_url` conversion remains the correct architecture. No reason to build a JanitorAI media-library uploader.
- **Two payload shapes to model.** Add `chatMessages[{message,is_bot}]` (JAI internal) alongside our existing OpenAI `messages[{role,content}]` transform. If the future agent drives the JAI UI/endpoint, this shape is the entry point. (Don't build against it blind: it is observed from one third-party hook, not documented; verify live before coding.)
- **Per-message UI mount point identified.** `_controlPanel_` is the natural place for future per-message actions; `_popoverList_`/sparkle are native composer menus. The rewrite's UI framework should define slots for these, not hardcode one header cluster.
- **Persistence gap in ours.** For generation/history features, adopt IDB + per-chat metadata; current script has no image cache at all. If we add a "recent images" picker, that's the pattern.
- **Selector fragility is a first-class design problem.** Different hash suffixes in Zephyr (`1fzcr`, `prxth`, `28u69`) show JanitorAI's CSS-module chunks change independently; the DOM map layer must be data-driven (testid/aria/prefix/regex + fallback), never hardcoded full hashes.
- **Caption-sidecar is a possible emergency degradation mode** (if a user points JanitorAI at a non-vision provider), but only if clearly labelled; not a substitute for the bridge.
- **Do not copy send-button interception mechanics.** Our send guard and Zephyr's screenshare intercept both capture+stop Send; if both are installed they can interfere. Keep our guard narrow and document coexistence.

---

## 5. Licensing & attribution note

### 5.1 Header/license, quoted (L1-19, verbatim excerpt)

```js
// ==UserScript==
// @name         JanitorAI: Send Images + Image Generation + Screenshare
// @namespace    http://tampermonkey.net/
// @version      2.6.1
// @license      MIT
// @description  Send images to JanitorAI bots and generate images!. Includes Screenshare support.
// @author       ZephyrThePink (ZephyrThePink on Discord)
// @match        https://gemini.google.com/app/*
// @match        https://janitorai.com/chats/*
// @icon         https://www.google.com/s2/favicons?sz=64&domain=janitorai.com
// @grant        GM_setValue
// @grant        GM_getValue
// @grant        GM_deleteValue
// @grant        GM_addValueChangeListener
// @grant        GM_xmlhttpRequest
// @grant        GM_addStyle
// @downloadURL https://update.greasyfork.org/scripts/561922/JanitorAI%3A%20Send%20Images%20%2B%20Image%20Generation%20%2B%20Screenshare.user.js
// @updateURL https://update.greasyfork.org/scripts/561922/JanitorAI%3A%20Send%20Images%20%2B%20Image%20Generation%20%2B%20Screenshare.meta.js
// ==/UserScript==
```

There is **no full MIT license text and no explicit `Copyright (c) <year> <holder>` line inside the file** — only `@license MIT` and `@author ZephyrThePink`. The source of record for the script and its declared license is GreasyFork script **561922**.

### 5.2 Implications for our repo (MIT, [LICENSE](../../LICENSE))

- **Knowledge-only is the safe default and the recommendation of this doc.** Facts and functional ideas are generally not protected by copyright; the concrete expression (code, comments, structure) is. This is a practical engineering note, not legal advice.
- This file is **gitignored on purpose**: [.gitignore:15-16](../../.gitignore) says "Third-party reference script (ZephyrThePink, GreasyFork #561922) — not ours". This doc must not be used to vendor or re-host the script; do not un-ignore it, do not paste it into the repo, do not copy its CSS (a large creative expression, L1101-1520, L2502-2730), its HTML strings, or its settings modal markup.
- **If the owner explicitly chooses to reuse code (MIT permits it):**
  - Keep the whole project MIT-compatible (ours already is).
  - Add attribution in the copied source file/header and in a `THIRD_PARTY_NOTICES`/README section, preserving the copyright + permission notice: credit **ZephyrThePink**, title **"JanitorAI: Send Images + Image Generation + Screenshare" v2.6.1**, license **MIT**, source **GreasyFork #561922** (and its `@downloadURL`).
  - Include the full MIT license text for the reused portions (the upstream file doesn't carry it, so reconstruct it from the MIT template and state the source/version).
  - Do not imply endorsement; keep our own code clearly separated and document what was adapted vs. reimplemented.
- **What this doc deliberately does not do:** it does not reproduce the script's implementation; code snippets are limited to metadata and short behavioural quotes with line refs, for analysis. Even so, treat the doc as analysis of a third-party work, not as a source file.
- **If in doubt:** reimplement from the *facts* in §2 and the *patterns* in §3. Most of the value here is JanitorAI intelligence, not the code — and our architecture (bridge + real multimodal parts) already supersedes the script's central mechanism.

---

## Appendix A — one-page cheat sheet (for the DOM/API framework)

```
Chat:      [class^="_messagesMain_"]                                  (root)
Rows:      [data-testid="virtuoso-item-list"] > div[data-index]       (data-index = message index)
Scroller:  [data-testid="virtuoso-scroller"]
Swipe:     [class^="_botChoicesContainer_"] > [class^="_botChoicesSlider_"]
           active = round(abs(parseFloat(translateX(N%)))/100)
Wrapper:   li[class^="_messageDisplayWrapper_"]                       (per swipe)
Body:      [class^="_messageBody_"]  (children: [class*="_nameContainer_"], text div)
Bot:       [class^="_nameIcon_"] present
Finished:  [class^="_controlPanel_"] present AND [class^="_editPanel_"] absent
Editing:   [class^="_editPanel_"] present
Composer:  [class*="_chatInputInner_"] > textarea[class*="_chatTextarea_"]
Send:      button[aria-label="Send"]
Popover:   [class*="_popoverList_"]      (native: "Enhance msg")
Menu:      [class^="_menuList_"] / [class^="_menuItem_"] / span[class*="_menuItemContent_"]
           native labels seen: "Generation Settings", item id "#tts-menu-item"
Sparkle:   trigger button[aria-label="Commands"]; panel ul[class*="_list_28u69_"]
           close button[aria-label="Close command panel"]
Internal request (observed): POST, URL contains "generateAlpha" or "/messages",
  JSON body { chatMessages: [ { message: string, is_bot: bool, ... } ], ... }
  (index maps to DOM data-index [I]); no upload/media API observed.
```

All `L###` refs above point into [zephyr_send_images.user.js](../../zephyr_send_images.user.js); the JanitorAI facts are [D] unless marked [I].
