# `janitorai-image-intake.user.js` — exploration, UX audit, and rewrite plan

**Scope:** read-only inventory and redesign notes for the Tampermonkey companion script in this repo. This document was produced without modifying source files; only this file was added.
**Snapshot:** `janitorai-image-intake.user.js` v1.9.3, 1455 lines, single IIFE; repo HEAD `f21c241`; bridge `zen-cors-proxy.py` v2.9 (1556 lines).
**Tests seen/run:** `npm run test:render` → **52 passed, 0 failed** (see §7.1).

**Reference convention.** Line references are to `janitorai-image-intake.user.js` unless prefixed:
- `proxy:NNN` → `zen-cors-proxy.py`
- `zephyr:NNN` → `zephyr_send_images.user.js` (third-party reference script present in the workspace, gitignored; **not ours**, likely stale)
- `test:NNN` → `test_render_smoke.js`
- `README:NNN`, `CHANGELOG:NNN`, `AUDIT:NNN` → the corresponding markdown files.

**Confidence tags used throughout**

| Tag | Meaning |
|---|---|
| `[C]` | Certain: directly verified in repo code at the cited lines. |
| `[T]` | Third-party evidence: only in `zephyr_send_images.user.js` or public userscripts; useful hint, unverified for today's JanitorAI. |
| `[S]` | From the owner's screenshot description in the brief; screenshot itself is not in the repo. |
| `[G]` | Guess / design assumption that needs a live-DOM check before relying on it. |

---

## Table of contents

1. [Architecture map](#1-architecture-map)
2. [JanitorAI DOM and site assumptions inventory](#2-janitorai-dom-and-site-assumptions-inventory)
3. [UX audit of the current UI](#3-ux-audit-of-the-current-ui)
4. [Concrete design proposal: composer-first UI](#4-concrete-design-proposal-composer-first-ui)
5. [Framework extraction plan](#5-framework-extraction-plan)
6. [Test gaps and recommendations](#6-test-gaps-and-recommendations)
7. [Appendix: verification log, open questions, references](#7-appendix)

---

## 1. Architecture map

### 1.1 At a glance

| Property | Value | Evidence |
|---|---|---|
| Distribution | one userscript file, no build step, no modules, no dependencies | `:1-21`, `:47-1455` |
| Userscript manager contract | `@grant GM_setValue/GM_getValue/GM_xmlhttpRequest/GM_info`, `@connect *`, `@run-at document-idle`, `@noframes` | `:14-20` |
| Site scope | `janitorai.com` and subdomains, re-checked at runtime | `:12-13`, `:50` |
| Entry | IIFE, strict mode, host gate, then boot | `:47-50`, `:1450-1454` |
| Persistent store | exactly one GM key: `settings` (JSON) | `:69`, `:72` |
| Layers | (a) DOM renderer + editor helpers, (b) bridge HTTP client + token/binding, (c) page-context transport hook + bridge discovery, (d) fixed-position UI (cluster/sheet/toasts/lightbox/drop overlay), (e) schedulers | see §1.2 |
| External contract | bridge `/healthz`, `/img/token`, `/img/upload`; chat request interception; page `Authorization` header observation | §2.6, §1.6.10-11 |
| Code shape | ~1 455 lines; largest functions `reapplyPageHooks` (`:687-805`), `injectPreviews` (`:293-382`), `injectCss` (`:1267-1426`), `buildSheet` (`:1143-1213`) | measured |

### 1.2 Module inventory

Every numbered subsystem below is a comment-delimited block in the file. "Calls" lists the dominant outbound calls; the full graph is §1.3.

| # | Subsystem | Lines | Key symbols | What it does | Calls |
|---|---|---|---|---|---|
| 0 | Metadata + host gate | `:1-53` | `TAG`, `CSS_PREFIX` | TM metadata block (with a stale setup comment `:42-44`), `janitorai.com` hostname gate, CSS class namespace `ji-` | — |
| 1 | Settings state | `:55-73` | `DEFAULTS`, `settings`, `saveSettings`, `dlog` | Loads one JSON blob from GM storage into a flat object; adds defaults; writes whole object; debug logger | `GM_getValue`, `GM_setValue` |
| 2 | URL/image detection | `:75-108` | `MESSAGE_SEL`, `IMG_MD_RE`, `IMG_BARE_RE`, `isImgUrl`, `extractFromText`, `alreadyDisplayed` | Regex extraction of markdown image links / bare image URLs, chat-row selector, "site already renders this URL" check | — |
| 3 | Preview fetching | `:110-259` | `blobUrlCache`, `isPrivateHost`, `isBridgeHost`, `loadPreviewViaGM`, `failedUrls`, `startPreviewLoad`, `buildPreviewAnchor`, `isOurRow` | For each preview: plain `<img>` for ordinary hosts, privileged `GM_xmlhttpRequest` + blob URL for bridge/ngrok hosts; size/content-type/private-host guards; success hides the original link, failure restores it | `GM_xmlhttpRequest`, `URL.createObjectURL` |
| 4 | Lightbox | `:261-288` | `lightboxEl`, `openLightbox` | One reused fixed overlay; close on click or Escape | document keydown |
| 5 | Renderer injection + self-heal | `:289-433` | `injectPreviews`, `doneUrls`, `isChatPage`, `scanMessages`, `queueScan` | Per-message DOM rewriting: anchor-driven figures, bare-URL row, orphan cleanup; chat-page gate; debounced full scan | modules 3, 4; DOM |
| 6 | Editor helpers | `:435-503` | `EDITOR_SEL`, `SEND_SEL`, `lastBindFailAt`, `findEditor`, `findMsgEditEl`, `insertAtCursor`, `insertIntoEditor` | Finds composer / message-edit editor / send button; inserts text at caret (textarea) or appends (Quill/contenteditable) | DOM |
| 7 | Bridge HTTP client | `:505-547` | `bridgeBase`, `gmFetch`, `looksLikeNgrokInterstitial`, `parseJsonSafe` | All bridge traffic via `GM_xmlhttpRequest` (page `fetch` only as fallback); adds `ngrok-skip-browser-warning: 1`; 45 s timeout | `GM_xmlhttpRequest`, `fetch` |
| 8 | Token discovery / device binding | `:549-621` | `lastKey`, `lastKeyProbeAt`, `tryAutoBind`, `ensureUploadToken` | Fetches `/img/token` (open store → `auth: disabled`; token mode → token; owner-key probe binds this device); retry-once on 403 | module 7 |
| 9 | Upload | `:623-653` | `fileToBase64`, `uploadToBridge` | JSON+base64 POST `/img/upload` with optional `X-Upload-Token`; maps 401/HTML-interstitial/other failures to error codes; absolutizes relative URLs | module 7 |
| 10 | Toast | `:655-662` | `toast` | Creates one fixed centered div, fades after 2.6 s, removes after 3.1 s; no queue/stack management | DOM |
| 11 | Page-hook injection | `:664-805` | `randomNonce`, `sniffNonce`, `hookGen`, `reapplyPageHooks` | Builds an inline `<script>` in MAIN world that wraps `window.fetch` and `XMLHttpRequest.open/setRequestHeader`, emits nonce-signed `ji-bridge-url` / `ji-observed-key` events, and optionally rewrites chat calls to `X-Zen-Forward-Origin` forwarding | DOM script injection, `CustomEvent` |
| 12 | Bridge learning / trust | `:807-937` | `trustedBridgeHost`, `verifyBridge`, `learnBridgeFromUrl`, `healLearnedBridge`, `scanLocalStorageForBridge`, two `window` listeners | Candidate host allowlist, `/healthz` proof, pinning, boot-time healing, localStorage fallback, event validation | module 7 |
| 13 | Attach flow + hidden file input | `:939-1007` | `attachFile`, `fileInput`, `ensureFileInput` | Token ensure → upload → token-rotated retry → insert markdown; one hidden `<input type=file accept="image/*">` (single file) | modules 6, 8, 9, 10 |
| 14 | Drag & drop | `:1009-1074` | `dragDepth`, `dragTypes`, `dragDroppable`, `dropOverlay`, `bindDragDrop` | Document-level dragenter/over/dragleave/drop; dashed overlay; image files or `text/uri-list`; non-image drops left to the page | modules 6, 13, 10 |
| 15 | Button cluster | `:1076-1088`, `:1113-1137` | `makeIconBtn`, `ensureCluster` | Fixed top-right, three circular emoji buttons: attach (`📎`), paste URL (`🔗`), settings (`🖼`); only on chat pages | modules 6, 13, 15b |
| 15b | Send guard | `:1090-1111` | `guardSendButtons` | After a *binding-only* upload failure, capture-phase intercepts send-button click for 45 s and asks `window.confirm` before a text-only send | module 6 |
| 16 | Settings sheet | `:1139-1262` | `sheetEl`, `buildSheet`, `testBridge`, `refreshSheetStatus`, `openSheet` | Hidden-at-boot bottom sheet / desktop panel: status line, debug + forward toggles, Advanced (bridge base, write-only token, Save, Test), Close, long hint | module 7 |
| 17 | CSS | `:1264-1426` | `injectCss` | One `<style>` in `<head>`; hardcoded dark palette, fixed coordinates, z-index ladder `2147482000–2147483700`, one 720 px breakpoint | DOM |
| 18 | Boot + schedulers | `:1428-1455` | `boot` | Wires everything, then MutationObserver on `document.body` and a 2 s interval that both re-run `queueScan`, `ensureCluster`, `guardSendButtons` | all |

### 1.3 Call graph

```mermaid
graph TD
  BOOT["boot() :1431"] --> CSS["injectCss() :1267"]
  BOOT --> HOOKS["reapplyPageHooks() :687"]
  BOOT --> HEAL["healLearnedBridge() :879"]
  BOOT --> LS["scanLocalStorageForBridge() :898"]
  BOOT --> SHEET["buildSheet() :1143"]
  BOOT --> CLUSTER["ensureCluster() :1113"]
  BOOT --> SCAN["scanMessages() :398"]
  BOOT --> QSCAN["queueScan() :429"]
  BOOT --> DD["bindDragDrop() :1037"]
  BOOT --> MO["MutationObserver + 2s interval :1442-1445"]

  MO --> QSCAN
  MO --> CLUSTER
  MO --> GUARD["guardSendButtons() :1093"]
  QSCAN --> SCAN
  SCAN --> ISPAGE["isChatPage() :394"]
  ISPAGE --> FINDED["findEditor() :445"]
  SCAN --> INJ["injectPreviews() :293"]
  INJ --> BUILD["buildPreviewAnchor() :232"]
  INJ --> START["startPreviewLoad() :201"]
  START --> LOAD["loadPreviewViaGM() :137"]
  LOAD --> GMX["GM_xmlhttpRequest"]
  BUILD --> LB["openLightbox() :266"]

  CLUSTER --> ATTACH["attachFile() :949"]
  ATTACH --> ENSURE["ensureUploadToken() :589"]
  ATTACH --> UPLOAD["uploadToBridge() :632"]
  ENSURE --> AUTO["tryAutoBind() :559"]
  UPLOAD --> GM["gmFetch() :518"]
  ATTACH --> INSERT["insertIntoEditor() :483"]
  INSERT --> FINDED
  INSERT --> FINDEDIT["findMsgEditEl() :456"]
  INSERT --> CARET["insertAtCursor() :470"]

  DD --> ATTACH
  DD --> INSERT
  GUARD --> FINDED

  HOOKS -. "MAIN-world fetch/XHR wrappers" .-> EVT1["CustomEvent ji-bridge-url"]
  HOOKS -. "Authorization observation" .-> EVT2["CustomEvent ji-observed-key"]
  EVT1 --> LEARN["learnBridgeFromUrl() :838"]
  EVT2 --> AUTO
  LEARN --> VERIFY["verifyBridge() :825"]
  VERIFY --> GM
  LEARN --> HOOKS
  LEARN --> ENSURE
  HEAL --> VERIFY
  HEAL --> LS
  LS --> LEARN
```

Compressed hot paths:

- **Render path:** `MutationObserver|2s timer → queueScan (250 ms debounce) → scanMessages → for each message row → injectPreviews → per-anchor row + startPreviewLoad → GM fetch → blob → load event → hide source link`.
- **Attach path:** `📎 click | drop → attachFile → ensureUploadToken (maybe owner-key probe) → uploadToBridge → insertIntoEditor → findMsgEditEl/findEditor → insertAtCursor/append → toast`.
- **Learn path:** `page fetch/XHR → injected wrapper → CustomEvent(nonce) → window listener → learnBridgeFromUrl → host allowlist → /healthz → pin + save → reapplyPageHooks → ensureUploadToken → toast`.

### 1.4 Boot sequence

1. Script injected by Tampermonkey at `document-idle` (`:19`); IIFE runs, host gate (`:50`), settings loaded (`:67-71`).
2. `DOMContentLoaded` or immediate `boot()` (`:1450-1454`).
3. `injectCss()` — one `<style>` in `document.head` (`:1432`).
4. `reapplyPageHooks()` — generation 1, fresh nonce, inline MAIN-world script that wraps fetch/XHR and sets `window.__ji_gen = 1` (`:1433`, `:687-805`).
5. `healLearnedBridge()` — async `/healthz` re-check of a previously learned base (`:1434`, `:879-896`).
6. `scanLocalStorageForBridge()` — only if no base and not manual (`:1435`, `:898-914`).
7. `buildSheet()` — the settings sheet is built and attached to `<body>` **hidden, at every boot**, including its input handlers (`:1436`, `:1143-1213`).
8. `ensureCluster()` — if `isChatPage()` (chat URL **and** editor exists) creates the three-button cluster (`:1437`, `:1113-1137`).
9. `scanMessages()` + `queueScan()` — first render pass (`:1438-1439`).
10. `bindDragDrop()` — document listeners (`:1441`).
11. `MutationObserver(document.body, {childList:true, subtree:true})` → `queueScan`, `ensureCluster`, `guardSendButtons`; plus `setInterval(..., 2000)` with the same three (`:1442-1445`).
12. Version log (`:1446-1447`).
13. Async follow-ups: heal verdict may forget/re-pin and reapply hooks; learn events may arrive later; token fetch may bind and toast.

**Important boot consequence:** because `@run-at document-idle` (`:19`), the transport hook is installed *after* JanitorAI may already have captured a `fetch` reference. Requests made before boot are never observed, so first-time bridge learning needs a post-boot chat request (hence the README's "send one chat message" story). A framework should move the tap to `document-start` (§5.6).

### 1.5 State inventory

**Persisted: `GM_setValue('settings', JSON.stringify(settings))` (`:72`) — a single flat object, no schema version, no migration.**

| Key | Default | Writer(s) | Reader(s) | Meaning |
|---|---|---|---|---|
| `debugLog` | `false` (`:59`) | sheet toggle (`:1202`) | `dlog` (`:73`) | Verbose console logging |
| `bridgeBase` | `''` (`:60`) | learn (`:863`), heal clears (`:888`), sheet save (`:1189`) | almost everywhere (`:131`, `:692`, `:844`, `:1182`, ...) | Bridge origin; learned or manual |
| `bridgeManual` | `false` (`:61`) | sheet save (`:1190`) | learn (`:839`), heal (`:880`), localStorage scan (`:899`) | User typed a base, disable auto-learn |
| `bridgePinned` | `false` (`:62`) | learn (`:864`), heal (`:883`, `:889`), sheet save/clear (`:1191`) | learn (`:840`), heal (`:883`) | "A verified bridge was adopted; never auto-learn again" |
| `forwardMode` | `false` (`:63`) | sheet toggle (`:1205`) | page-hook injection (`:802`) | Rewrite other-API chat calls through bridge (`X-Zen-Forward-Origin`) |
| `storeOpen` | `false` (`:64`) | token fetch (`:572`, `:581`, `:608`, `:614`) | status text only (`:1249`) | Bridge reported `auth: disabled` (open store) |
| `uploadToken` | `''` (`:65`) | token fetch/probe (`:571`, `:613`, ...), sheet save (`:1193`) | uploads (`:641`), ensure (`:590`) | Upload capability token (secret; never in DOM) |

No `schemaVersion`, so framework migration must handle v1 flat keys and any renames (§5.4).

**In-memory only (lost on reload):** `blobUrlCache` (`:115`), `failedUrls` (`:194`), `lightboxEl` (`:265`), `scanQueued` (`:428`), `lastBindFailAt` (`:443`), `lastKey` (`:557`, deliberately not persisted), `lastKeyProbeAt` (`:558`), `sniffNonce`/`hookGen` (`:680-681`), `fileInput` (`:992`), `dragDepth` (`:1015`), `sheetEl` (`:1142`).

**Page global:** `window.__ji_gen` (`:801`); old wrappers compare it to their captured generation (`:752`, `:787`). This is writable by any page script.

**DOM markers used as state:** `data-ji-previewed` (`:209`, `:321`), `data-ji-urls` on message wrapper (`:380`, `:385`), `data-ji-url` on rows/links (`:238`, `:327`, `:378`), `data-ji-keep` on bare-URL rows (`:338`, `:370`), `data-ji-guard` on send button (`:1096`), our classes `ji-*`.

**Custom events:** `ji-bridge-url` (`:695`, `:712`, listener `:916`), `ji-observed-key` (`:732`, listener `:930`). Both carry `{detail:{nonce}}`; the key event also carries the raw `Authorization` header value.

**CSS class namespace:** `ji-` prefix (`:53`): `ji-img-row`, `ji-preview`, `ji-preview-img`, `ji-pending`, `ji-lightbox`, `ji-lightbox-x`, `ji-cluster`, `ji-cluster-btn`, `ji-toast`, `ji-toast-out`, `ji-warn`, `ji-drop`, `ji-drop-inner`, `ji-sheet`, `ji-sheet-backdrop`, `ji-sheet-panel`, `ji-sheet-grip`, `ji-sheet-title`, `ji-sheet-status`, `ji-row`, `ji-field`, `ji-btn`, `ji-btn ghost`, `ji-adv`, `ji-hint`; keyframes `ji-pulse`.

### 1.6 Subsystem notes (behaviour + defects)

**1.6.1 Renderer scan (`:398-433`).** `isChatPage()` requires both a `/chats?/<digits>` path and a found editor (`:394-396`), so SPA transitions and half-loaded pages don't paint previews. `scanMessages` queries `[data-testid="virtuoso-item-list"] > div[data-index]`; if empty, any `[data-index]`; if *both* empty, a "last-resort" sweep directly injects previews into the closest `[data-index]` or the anchor's parent (`:417-425`). `queueScan` is a 250 ms trailing debounce (`:429-433`). The full list is rescanned on every mutation batch and every 2 s — deliberately, because a change-signature cache went stale on React re-renders (`:401-405` comment).

**1.6.2 Renderer injection (`:293-382`).** Three phases:
- *Anchors:* each `a[href]` that looks like an image URL gets a sibling `<div class="ji-img-row">` containing `<a class="ji-preview">` right after it (`:306-331`); the original link is hidden only once the preview image actually has pixels (`:319-322`, `:207-210`).
- *Self-heal:* rows not immediately preceded by their owning anchor are removed; a row whose image is `complete && naturalWidth === 0` marks the URL failed and restores its link (`:337-354`).
- *Bare URLs:* markdown and bare URLs found in `textContent` that are not covered by an anchor get one shared row, inserted before `[class^="_botChoicesContainer_"]` when present else appended, and recorded in `data-ji-urls` (`:356-381`).
Gates: skip messages containing an editor (`:296-297`), skip messages already holding >12 of our rows (`:301`); per-page `failedUrls` prevents re-fetch loops (`:194`, `:309`, `:365`).
Defects/fragilities: a block `<div>` inserted after an inline `<a>` may sit inside a `<p>`/`<em>` (invalid nesting, §2.8); identity is "previous element sibling", so any site wrapper that moves rows causes churn; `data-ji-urls` persists on wrapper nodes across React content updates and can suppress legitimate bare-URL rows; a message with more than 12 image links silently renders none; the last-resort sweep can paint non-message anchors on a chat page (`:417-425`).

**1.6.3 Preview fetch (`:137-227`).** Ordinary hosts load as plain `<img src>` (`:150-153`); bridge/any-ngrok hosts go through `GM_xmlhttpRequest` with `anonymous:true`, `ngrok-skip-browser-warning`, 20 MB cap, `image/*` content-type check, and blob URL (`:161-190`). Cache is an LRU-ish map capped at 64 blob URLs (`:179-183`). Private hosts are refused unless they are the bridge (`:145-149`) by dispatching a synthetic `error` event. No `IntersectionObserver`: every rendered image starts fetching immediately (virtuoso keeps the rendered window small, so bounded in practice).

**1.6.4 Editor discovery / insertion (`:438-503`).** `findEditor()` returns the first match of `.ql-editor`, `textarea[placeholder]`, `[contenteditable="true"]` (`:445-451`). `findMsgEditEl()` looks for a textarea/contenteditable inside the message list, excluding the main editor, hidden/disabled/readonly ones (`:456-468`). Insertion has two different implementations:
- `insertAtCursor` sets the native `value` via the prototype descriptor and dispatches `input` (`:470-481`) — used only for a **textarea** message editor (`:485-487`).
- `insertIntoEditor` (main composer) appends: `<p>` to `.ql-editor` (`:491-494`), `'\n'`-prefixed value for a textarea (`:495-497`), or a text node for other contenteditable (`:497-499`). It **ignores the caret** for the main composer.
Bug: `findMsgEditEl` accepts a contenteditable message editor, but `insertIntoEditor` only routes to the caret path when `'value' in msgEdit` (`:485`); a contenteditable message editor therefore falls through to **the main composer** (`:489`). So "editing an old message, attach → goes to main input" is a real defect for contenteditable editors.

**1.6.5 Token/binding (`:559-621`).** `tryAutoBind(lastKey)` sends `Authorization` to `/img/token`; success stores token, `auth: "disabled"` stores `storeOpen` (`:559-587`). `ensureUploadToken` first tries the last observed key, then a plain unauthenticated `/img/token` (works on LAN/loopback or an already-bound IP), retrying once after 2.5 s on 403 (`:589-621`). `settings.storeOpen` is not used to short-circuit (`:590` only checks `uploadToken`), so **every attach on an open store makes an extra `/img/token` round-trip**. Failures are silent here; callers decide what to show.

**1.6.6 Upload (`:632-653`).** JSON/base64 is used instead of multipart "to be immune to multipart quirks in userscript sandboxes" (`:635`). Response accepts `url` or `path`; a relative URL is prefixed with the learned base (`:648-651`). Error taxonomy: `BAD_TOKEN` (401), `NGROK_WARNING` (HTML interstitial), `HTTP <n>`, `NO_URL`, `NO_BASE` (`:634`, `:643-650`, `:974`). Client does not pre-check file size or content type before upload; bridge caps at 12 MiB (`proxy:1320-1322`) and only accepts image extensions (`proxy:1360-1361`).

**1.6.7 Attach flow (`:949-1007`).** Toasts "Uploading…" (no progress, no cancel), ensures token, uploads, retries once after a rotated token, then pastes `![safeName](url)` into the editor and toasts success (`:950-971`). Each failure class opens the settings sheet with a paragraph of guidance and a toast (`:972-989`). The hidden file input is `accept="image/*"`, not `multiple` (`:995-998`).

**1.6.8 Drag & drop (`:1037-1074`).** Document-level, chat-page-gated; shows a fixed dashed overlay while a `Files`/`text/uri-list` drag is over the page; accepts image files only (`/^image\//`) or an image URL from `text/uri-list`/`text/plain`; multiple files upload sequentially (`:1058-1069`); non-image drops are left to the page (`:1064`). Mobile unusable (expected).

**1.6.9 Button cluster (`:1113-1137`).** Fixed `position:fixed; top:60px; right:max(10px, safe-area); z-index:2147482000` (`:1293-1297`), 28 px circles on mobile and 42 px above 720 px (`:1298-1307`, `:1420`), emoji glyphs, `aria-label` = title. `ensureCluster` re-runs on every mutation/2 s; removes itself when leaving a chat page (`:1114-1117`).

**1.6.10 Send guard (`:1093-1111`).** Installs one capture-phase click listener per send-button node (`dataset.jiGuard`). If an attach failed *with `BAD_TOKEN`* within 45 s (`:978`, `:1099`), and the editor text has no image markdown/URL (`:1102`), it stops the click and asks `window.confirm`; on OK it re-clicks the send button on a `setTimeout(0)` (`:1104-1109`). Not triggered for `NO_BASE`, ngrok, network, or 4xx/5xx failures; not triggered for Enter-key sends.

**1.6.11 Settings sheet (`:1143-1262`).** Built hidden at boot; `innerHTML` is a constant template (no dynamic interpolation except `CSS_PREFIX`, safe per `AUDIT:206`), handlers wired once. Status line computed from settings (`:1238-1251`); "Advanced" holds bridge base input, write-only token input, Save, Test. Save sets `bridgeManual = !!nb` (`:1190`), so **saving an auto-learned value silently converts it to manual**; clearing the field resets pinned (`:1191`). The base input is populated only at build time (`:1182`), so a bridge learned *after* boot is not reflected in the field. `testBridge` prints `Object.keys(d.upstreams || {})` (`:1231`), but bridge 2.9's `/healthz` is only `{ok, v}` (`proxy:910-914`) → success text ends with empty `()`.

**1.6.12 CSS (`:1267-1426`).** Hardcoded dark palette (`#17171d`, `rgba(...)`, accent `#8b5cf6`), no site CSS variables, no light theme; mobile-first with 720 px breakpoint; safe-area insets on the sheet/toast/lightbox; z-index ladder: cluster 2147482000, drop 2147483400, toast 2147483600, sheet backdrop 2147483600, sheet panel 2147483601, lightbox 2147483700. No `:focus-visible`, no `prefers-reduced-motion` guard (`ji-pulse` animates forever on skeletons), no shadow DOM isolation.

### 1.7 Dead code, duplication, and obviously fragile bits

| Kind | Item | Lines | Notes |
|---|---|---|---|
| Dead clause | `isImgUrl`'s second `IMG_EXT_RE.test(u)` after the already-normalized first test | `:84-87` | Effectively unreachable extra check (also flagged in AUDIT §4.2). |
| Redundant/duplicate | `/img/token` handling exists twice: `tryAutoBind` (`:559-587`) and `ensureUploadToken` (`:589-621`); both parse `auth: "disabled"` and token shapes | — | One client implementation would remove drift risk. |
| Partially dead state | `settings.storeOpen` is written by token fetch and read only for status text (`:1249`); it never skips the `/img/token` call | `:590` | Extra request on every open-store attach. |
| Redundant state | `isOurRow` helper used exactly once | `:257-259`, `:315` | Inline candidate. |
| Redundant parameter | `forced` on `injectPreviews` exists only for the last-resort sweep | `:293`, `:359-361`, `:423` | Fine, but indicates two renderer entry points. |
| Duplicate UI idioms | `openSheet(note)` status note overrides computed status only until next open; toast and sheet both report the same failure | `:975-986`, `:1256-1258` | Copy duplication and competing surfaces. |
| Stale header comment | Header says setup = paste bridge URL + token + Test | `:42-44` | Contradicts auto-learn; AUDIT §5.3 item 11. |
| Global name | `window.__ji_gen` is an un-namespaced page global and is writable by page scripts | `:801` | Can disable/stale-enable hooks; name collision risk. |
| Broad manifest | `@connect *` (`:18`) and `@match https://*.janitorai.com/*` (`:12-13`) | — | AUDIT US-5 / US-8; dynamic bridge host requires it today. |
| Unbounded caches | `failedUrls` grows for page lifetime; `blobUrlCache` up to 64 entries × up to 20 MB each worst case (~1.28 GB theoretical) | `:194`, `:115`, `:173-183` | Needs byte-budget, not count-budget. |
| Self-triggering observer | MutationObserver on whole body reacts to our own node insertions (rows, toasts, overlay, cluster) → schedules more scans | `:1442-1443`, `:429-433` | Idempotent, but wasted work; observer should filter `ji-*` mutations. |
| Duplication of "save painting" | Three code paths write editor content (`:491-499`, `:470-481`, `:1067-1071`) with different sync semantics | — | Prime candidate for one adapter. |
| Silent catches | Many `catch (e) { /* … */ }` with no debug log (`:71`, `:585`, `:619`, `:913`, `:928`) | — | Debugging UX: no breadcrumbs unless `debugLog`. |
| Version drift | README/userscript comments still describe older versions/flows in places (README:34 says script v1.8.0; local is 1.9.3) | — | Docs cleanup during rewrite. |

---

## 2. JanitorAI DOM and site assumptions inventory

This is the complete set of site coupling the script has. Ratings consider both the *stability of the signal* and *what happens on drift* (most drifts are silent: no previews, no cluster, no learning — never a visible error).

Rating scale: **Robust** (web convention or semantic contract) · **Medium** (site-specific but conventional; has a fallback) · **Fragile** (hashed/internal/exact-string) · **Very fragile** (positional/order/first-match assumptions).

### 2.1 Landmarks and selectors

| # | Landmark | Selector / test | Line | Used by | Rating | Drift behaviour / fallback |
|---|---|---|---|---|---|---|
| L1 | JanitorAI host | `/(^\|\.)janitorai\.com$/i` on `location.hostname` | `:50` | gate | Robust | Fails silent (script no-ops); `@match` already restricts. |
| L2 | Chat page route | `/^\/chats?\/\d+/i.test(location.pathname)` | `:395` | renderer, cluster, drag&drop, send guard | **Fragile** | Numeric-id assumption: a UUID/slug chat route disables the renderer and cluster. No fallback. |
| L3 | Chat page "fully loaded" | chat URL **and** `findEditor() != null` | `:394-396` | all chat features | Medium | Polls every 250 ms/2 s; fine, but conflates "chat page" with "composer present". |
| L4 | Virtualized message list | `[data-testid="virtuoso-item-list"] > div[data-index]` | `:78` | renderer | Medium | Falls back to any `[data-index]` (`:409`); last-resort anchor sweep if both empty (`:417`). `[T]` a public JanitorV5 patch note mentions Virtuoso `data-testid` removal at some point; unverified. |
| L5 | Message row (fallback) | any `[data-index]` | `:409`, `:421` | renderer fallback | **Fragile** | Could catch unrelated indexed widgets on a chat page. |
| L6 | Message edit mode | message wrapper contains `textarea, .ql-editor, [contenteditable="true"]` | `:296-297` | renderer | Medium | Prevents injecting over raw markdown; false positive if a message body legitimately contains a contenteditable/code editor. |
| L7 | Message editor element | `[data-testid="virtuoso-item-list"] textarea`, `[data-index] textarea`, plus the contenteditable variants | `:457-459` | attach/drop insertion | **Fragile** | Mirrors L4; contenteditable branch is broken downstream (§1.6.4). |
| L8 | Bot choices/swipes container | `[class^="_botChoicesContainer_"]` | `:372` | bare-URL row placement | **Fragile** | CSS-modules hashed class; no fallback needed (row simply appends), but placement changes. |
| L9 | Main composer editor | first of `.ql-editor`, `textarea[placeholder]`, `[contenteditable="true"]` | `:438`, `:445-451` | insertion, send guard, page gate | `.ql-editor` Medium; textarea Medium; `[contenteditable]` **Very fragile** | Document-order first match; a character-card editor / lorebook field earlier in DOM could be picked. No scoping to composer container (none is detected today). |
| L10 | Send button | `button[aria-label*="Send" i]` (first match) | `:439`, `:1095` | send guard | **Fragile** | English substring; no fallback; no disabled/visibility filter. `[T]` zephyr uses `button[aria-label="Send"]` (`zephyr:3091`, `zephyr:3428`) and JanitorV5 (external) reports `_sendButton_` class + SVG paths. |
| L11 | Message body | `[class^="_messageBody_"]` (`[T]`) | not used | — | **Fragile** | Potential anchor-scoping improvement; currently unused by us. |
| L12 | Composer textarea class | `textarea[class*="_chatTextarea_"]` (`[T]`) | not used | — | **Fragile** | Useful as a fallback/composer scoping landmark. |
| L13 | Virtuoso scroller | `[data-testid="virtuoso-scroller"]` (`[T]`) | not used | — | Medium | Could anchor "message list root" better than `data-index` fallback. |
| L14 | Image anchors in message | `a[href]` with `^https?://` and image extension | `:306-308` | renderer | Robust | Standard markdown render output. |
| L15 | Site-rendered images | `img[src]` equality with candidate URL | `:102-108` | renderer | Medium | `img.src` is normalized; `getAttribute('href')` may differ (`?v=`, encoding), causing duplicate previews; CSS-background/CDN `<picture>` images are not detected. |
| L16 | "Using proxy" badge `[S]` | unknown text/badge in chat header | — | not used | **Very fragile** if used | Only a screenshot detail; useful as a product state hint, not as a mount anchor. |

**Mount anchor today:** none. The cluster is `document.body`-fixed (`:1135`, CSS `:1293`); the script never locates the composer container or header. This is the central gap for goal #1.

### 2.2 URL / route / page assumptions

| Assumption | Line | Rating | Notes |
|---|---|---|---|
| Chats are `/chats/<digits>` (plural optional) | `:395` | Fragile | No knowledge of `/chat/<uuid>`, character pages, or localized paths. |
| The script is allowed on `*.janitorai.com` | `:12-13`, `:50` | Robust | Runtime gate repeats the check. |
| Chat calls are cross-origin to `janitorai.com`/Supabase, non-GET, path matching `/v1` or `chat/completions`/`hemmingway`/`zen` | `:696-714` | Medium | The `/zen` alternative mainly matches this project's bridge; any provider path containing `/v1/` qualifies. |
| The page's provider key rides in `Authorization` | `:730-749`, `:926-937` | Medium (`[C]` the code relies on it; works in tested jsdom, live behaviour inferred) | Fetch `init.headers` and XHR `setRequestHeader` only; a `Request` object's own headers are not inspected. |
| Bridge is an https origin or loopback http | `:849-851` | Robust | Additional trusted-host gate below. |
| Bridge host is localhost/ngrok/tailscale/CGNAT/LAN | `:810-821` | Fragile (external-service-dependent) | If the owner moves to Cloudflare Tunnel or a custom domain, **auto-learn silently stops working** (manual entry still works). README mentions cloudflared as a tunnel option (`README:52`) but `trustedBridgeHost` does not include `trycloudflare.com` — a real mismatch. |
| JanitorAI's CSP allows inline `<script>` injection | `:693-804` | **Unverified/fragile** `[G]` | The MAIN-world script is created with `textContent` and appended (`:803-804`). If CSP later adds `script-src` without `unsafe-inline`, learn/forward die silently. |
| JanitorAI's CSP allows only its configured proxy origin for `connect-src` | `README:114-120`, `CHANGELOG:17-25` | `[C]` via docs | This is why forward mode is blocked and route slots exist; see §2.6. |
| Page uses React and re-renders message rows | comments `:296`, `:401-405`; native-setter technique `:475-477` | Medium `[C]/[G]` | The code assumes React; no fiber internals are touched (good). |
| Edit mode renders a textarea/contenteditable inside the message row | `:456-468` | Medium `[T]` zephyr/JanitorV5 report `[data-testid*="edit"] textarea` and `.edit-message textarea` | Not confirmed by our code tests against a real fixture. |

### 2.3 Storage patterns

| Pattern | Line | Rating | Notes |
|---|---|---|---|
| GM storage only for settings/secret | `:69-72` | Robust | Token never in page localStorage; never in DOM (`:1183-1186`). |
| localStorage **read-only** scan for a plausibly-JanitorAI config key | `:904-911` | Fragile | Keys matching `/janitorai\|jai\|proxy\|zen\|bridge\|api\|chat/i`; values matching `https://.../(v1\|chat/completions\|hemmingway\|zen)`. First match wins; only when no base and not manual. Broad by design (AUDIT US-4 fixed with anchoring). |
| Own marker attributes on site nodes | `data-ji-*` | Medium | React generally leaves unknown attributes, but site code could strip/duplicate nodes. |
| `document.body` observer | `:1443` | Robust API, heavy usage | See §3.7. |

### 2.4 Transport interception

| Surface | Hooked? | Line | Details | Rating |
|---|---|---|---|---|
| `window.fetch` | Yes | `:750-776` | Wraps, re-checks generation, reads auth header, emits URL event, optional forward rewrite (only string URLs). | **Fragile** (page can replace/restore fetch; page code holding an earlier reference bypasses it; `@run-at document-idle` makes this likely for early calls). |
| `XMLHttpRequest.prototype.open` | Yes | `:786-800` | Emits URL event and optional forward rewrite. | Fragile (same reasons). |
| `XMLHttpRequest.prototype.setRequestHeader` | Yes | `:780-785` | Emits every `Authorization` header seen. | Fragile. |
| `Request` object headers | No | — | `grabAuth(config)` only looks at `init.headers` (`:736-749`); fetch called with a `Request` carrying auth is missed. | Gap. |
| Response bodies / JSON / SSE | No | — | Only requests are observed. The bridge supports SSE streaming (`proxy:1443-1462`) but the userscript never reads responses (not needed for learning). | Fine today; a future agent will need more. |
| WebSocket / EventSource / sendBeacon | No | — | Not observed. | Gap for future features. |
| Forward rewrite header | Yes | `:765`, `:794` | `X-Zen-Forward-Origin` consumed by the bridge (`proxy:814-833`). | Fragile + largely obsolete under bridge 2.9 route slots (see §2.6). |
| Event authenticity | Nonce in `detail` | `:670-678`, `:712`, `:732`, `:916-924` | Listeners ignore events whose `detail.nonce !== sniffNonce`. | Medium (see residual weakness in §2.6.6). |
| Generation kill switch | `window.__ji_gen` | `:752`, `:787`, `:801` | Stale wrappers pass through untouched after `reapplyPageHooks`. | Good pattern; global is unprotected. |

### 2.5 React / framework techniques

| Technique | Line | Why it exists | Robustness |
|---|---|---|---|
| `MutationObserver` on whole `body` + 2 s polling | `:1442-1445` | Site is a React SPA; nodes are replaced under us; router changes are not hooked. | Works, but expensive and laggy (≤2 s cluster/route reaction). |
| Idempotent full rescan (no change signature) | `:401-405` | Signatures went stale on same-text re-renders. | Correct but costly. |
| Anchor-node identity, not URL identity | `:303-331` (comment `:303-305`) | Same image can appear twice; the anchor node is the stable identity. | Good. |
| Deferred hide: original link hidden only after `load` with `naturalWidth > 0` | `:207-210`, `:319-322` | Avoids a blank gap for dead images. | Good. |
| Self-heal orphan rows | `:337-354` | React can keep our row while replacing the anchor, or vice versa. | Works for sibling-based structures only. |
| Native `value` setter + `input` event | `:475-479` | Keeps React controlled textarea in sync. | Medium; some React versions need `_valueTracker` reset `[T]` (JanitorV5 does this). Not verified for JanitorAI. |
| Direct DOM insertion into Quill `.ql-editor` | `:491-494` | Simulate typed content without focusing? | Medium `[G]`: Quill may or may not incorporate a directly appended `<p>` into its internal model; no selection update. Needs live test. |
| `getComputedStyle` visibility checks | `:463-464` | Exclude hidden edit editors. | Good. |
| No React internals / fiber access | — | — | Good design choice; keep it. |
| Direct DOM append into a React-owned subtree | everywhere | Needed because no API exists. | Fragile by nature; a slot/mounter abstraction isolates it. |

### 2.6 Bridge discovery: exact mechanics

#### 2.6.1 What it observes

The injected MAIN-world function (`:694-801`) is a **request tap**, not a full network monitor:
- every `fetch(url, init)` and `XMLHttpRequest.open(method, url)`;
- `Authorization` values from `fetch` `init.headers` (Headers instance, array of pairs, or object) and from every XHR `setRequestHeader('Authorization', ...)`;
- it does **not** read request bodies, response bodies, response headers, cookies, or WebSockets/EventSource.

#### 2.6.2 Sequence

```mermaid
sequenceDiagram
  participant Page as JanitorAI page JS
  participant Tap as injected wrapper (MAIN world)
  participant Sand as userscript sandbox listeners
  participant Bridge as user bridge
  Page->>Tap: POST https://<proxy>/v1/chat/completions, Authorization: Bearer KEY
  Tap->>Tap: consider(url, "POST") — non-GET, non-janitorai/supabase, path matches CHAT_RE
  Tap-->>Sand: CustomEvent ji-bridge-url {url: origin, nonce}
  Tap-->>Sand: CustomEvent ji-observed-key {key: "Bearer KEY", nonce}
  Sand->>Sand: nonce check
  Sand->>Bridge: GET /healthz (GM_xmlhttpRequest, ngrok header)
  Bridge-->>Sand: {"ok":true,"v":"2.9"}
  Sand->>Sand: trusted host? https? not janitorai? healthz shape? → set bridgeBase, bridgePinned=true, save
  Sand->>Tap: reapplyPageHooks() (new generation, new nonce)
  Sand->>Bridge: GET /img/token (with observed Authorization if available; else unauth)
  Bridge-->>Sand: {ok:true, token:"…"} or {ok:true, auth:"disabled"} or 403
  Sand->>Sand: save uploadToken or storeOpen; toast
```

#### 2.6.3 Trust gates (in order)

1. Event must carry the current `sniffNonce` (`:916-924`, `:930-937`).
2. `learnBridgeFromUrl` skips when `bridgeManual` or (`bridgePinned` && base) (`:838-842`).
3. Scheme must be `https:`, or `http:` only for loopback (`:849-851`).
4. Host must not be `*.janitorai.com` (`:852`).
5. Host must pass `trustedBridgeHost`: localhost, `*.ngrok-free.dev`, `*.ngrok-free.app`, `*.ngrok.app`, `*.ngrok.io`, `*.ts.net`, Tailscale CGNAT `100.64.0.0/10`, `10/8`, `192.168/16`, `172.16/12` (`:810-821`).
6. Candidate must answer `GET /healthz` with JSON `{ok: true, v: <string>}` (`:825-836`); an ngrok interstitial counts as "unreachable", not "foreign".
7. Only then: base saved, pinned, hooks reapplied, token ensured (`:862-873`).

#### 2.6.4 Pinning and healing

- **Pinning:** first verified bridge sets `bridgePinned = true` (`:864`), after which learn attempts are ignored (`:840-842`) and localStorage scan stops (`:899`). Clearing the Advanced URL field and saving resets both flags (`:1191`).
- **Healing on boot:** for a non-manual base, `/healthz` is re-probed (`:879-896`). `ok` → pin (if not already) and reapply hooks; `foreign` → clear base, unpin, toast, then `scanLocalStorageForBridge()`; `unreachable` → keep, because the bridge may simply be offline (`:876-878`).
- **localStorage fallback:** only when no base/manual; scans plausibly-config keys for an https chat-ish URL and learns its origin (`:898-914`).

#### 2.6.5 Owner-key probing (token mode only)

- The tap emits the raw `Authorization` value on **every** request that has one (`:730-749`), signed with the nonce.
- The sandbox stores it only in memory (`lastKey`, `:557`, comment `:932-933`) and, if no upload token exists and >15 s since the last probe, calls `tryAutoBind(lastKey)` (`:930-937`).
- `tryAutoBind` → `GET /img/token` with that `Authorization`; the bridge checks the pinned owner hash, binds the caller's IP and returns the upload token **without forwarding anything upstream** (`proxy:1194-1215`; `README:212-238`). Open store returns `auth: "disabled"` (`:579-584`).
- `ensureUploadToken` also works without a key when the device is on the LAN/already bound (`:595-618`), retrying once after 2.5 s on 403 because the learning chat may still be in flight (`:597-603`).
- Token rotation: an upload 401 clears the token, re-bootstraps and retries once (`:959-967`).

#### 2.6.6 Residual weaknesses in the discovery design (beyond the already-fixed AUDIT US-1)

- `ji-observed-key` is dispatched on `window` with the raw provider key in `detail`. Any page script (including a third-party script on the page) can add a listener and read `e.detail.key`; the nonce is also in `detail` of every legitimate event, so a listener learns the nonce too. The nonce only defeats scripts that fire events *without* ever listening to ours. Treat this as a same-page trust boundary, not a security boundary; if the key is precious, pass a hash/opaque binding proof, or don't re-emit it at all.
- `window.__ji_gen` is page-writable; page code can disable the tap or make an older generation current (stale bridge/forward config).
- Forward mode is structurally at odds with the site CSP (documented in `README:114-120`), and bridge 2.9 route slots make it mostly unnecessary. Keeping it in the framework is costly (two wrappers, generation logic, stale-config risk) for little gain.
- Auto-learn silently stops for any bridge host outside the hardcoded list — notably **cloudflared `trycloudflare.com`**, which the README itself recommends as an alternative tunnel (`README:52`). Manual entry remains available, but the "zero setup" promise breaks silently.
- `verifyBridge` treats any non-2xx/3xx as `foreign` (`:829`); a transient 5xx from your own bridge on boot would be treated as "not your bridge" and **forget a valid learned base**. Only network errors/interstitials are "unreachable".

### 2.7 Composer / editor / send-button discovery and insertion

**Discovery today:** first-match selectors, no container detection, no fallback chain beyond the three editor selectors:
- editor: `.ql-editor` → `textarea[placeholder]` → `[contenteditable="true"]` (`:438`, `:445-451`);
- message editor: textarea/contenteditable inside the virtualized message list, excluding the main editor, hidden, disabled, readOnly (`:456-468`);
- send: `button[aria-label*="Send" i]` (`:439`).

**Insertion matrix (current behaviour):**

| Target | Detected via | Mechanism | Caret honoured? | Site-sync assumption |
|---|---|---|---|---|
| Main composer, Quill | `.ql-editor` | append `<p>text</p>`, dispatch `input` (`:491-494`) | **No** (end of editor) | `[G]` Quill tolerates direct DOM append |
| Main composer, textarea | `textarea[placeholder]` | `value = value + '\n' + text`, dispatch `input` (`:495-497`) | **No** | React tracking via native setter |
| Main composer, contenteditable | `[contenteditable="true"]` | append text node, dispatch `input` (`:497-499`) | **No** | Unknown |
| Message edit, textarea | `[data-index] textarea` etc. | `insertAtCursor`: native setter, set selection, `input`, focus (`:470-481`) | **Yes** | React controlled textarea |
| Message edit, contenteditable | `[data-index] [contenteditable]` | **falls through to main composer** because `'value' in msgEdit` is false (`:485-489`) | No | Bug |
| `README:277-278` claims | — | "inserts at the caret inside that message editor" | Only true for textarea edit editors | Docs overstate |

There is no `beforeinput`/`keydown`/`paste` handling; no composer container detection; no handling for Enter-to-send; nothing listens for route changes (`pushState`).

### 2.8 Renderer self-healing against React re-renders: mechanics

The contract is "our figure row is the immediate next element sibling of the anchor that owns it". Every scan:
1. walks anchors and, if a matching row is already next sibling, only confirms/reveals it (`:314-324`);
2. removes rows whose previous sibling is no longer the matching anchor (leftovers from a wiped anchor) and restores the original link for rows whose image died (`:337-354`);
3. bare-URL rows (`data-ji-keep=1`) are exempt from the orphan sweep and deduped via `data-ji-urls` (`:338`, `:356-381`, `:384-387`).

This survives the tested scenarios: full content re-render (row re-attached once), anchor node replacement while row survives (orphan removed, fresh row attached), same URL twice (two rows), dead 404 (row removed, link restored), edit-open (no injection). It does **not** handle: an anchor moved into a different parent while the row stays behind as a non-adjacent node; nested inline structures; more than 12 rows; and the `data-ji-urls`/`data-ji-previewed` attributes can outlive the content they describe. The design is a local patch for a missing framework seam; the slot/feature model in §5 is the durable answer.

### 2.9 What JanitorAI internals this code effectively documents

Useful by-products of reading this script (worth preserving in the rewrite's fixture notes):

| JanitorAI internal | Evidence | Confidence | Why it matters |
|---|---|---|---|
| Chat route is `/chats/<id>` | `:395` | `[C]` for the code path; live route only inferred | Page gating. |
| Chat message list is a React Virtuoso virtual list: `data-testid="virtuoso-item-list"`, rows carrying `data-index` | `:78`, `:409`; `[T]` `zephyr:695`, `zephyr:857`, `zephyr:2406`, `zephyr:4538` (`virtuoso-scroller`) | High | Renderer and fixture design. |
| Message bodies and bot-choice/swipe rails use CSS-modules classes `_messageBody_`, `_botChoicesContainer_` | our `:372`; `[T]` `zephyr:696`, `zephyr:2413` | Medium | Better anchors than row indexes; hashes change per build. |
| Composer is a Quill editor (`.ql-editor`), and editing an existing message exposes a textarea/contenteditable inside the row | our `:438`, `:457-459`; `[T]` `zephyr:88-114`, `textarea[class*="_chatTextarea_"]` `zephyr:3131` | Medium-high | Editor insertion adapter targets. |
| Send button is a `<button>` whose accessible name contains "Send" | `:439`; `[T]` exact `aria-label="Send"` `zephyr:3091`, `zephyr:3428` | Medium | Composer container discovery. |
| JanitorAI sends chat completions to the configured proxy origin, non-GET, path inside `/v1/...` or containing `chat/completions`/`hemmingway`/`zen`, carrying `Authorization: Bearer <provider key>` | `:696-714`, `:730-749` | High for the mechanism | Bridge discovery + future transport API. It also means the provider key is present in page traffic (the script explicitly relies on that). |
| JanitorAI sends `Authorization` even on model-list requests (comment) | `:926-928` | Medium | Source of early owner-key observations. |
| The configured proxy origin is the only one its CSP allows for `connect-src` | `README:114-120`, `CHANGELOG:17-25` | High (docs) | Explains why forward-mode reroute fails; supports route-slot architecture. |
| Chat traffic is OpenAI-compatible enough that a proxy URL works; responses may be streamed (bridge supports JSON and SSE) | `proxy:1443-1462` | High (bridge side) | Future transport API must not assume JSON responses. |
| JS `fetch` and/or XHR is used for API calls; usage cannot be determined from this code alone (both are hooked) | `:750-800` | `[G]` | Fixture capture should record which. |
| The site uses React (re-renders replace nodes; controlled inputs need native setter + input event) | comments `:296`, `:401-405`; `:475-479` | Medium (`[C]` for technique, `[G]` for exact React version) | Insertion adapter. |
| Image links in message text are rendered as `<a href>` anchors by the site; `ella.janitorai.com` images are rendered by the site itself | `:102-108`, `:306-311`, `README:186-190` | Medium | Renderer skip logic. |
| Chat composer/header visual landmarks: "‹ Back", character name, "using proxy" badge; placeholder "Enter to send. Shift+Enter for linebreak."; persona button "BOB", model/quality dropdown "High", send button | `[S]` only | Screenshot-only | Product states and possible mount visual anchors; do **not** select on copy text. |

**Not documented / still unknown:** exact composer DOM hierarchy, control wrapper flex layout, whether editor is Quill or textarea per breakpoint, whether `aria-label` is stable/localized, how edit mode DOM is shaped, whether messages are React-rendered through portals, route events, CSP details beyond `connect-src`, WebSocket usage, update cadence. These are the live-capture targets in §6.4.

### 2.10 Uncertainty registry (things this doc cannot prove from the repo)

| Unknown | Why it matters | How to resolve |
|---|---|---|
| Current live JanitorAI DOM (selectors may already have drifted, e.g. Virtuoso `data-testid`) | Every renderer/cluster feature is gated on them | Capture a sanitized outerHTML snapshot (§6.4) — do this **before** the rewrite. |
| Chat route id format (numeric vs UUID) | `isChatPage` silently disables everything | Open a chat, inspect `location.pathname`; broaden regex if needed. |
| Composer DOM structure/layout (flex row? separate toolbar?) | Mount placement feasibility | Inspect `composer` ancestors in DevTools; record computed `display`/`gap`. |
| Quill vs textarea per viewport | Insertion correctness | Try attach on desktop + mobile; inspect which selector matched via `debugLog`/console. |
| Provider key still in `Authorization` (vs `api-key`/`x-api-key`) | Auto-bind otherwise needs manual token | Observe a chat request's headers (redact). |
| CSP allows inline MAIN-world injection | Bridge learning/forward stop silently if not | Try the script; or check `Content-Security-Policy` response header for `script-src`. |
| Whether `/healthz` stays minimal (`{ok,v}`) | `testBridge` copy is wrong today; future server changes | Already true at v2.9; fix client copy. |
| Which file kinds the eventual endpoint accepts | Goal #2 scope | Decide provider(s) first (OpenAI `image_url`/`input_audio`/`file` support differs). |

---

## 3. UX audit of the current UI

### 3.1 Current surfaces (screenshot + code)

From the owner's screenshot `[S]`: dark chat page; top bar shows `‹ Back`, `Narrator`, and a "using proxy" badge; three circular buttons float at the top-right (paperclip, link, image/gear); a red arrow points from them to the composer at the bottom; composer has placeholder "Enter to send. Shift+Enter for linebreak.", a persona/dice button "BOB" on the left, a "High" model/quality dropdown and a send button on the right.

From code: the three buttons are **not** in the header; they are `position:fixed` circles at `top:60px; right:10px` (`:1293-1297`), 28 px on mobile / 42 px above 720 px (`:1298-1307`, `:1420`), body-appended once per chat (`:1119-1136`). Everything else (sheet, toasts, lightbox, drop overlay) is also body-fixed and independent of the site's layout.

### 3.2 Placement and discoverability

| Finding | Detail | Evidence |
|---|---|---|
| Floating, unexplained cluster | Emoji-only circles detached from any site control; no labels; user must guess what 📎/🔗/🖼 mean. Discoverability = noticing a floating widget. | `:1121-1134` |
| Wrong mental model | Tool is "image intake", but the buttons sit in the header area, far from where typing/attaching happens. The red arrow in the screenshot is literally compensating for this. | `[S]`, CSS `:1295` |
| Overlap risk | Fixed top-right can cover site UI (header actions, "using proxy" badge area, first message's top-right content) and cannot be moved/dismissed. No scroll-away or auto-hide. | `:1293-1297` |
| Small touch targets | 28×28 px on mobile (`:1298-1305`) is below the 44×44 px target minimum the sheet itself follows (`:1391-1401`); desktop 42 px is still under 44. | CSS |
| No state display | Cluster shows no bridge/upload/attachment state; the only feedback is transient toasts. | `:1121-1134`, `:655-662` |
| No keyboard/ARIA affordance | Buttons are `<button>` with `aria-label`/`title`, but no shortcut, no visible focus style, no expanded/panel state. | `:1079-1088` |

### 3.3 Settings sheet: information architecture and copy

Current structure (`:1146-1177`):
`Image intake` title → status line → two checkboxes (Verbose console log; Route other APIs through my bridge) → `Advanced` disclosure (bridge base, upload token, Save, Test) → Close → a ~10-line hint paragraph.

| Problem | Detail | Evidence |
|---|---|---|
| Settings hidden behind the gear | The only path to bridge/status/test is 🖼; the attach button gives no hint that configuration might be missing. | `:1134` |
| Advanced-first IA | Two advanced things (bridge URL, token) and toggles are the *main* content; there is no "connection health" section, no re-learn/forget action, no "copy diagnostics". | `:1146-1177` |
| Dangerous silent mode change | Pressing Save always sets `bridgeManual = true` even for an auto-learned URL, permanently switching the user to manual mode with no indication. | `:1187-1190` |
| Stale read-only data | The base input is filled at boot only; a bridge learned later shows blank/old in the field while the status line says it's ready. | `:1182`, `:1238-1251` |
| Jargon | "Bridge base URL", "Upload token", "Route other APIs through my bridge", "open store (no token needed)"; error copy mentions "Advanced", "bind", "ngrok warning". | `:1156-1176`, `:1244-1250`, `:975-986` |
| Forward mode risk not surfaced | Toggling it instantly calls `reapplyPageHooks()` (`:1204-1211`); the CSP caveat (it usually cannot work for non-proxy origins) is documented only in the README, not the sheet; the long hint is 10 lines of prose. | `:1153`, `:1168-1176`, `README:114-120` |
| Test result not retained | `testBridge` writes into the status line (`:1215-1236`); reopening the sheet replaces it with the computed status (`:1259-1261`); no persistent health indicator. | — |
| Wrong success copy | Bridge 2.9's `/healthz` has no `upstreams`; success prints `Bridge: ok ✓ — uploads ready ()`. | `:1231`, `proxy:910-914` |
| No unsaved-state handling | Changes apply per control except the Advanced fields (Save-only); mixing immediate and deferred saving is surprising. | `:1187-1212` |
| Dialog semantics incomplete | `role="dialog"` + `aria-label` but no `aria-modal`, no focus move/trap, no Escape handler, background not inert. | `:1148`, `:1253-1262` |
| Long hint wall | The hint duplicates README prose in 12 px, 70% opacity text; users won't read it. | `:1168-1176`, CSS `:1403` |

### 3.4 Mobile behaviour

| Area | Current | Problem |
|---|---|---|
| Cluster | 28 px circles stacked 3 × 28 px + gaps at top-right | Small touch targets; floats over content; sits at 60 px which can collide with header/badge. |
| Sheet | Bottom sheet, `72dvh`, safe-area padding (`:1360-1374`) | Good pattern; but no drag-to-dismiss despite a grip; no Escape; focus issues. |
| Drag & drop | Desktop-only | Fine, but no paste-image affordance for mobile (the practical mobile path). |
| Clipboard link | `navigator.clipboard.readText()` triggered from a user gesture (`:1124`) | Permission prompts/denials are common on mobile; error toast is generic. |
| Keyboard | On-screen keyboard can cover the fixed cluster (no `visualViewport` handling) | Buttons may end up under the keyboard. |
| Attach | Hidden single file input `accept="image/*"` (`:997`) | Native picker is the only path; no camera shortcut, no multi-select. |

### 3.5 Error, failure, and empty states

| State | What the user sees today | Problem |
|---|---|---|
| No bridge learned | Error toast + settings sheet with a paragraph ("send one chat message so I can learn it, or fill Advanced") | Two surfaces, jargon, no direct action in the sheet (field is under Advanced). |
| Not bound (token mode) | Toast + sheet note; suggests sending a chat message | Conflates "send a message" with "bind"; auto-bind usually happens only after a key is observed. |
| ngrok warning | Toast + sheet note with "open the bridge URL … click Visit" | Correct but buried; no retry button. |
| Upload network error / 4xx/5xx | Toast `Upload failed (HTTP n)` + sheet note; no status code meaning, no retry | No retry affordance; user must re-pick the file. |
| Upload in progress | One toast "Uploading to your server…" then nothing | No progress, no cancel, no per-file state; multiple drops produce overlapping toasts. |
| Success | Toast + raw markdown inserted at (or end of) editor | No chip/preview; if the user misses the toast, the only evidence is markdown text. |
| Preview failed | Original link restored; nothing else | Correct and quiet (good). |
| Dead/rotated file | `failedUrls` remembers for page lifetime; link remains | No way to refresh a previously failed preview short of reloading. |
| Empty state | None | No onboarding ("no bridge yet" is only discovered on first failure). |
| Rapid actions | Toasts fixed at same position, no queue/stacking (`:655-662`) | Messages overlap and become unreadable. |

### 3.6 Accessibility

| Check | Status | Evidence |
|---|---|---|
| Accessible names on icon buttons | Pass (`aria-label` + `title`) | `:1082-1084` |
| Touch target size | Fail on mobile (28 px) | CSS `:1299` |
| Visible focus indicator | Fail (no `:focus-visible` anywhere; browser default may be clipped by border-radius/backdrop) | CSS audit |
| Dialog semantics | Partial (`role=dialog`, `aria-label`; missing `aria-modal`, focus trap, Escape, inert) | `:1148`, `:1253-1262` |
| Live announcements | Fail: toasts/status are plain divs with no `aria-live`/`role=status` | `:655-662`, `:1151` |
| Keyboard lightbox close | Partial: Escape works via document listener, but the close button isn't focused and the overlay isn't a dialog | `:266-287` |
| Reduced motion | Fail: infinite pulse animation, transitions without `prefers-reduced-motion` | CSS `:1283-1286` |
| Color contrast | Unverified; hint text 12 px at 70% opacity on #17171d is likely below 4.5:1 | CSS `:1403` |
| Screen-reader state for uploads | Fail: no progress/status announcements | flow |
| Emoji semantics | Partial: aria-label does the work, but visible glyphs are ambiguous | `:1121-1134` |
| Keyboard alternative to drag & drop | Partial: attach/link buttons exist | — |

### 3.7 Performance cost

Estimates from code structure, not profiled numbers `[G]`:

- **MutationObserver on `document.body`, `{childList:true, subtree:true}`** (`:1443`). Every React render mutation invokes `queueScan()` + `ensureCluster()` + `guardSendButtons()` synchronously. While a bot reply streams token-by-token (`[C]` bridge supports SSE, so the site likely streams), mutations can arrive continuously.
- `ensureCluster()` and `guardSendButtons()` each call `isChatPage()` → `findEditor()` (`:394-396`, `:1113-1115`, `:1093-1095`), so **each mutation batch does at least two document-wide editor queries**, plus a cluster query and a send-button query.
- `queueScan` debounce (`:429-433`) caps full rescans at one per 250 ms, but each rescan is O(messages × (anchors + rows + regex over textContent)) plus repeated `querySelectorAll` per message (`:297`, `:301`, `:306`, `:337`, `:362`). On long chats this is the dominant cost.
- Our own insertions (rows, toasts, cluster, overlay, sheet open classes) mutate the body and schedule more scans: **feedback loop**, idempotent but wasteful.
- A 2 s interval runs the same trio forever on a chat page, including background tabs (timers throttled but not stopped), so idle battery cost is non-zero.
- Preview fetching starts immediately for every rendered image; no visibility/IntersectionObserver gating. Blob cache is count-capped (64) but size-unbounded per entry (20 MB), and blobs are never revoked on route change (only LRU eviction).
- `scanMessages`'s last-resort sweep runs a document-wide `a[href]` query (only when both list selectors are empty) (`:417-425`).
- The 250 ms debounce means UI reaction to a route/message change can lag up to 250 ms; cluster/route reaction can lag up to 2 s (no `pushState` hook).

### 3.8 Conflicts with the site

| Conflict | Detail |
|---|---|
| Capture-phase send guard | Stops the event and may re-click; intercepts the user's real send intent; if the site's send is triggered by Enter, guard never applies; if site code checks `event.isTrusted`, the re-click may be ignored (`:1098-1109`). |
| Whole-body global hooks | Replacing `window.fetch`/XHR can break code that captured references earlier or compares function identity; forward mode deliberately rewrites URLs, which the site CSP usually blocks (documented). |
| Direct DOM writes into React/Quill | Appending into `.ql-editor` without updating Quill's selection/model can desync the editor or place text unexpectedly; injecting block elements after inline anchors creates invalid nesting. |
| Fixed overlays | Cluster/toast/lightbox/drop overlay can cover site controls; high z-index (2.147e9) can sit above site modals/tooltips. |
| DOM markers on site nodes | `data-ji-*` and inline `style.display` on anchors are site-owned nodes; React reconciliation may drop or fight them. |
| `window.confirm` | Synchronous, unstyled browser dialog breaks the site's visual language and can be blocked in some embedded webviews. |

### 3.9 Concrete defect list

Severity: **S1** blocks the feature / data risk · **S2** visible defect / wrong behaviour · **S3** polish.

| ID | Sev | Defect | Evidence |
|---|---|---|---|
| D1 | S1 | Auto-learn does not trust `trycloudflare.com` even though README recommends cloudflared; zero-setup silently fails for that tunnel. | `:810-821`, `README:52` |
| D2 | S1 | Contenteditable message-edit editor: attach/paste goes to the main composer instead of the edited message. | `:456-468`, `:485-489` |
| D3 | S2 | Main-composer insertion ignores the caret and appends at the end (Quill/textarea/contenteditable). | `:491-499` |
| D4 | S2 | Saving an auto-learned bridge turns `bridgeManual` on silently; auto-relearn stops. | `:1187-1190` |
| D5 | S2 | Base URL field in Advanced is stale after auto-learn/heal (filled only at build time). | `:1182`, `:1253-1262` |
| D6 | S2 | Send guard only covers `BAD_TOKEN`, not offline/ngrok/4xx/5xx, and not Enter-key sends. | `:978`, `:1099-1102` |
| D7 | S2 | Upload has no progress, cancel, per-file state, or retry. | `:949-990` |
| D8 | S2 | Toasts overlap; no queue; failures and guidance can collide. | `:655-662` |
| D9 | S2 | `testBridge` prints empty upstream list against bridge 2.9 healthz. | `:1231`, `proxy:910-914` |
| D10 | S3 | Settings dialog has no Escape close, no focus trap/restore, no `aria-modal`. | `:1148`, `:1253-1262` |
| D11 | S3 | Mobile cluster targets are 28 px (below 44 px). | CSS `:1299` |
| D12 | S3 | No `aria-live` for status/toasts; animations ignore reduced-motion. | CSS/`:655-662` |
| D13 | S3 | A message with >12 image links renders no previews (silent circuit breaker). | `:301` |
| D14 | S3 | `data-ji-urls` can outlive content and suppress bare-URL previews after re-render. | `:380-387` |
| D15 | S3 | Failed images are never retried for the page lifetime; no refresh gesture. | `:194`, `:309` |
| D16 | S3 | Blob cache byte-unbounded (64 × up to 20 MB); not revoked on chat change. | `:173-183` |
| D17 | S3 | On open store, every attach does an extra `/img/token` request. | `:590` |
| D18 | S3 | Stale setup comment in header; README version drift. | `:42-44`, `README:34` |

### 3.10 Missed affordances

| ID | Missing capability | Why it matters |
|---|---|---|
| M1 | No attachment chips/preview strip in the composer | Users can't see what will be sent, can't remove one image, can't tell upload state. |
| M2 | No image preview before upload | Cheap confirmation, reduces wrong-file uploads. |
| M3 | No paste-image support (Ctrl/Cmd+V of a screenshot) | The single most common attach gesture on desktop; currently only file picker/drag. |
| M4 | No file-type support beyond images (audio/PDF/etc.) | Owner goal #2. |
| M5 | No multi-select / multiple files at once | Drag supports multiple; picker doesn't (`multiple` absent). |
| M6 | No upload progress/cancel/retry | Perceived reliability. |
| M7 | No keyboard shortcuts/discoverable actions | Power-user and a11y path. |
| M8 | No composer-integrated attach button | Owner goal #1; current floating cluster is the biggest "bolted-on" signal. |
| M9 | No persistent connection/status indicator | Users discover a broken bridge only after a failed attach. |
| M10 | No onboarding/empty state | New installs are confusing. |
| M11 | No preview for non-image links (videos/audio) | Multimodal future. |
| M12 | No way to refresh a dead preview / clear failed cache | Minor but visible after server restarts. |
| M13 | No "send without attachment" flow in-context | Current confirm dialog is the only guard and only in one failure case. |
| M14 | No diagnostics export ("copy debug JSON") | Support/debugging for a user-specific tunnel setup. |
| M15 | No theme adaptation (light mode/site tokens) | Visual mismatch. |

### 3.11 What "lacks polish" means here

Synthesis of the above: the tool works but reads as **a widget bolted onto the page**, not as part of JanitorAI. The three signals are (1) placement — floating emoji circles far from the composer, covering site chrome; (2) interaction — raw markdown in the input with no chips/previews/progress, transient toasts as the only status channel, settings that look like a separate mini-app with jargon and a wall of text; (3) fragility expression — no status indicator, silent failure modes, 2 s polling for route changes, `window.confirm` for decisions. Polish = move the action to where the user types, make attachment state visible and reversible, make connection state ambient, use the site's visual language, and remove scary/ambiguous copy.

---

## 4. Concrete design proposal: composer-first UI

Goal: an attach/action control that lives **inside JanitorAI's composer bar**, an attachment strip with upload state above the input, a quick control sheet for in-chat use, and a full control surface for setup/diagnostics — with the floating cluster demoted to a fallback.

### 4.1 Principles

1. **Composer-first, fallback-safe.** Mount next to the site's own controls; if the mount cannot be resolved, fall back to the current floating cluster and log a landmark-health event.
2. **Never restructure site nodes.** Append a single wrapper as a new child; never wrap, move, or restyle site elements; do not set inline styles on site-owned nodes.
3. **Markdown remains the source of truth.** The bridge only understands image links in message text, so attachments must still become `![name](url)` in the editor. Chips are a *view* over the markdown that is already there (reconcile text ↔ chip state), not a separate transport.
4. **State is visible and reversible.** Per-file chip states (uploading/ready/failed), progress where possible, remove/retry, and a persistent health dot.
5. **Minimal surface, progressive disclosure.** One attach button + one overflow/settings affordance in the composer; two checkboxes and a status line in the quick sheet; everything else in the full panel.
6. **Accessible by default.** 44 px targets, focus-visible rings, `aria-live` status, dialog focus management, reduced motion, keyboard shortcuts.
7. **Measure, don't poll blindly.** Replace the 2 s site-wide poll with event-driven hooks (`pushState`/`popstate` from the page tap + targeted observers), keep a low-frequency safety net.

### 4.2 Target UX

Composer-first (what the user sees on a chat page):

```text
┌──────────────────────────────────────────────────────────────────┐
│ ‹ Back   Narrator                            [using proxy]  ⚙️   │  ← quick settings via existing chrome (optional)
│                                                                  │
│   …messages…                                                     │
│                                                                  │
│  ┌ pending attachment strip (only when attachments exist) ────┐  │
│  │ [▣ cat.png ▓▓▓▓▓▓░░ 74% ✕] [▣ mood.mp3 ✓ ✕] [⚠ dog.png retry ✕] │
│  └────────────────────────────────────────────────────────────┘  │
│  ┌────────────────────────────────────────────────────────────┐  │
│  │ BOB   Type a message…                              📎  High ▸ │  │
│  │       Enter to send. Shift+Enter for linebreak.        [➤]  │  │
│  └────────────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────────┘
```

- `📎` sits in the composer's **control cluster**, immediately left of the model/quality dropdown (or immediately left of send when no dropdown is present). Clicking opens the native picker; long-press/right-click or a small caret opens a menu (Attach file…, Paste image URL, Attach from clipboard, Settings). The separate `🔗`/`🖼` buttons disappear on the happy path.
- Attachment chips appear **above** the textarea inside the composer's visual bounds; each chip can be removed; a failed chip has a retry action; an uploading chip shows progress or an indeterminate spinner.
- Quick sheet opens from a gear in the composer/overflow, not from a floating button.

Full control panel (modal/drawer, wide screens; full-screen sheet on mobile) sections: **Connection · Uploads · Attachments · Rendering · Diagnostics · About** (§4.6).

### 4.3 Composer mount detection

**Certain from code:** the editor matches `EDITOR_SEL` and the send button matches `SEND_SEL` on a chat page (`:438-439`, `:445-451`); neither is scoped to a composer container today. The page also keeps a message list; the composer is outside it. **Guessed:** the site's composer bar is a flex row containing the editor, model dropdown, send button, and other controls; the editor and send button share an ancestor no taller than ~250 px.

Algorithm (all heuristics are capability-checked and logged; no selector is trusted alone):

```js
// dom/composer.ts  (proposal)
function findComposer(editor, send) {
  if (!editor) return null;
  // 1) Prefer the nearest common ancestor of editor + send.
  const common = send ? lowestCommonAncestor(editor, send) : null;
  // 2) Climb from the common ancestor (or editor) up to 8 levels and score candidates.
  let el = common || editor;
  const candidates = [];
  for (let i = 0; el && el !== document.body && i < 8; i++, el = el.parentElement) {
    if (el.matches('[data-index]')) break;                 // never mount inside a message row
    const r = el.getBoundingClientRect();
    if (r.width < 240 || r.height > 260) continue;         // input bars are wide and short
    if (!el.contains(editor)) continue;
    let score = 0;
    if (el.contains(send)) score += 3;                     // send button is the strongest signal
    if (el.querySelectorAll('button').length <= 8) score += 1;
    if (getComputedStyle(el).display.includes('flex')) score += 2;
    if (el.querySelector('textarea, [contenteditable="true"], .ql-editor')) score += 1;
    candidates.push({ el, score, height: r.height });
  }
  candidates.sort((a, b) => b.score - a.score || a.height - b.height); // highest score, then tightest bar
  return candidates[0]?.el || editor.parentElement;        // last resort: editor's parent
}

function findComposerControlRow(composer, editor, send) {
  // The row we actually mount into. Try, in order:
  // 1) send's parent element if it also contains the editor or only controls;
  // 2) the deepest ancestor of editor whose children include >=2 controls and height < 160;
  // 3) the composer itself (we then position our slot with flex order).
  return (send && send.parentElement && composer.contains(send.parentElement))
    ? send.parentElement
    : composer;
}
```

Mount rules:

1. Create one element `<div class="jai-kit-composer-actions" data-kit="composer-actions">` containing our buttons; set `display:flex; align-items:center; gap:6px; margin-inline-end:6px;` and nothing else (no global CSS reset).
2. Insert it as a child of `findComposerControlRow(...)`, **before the send button's wrapper** if that wrapper is a direct child; otherwise append to the row. Do not insert between textarea and its label.
3. If the row's computed `display` is not flex/grid, fall back to `position:absolute` inside the composer (set `position:relative` on our own wrapper? do not touch composer inline styles — instead position with a `ResizeObserver`-computed offset relative to `send.getBoundingClientRect()` and update on resize; hide if the send button is not to the right).
4. Verify after mount: our element is connected, `offsetParent !== null`, and its rect does not overlap the editor's text area (using `getBoundingClientRect`). If verification fails → unmount and use fallback.
5. Re-run only when the landmark registry changes (editor/send nodes replaced) or on route change, not on every mutation; a `ResizeObserver`/`MutationObserver` watches just the composer subtree.
6. Fallback ladder: `composer-actions in row` → `composer-actions absolute` → `floating cluster` (legacy) with a one-time non-blocking toast and a health report entry.

Unknowns to verify live: the actual composer hierarchy (does the send button share a parent with the editor?), flex direction, presence of a dedicated toolbar row, mobile keyboard layout. The algorithm is written to degrade, not fail.

### 4.4 Attachment model and chips

Because the bridge converts markdown links in the message text, the composer must contain the markdown. Two viable models; recommend **Model B (derived chips)** for the first rewrite:

- **Model A (buffer):** keep attachments in JS state, insert markdown only at send time by intercepting send. Pros: clean UI; Cons: needs reliable send interception + editor rewrite (Quill sync, Enter/click, site validation), riskier.
- **Model B (derived chips, recommended):** upload first, insert `![alt](url)` at the caret immediately; chips are computed from parsing the editor content (`!\[([^\]]*)\]\((https?:\/\/[^)]+)\)`), mapped to attachment records by URL; removing a chip removes the matching substring from the editor; failed uploads have no markdown, only a chip record until retried. Pros: matches current proven flow; no send interception needed; works with any editor if insertion adapter is fixed. Cons: raw markdown is briefly visible in the editor (acceptable; users currently see it anyway), and reconciliation must be careful.

Attachment record:

```ts
type AttachmentKind = 'image' | 'audio' | 'file';
type AttachmentState = 'queued' | 'uploading' | 'ready' | 'failed' | 'committed';
interface Attachment {
  id: string;                 // crypto.randomUUID()
  kind: AttachmentKind;
  file?: File;                // retained until upload finishes
  name: string; mime: string; size: number;
  localPreviewUrl?: string;   // objectURL for images; revoked on remove
  remoteUrl?: string;         // bridge URL
  markdown?: string;          // exact string inserted into the editor
  state: AttachmentState;
  progress?: number;          // 0..1 when the transport can report it
  error?: { code: string; message: string; retryable: boolean };
}
```

State machine:

```text
select/paste/drop ─► queued ─► uploading ─► ready ─► committed (message sent)
                                   │
                                   └─► failed ──retry──► uploading
remove chip (ready/failed) ─► deletes markdown substring (ready) / record only (failed)
reconcile on editor input: markdown missing ⇒ chip removed; chip added externally ⇒ adopt
route change/chat change: clear all records, revoke object URLs
```

Chip strip layout: horizontal scroll, max height 64 px, above the editor inside composer; image thumb 40×40 rounded; name truncation; size; state text; remove button 32×32 with 44 px hit area via padding; retry button for failed. Upload progress: `[====----]` or spinner; if transport cannot report progress (GM JSON upload), show indeterminate and text "Uploading…"; optional server-side "processing" phase.

`accept` and filters must be driven by a capability table (below; hidden kinds stay hidden until the bridge advertises them in §4.11 increment F) so image-only works today while audio/file land later:

```ts
const KIND_CAPS = {
  image: { accept: 'image/png,image/jpeg,image/webp,image/gif', maxBytes: 12 * 1024 * 1024 },
  audio: { accept: 'audio/mpeg,audio/wav,audio/ogg,audio/webm', maxBytes: 12 * 1024 * 1024, enabled: false },
  file:  { accept: 'application/pdf', maxBytes: 12 * 1024 * 1024, enabled: false },
};
```

### 4.5 Paste and drag affordances

- **Paste image from clipboard:** document-level `paste` listener while on a chat page. If `clipboardData.files`/items contains an image (or `text/html` with an image URL?) → `preventDefault()`, create `File`, run attach flow, show chip. If composer is not focused, ask? No: only act when the editor or composer contains the focus, to avoid hijacking pastes in other fields (search, edit message). Respect the same rule for URL-only pastes: do not hijack a normal URL paste into chat text (users may want to say a URL); instead show a small inline hint/action "Add as image?" only when the pasted text is exactly an image URL and composer is focused — and only if the feature flag for "auto-attach pasted image URLs" is on.
- **Drag & drop:** keep the document-level handler, but make the overlay composer-aware: highlight the composer on dragenter, and drop anywhere on the composer's bounds attaches; drop elsewhere still attaches (current behaviour) for compatibility. Overlay copy: "Drop to attach · images supported" (from capabilities). Ignore non-image files without swallowing the event.
- **File picker:** `multiple` attribute; `accept` from caps.
- **Paste HTML image tags:** optional later (extract `src`).

### 4.6 Settings / control surface split

**Quick sheet (in-chat, opened from composer gear/overflow or a click on the status dot):**

| Area | Content | Actions |
|---|---|---|
| Status | Health dot + one line: "Bridge connected · ready" / "Bridge offline" / "Bridge not learned yet" / "Device not bound" / "Open store" | — |
| Connect | Bridge host (shortened), learned/manual label | Test, Re-learn, Open full settings |
| Chat toggles | Render image previews in messages (on/off); maybe "attach pasted image URLs" | Instant apply |
| Footer | version, "Full settings…" | — |

Everything else moves out. No save button except where needed (token field). Save semantics become explicit: "Use automatic discovery" (clears manual) / "Use this URL" (manual); changing the URL shows the effect immediately.

**Full control panel sections and copy:**

| Section | Fields/controls | Copy guidance |
|---|---|---|
| Connection | Bridge URL (readonly when learned, with source + date), status, bridge version from `/healthz`, Test, Re-learn, Forget, Forward mode (advanced, disabled by default with CSP warning) | "Your bridge is the little server that turns image links into real images for the model." |
| Uploads | Store mode (open/token), token (write-only, "leave blank to keep"), Test upload, size limit display | "Uploads go only to your bridge." |
| Attachments | Enabled kinds (image/audio/file with capability badges), max per message, insert mode (markdown only / chips) | Kinds show "not supported by your bridge yet" when caps don't allow. |
| Rendering | Previews on/off, max images per message, lightbox on/off, private-host policy (read-only, fixed) | — |
| Diagnostics | Debug log toggle, event recorder, landmark health table, "Copy diagnostics", byte cache stats, version/build/date | "Paste this when asking for help; it contains no token or message text." |
| About | Repo/links/license/update channel | — |

### 4.7 Keyboard shortcuts (proposal; avoid browser/site conflicts)

| Shortcut | Action | Notes |
|---|---|---|
| `Alt+Shift+A` | Attach file(s) | Avoids Ctrl+Shift+A (browser tab search in some browsers); configurable. |
| `Alt+Shift+V` | Attach image from clipboard | Fallback: Ctrl/Cmd+V paste handler. |
| `Alt+Shift+L` | Insert image URL from clipboard | Replaces the 🔗 button path. |
| `Alt+Shift+S` | Open quick settings | — |
| `Escape` | Close sheet/chip menu/lightbox | Must not fire when a site dialog is open. |
| `Backspace` on focused chip | Remove chip | Plus visible ✕ button. |

Do not bind Enter/Ctrl+Enter (site send semantics). Show shortcuts in the full panel; never in a modal tooltip only.

### 4.8 Mobile layout

- Composer attach button: 44×44 px, inside the control row; icon-only with accessible name; safe-area aware.
- Chips: horizontal scroll strip above the textarea; 44 px remove targets; thumbnail lazy; no drag & drop dependency.
- Quick sheet: reuse current bottom-sheet pattern (72dvh, grip, safe-area) but add drag-down-to-dismiss and Escape; full panel becomes a full-screen route (state, not URL) with a back button.
- Virtual keyboard: use `visualViewport` resize/scroll to keep the attach button and chip strip visible; don't rely on `position:fixed` for them.
- Paste: `paste` on mobile browsers may expose clipboard images via the long-press menu; support if available; otherwise file picker (camera roll) is the path.

### 4.9 Visual integration

- **Theme tokens:** probe the site once per route: `getComputedStyle` on the send button, the composer, and a message body sample → derive `--jai-font`, `--jai-fg`, `--jai-muted`, `--jai-bg`, `--jai-elevated`, `--jai-border`, `--jai-accent`, `--jai-radius`, `--jai-control-size`. Fallback palette = current hardcoded one. Re-read on theme class change (`matchMedia('(prefers-color-scheme: dark)')` + a `MutationObserver` on `html`/`body` class/`data-theme` attributes, low frequency).
- **Icons:** inline SVGs (paperclip, link, image, gear, X, retry, send) sized 18–20 px, `currentColor`; no emoji as primary iconography (keep emoji out of error copy).
- **Isolation:** composer button/chips in **light DOM** (inherit site font/colors; we only add a wrapper class and use tokens). Overlays (quick sheet, lightbox, toasts) in a **shadow root** attached to a single host div (`#jai-kit-root`), with adopted styles or an inline `<style>`; this prevents site CSS bleed and keeps our CSS from leaking. Shadow DOM raises a11y/keyboard needs but is manageable; if the owner prefers simplicity, a prefixed light-DOM approach is acceptable for v1, but the sheet's hardcoded palette is what reads "bolted-on".
- **z-index:** define a small ladder instead of near-max values: composer slot = in flow (no z-index); chip popovers/quick sheet = 2147483000; lightbox = 2147483200; toasts = 2147483100. Keep overlays above chat chrome but avoid covering site modals where possible; document the choice.
- **Motion:** 120–180 ms ease-out opacity/translate; respect `prefers-reduced-motion`; no infinite pulse when the tab is hidden (`document.visibilityState`).
- **Dark/light:** tokens handle both; never assume dark. Avoid pure black/white; use site surfaces.

### 4.10 Migration path with floating fallback

1. Add new settings keys `ui.placement = 'auto' | 'composer' | 'floating'` (default `auto`) and `ui.legacyCluster = true` for one release.
2. On boot: resolve composer; if found within N ticks (e.g. 10 s), mount composer slot and do **not** create the floating cluster. If not found, create the legacy cluster and record `landmarkHealth.composer = 'missing'`.
3. If the composer slot throws at runtime, catch at module boundary, unmount, create the legacy cluster, toast once ("Composer integration unavailable; using floating buttons"), and record the error for diagnostics.
4. Keep the legacy cluster code reachable behind the flag; remove after one or two releases with no reports (decision: owner).
5. During the transition, settings sheet entry points exist in both UIs; old `🖼` floating button remains only in floating mode.
6. README/docs: update screenshots and "buttons top-right" copy; add "where the button is" note for the fallback.

### 4.11 Delivery increments and acceptance criteria

| Increment | Deliverable | Acceptance |
|---|---|---|
| A | Composer launcher + attach flow (no chips) | Attach button appears inside composer on desktop+mobile; click uploads and inserts at caret; floating cluster hidden; fallback works when composer not found. |
| B | Chips strip + upload states + remove/retry | Chip appears before/during/after upload; remove deletes markdown; retry works after network failure; no duplicate chips on rescan. |
| C | Paste image + multi-select + drag refinements | Ctrl/Cmd+V screenshot attaches; multiple files upload; non-image drops untouched. |
| D | Quick sheet + full panel split, copy rewrite | Status visible without opening settings; no Save-manual bug; diagnostics export works. |
| E | Visual tokens + shadow-DOM overlays + a11y pass | Light/dark match; focus trap/Escape/aria-live; 44 px targets; axe clean on mock page. |
| F | Multimodal file kinds (blocked on bridge) | Audio/file chips upload and the bridge forwards the right content parts; capability table hides unsupported kinds. |

---

## 5. Framework extraction plan

### 5.1 Goals / non-goals

**Goals**
- One maintainable **JanitorAI UI kit** userscript: selector/landmark registry with health checks and fallbacks; mount slots; feature modules; transport tap; settings store with schema/versioning; theme tokens; debug/recorder; event bus.
- Support future features and a later secondary agent that reads chat state and edits the composer **without** new selector sprawl or DOM hacks per feature.
- Keep the image workflow working throughout; ship via Tampermonkey and the bridge.

**Non-goals (for v1 of the kit)**
- Reimplementing JanitorAI; automating the site's API/Send; intercepting/altering responses; bypassing CSP; a plugin marketplace; server changes beyond capability reporting.
- A general-purpose framework outside janitorai.com.

### 5.2 Source layout (TypeScript + esbuild)

```text
janitorai-kit/
├── package.json            # esbuild, typescript, vitest/jsdom, eslint, prettier
├── tsconfig.json
├── build.mjs               # bundle -> dist/janitorai-kit.user.js with TM banner
├── meta.json               # name/version/grants/match/connect -> injected banner
├── src/
│   ├── main.ts             # world split: tap at document-start, UI at idle/route-ready
│   ├── meta.ts             # VERSION, BUILD_DATE, constants
│   ├── core/
│   │   ├── bus.ts          # typed event bus
│   │   ├── log.ts          # scoped logger, ring buffer
│   │   ├── scheduler.ts    # debounce/throttle/interval, visibility-aware
│   │   ├── dom.ts          # lca, isVisible, waitFor, rect helpers
│   │   └── errors.ts       # Result/typed errors, module boundary guards
│   ├── gm/adapter.ts       # GM_* wrappers, storage, xhr with progress, capability probe
│   ├── dom/
│   │   ├── landmarks.ts    # registry + health + fallbacks (selectors live HERE only)
│   │   ├── slots.ts        # slot definitions + mounter
│   │   ├── composer.ts     # composer/control-row detection + insertion adapter
│   │   └── react.ts        # native setter, input event, value-tracker reset, Quill adapter
│   ├── transport/
│   │   ├── tap.ts          # MAIN-world fetch/XHR/route tap, nonce/gen handshake
│   │   └── events.ts       # typed event names/payloads between worlds
│   ├── bridge/
│   │   ├── client.ts       # healthz/token/upload; typed error codes; retry policy
│   │   ├── discover.ts     # trust gates, pinning, healing, localStorage probe
│   │   └── capabilities.ts # GET /healthz caps (extend bridge) -> kinds
│   ├── features/
│   │   ├── attach.ts       # file pipeline, state machine
│   │   ├── chips.ts        # markdown <-> chip reconciliation
│   │   ├── renderer.ts     # image previews + self-heal
│   │   ├── dragdrop.ts
│   │   ├── lightbox.ts
│   │   ├── sendguard.ts    # keep, rework or drop (decision)
│   │   └── shortcuts.ts
│   ├── ui/
│   │   ├── root.ts         # #jai-kit-root + shadow root for overlays
│   │   ├── theme.ts        # token probe + fallback palette
│   │   ├── toast.ts        # queue + aria-live
│   │   ├── sheet.ts        # quick sheet
│   │   ├── panel.ts        # full control panel
│   │   ├── icons.ts        # inline SVG set
│   │   ├── focus.ts        # trap/restore/Escape
│   │   └── styles.css      # tokens + component styles (bundled as text)
│   ├── settings/
│   │   ├── schema.ts       # v2 types + defaults
│   │   ├── store.ts        # load/save/subscribe, secrets handling, redaction
│   │   └── migrate.ts      # v1 flat -> v2, corrupt JSON, unknown keys
│   ├── debug/
│   │   ├── recorder.ts     # ring buffer, errors, landmark misses, network attempts
│   │   └── diagnostics.ts  # redacted dump, copy to clipboard
│   └── api/public.ts       # optional window.JanitorKit read/act API (gated)
├── test/
│   ├── fixtures/           # sanitized DOM + JSON captures (see §6.4)
│   ├── unit/               # landmarks, settings, composer, react adapter, parsers
│   ├── integration/        # jsdom with mock page + mock bridge (GM stub)
│   └── e2e/                # optional Playwright against mock page
└── dist/janitorai-kit.user.js
```

Build sketch (`build.mjs`):

```js
import { build } from 'esbuild';
import { readFileSync } from 'node:fs';
const pkg = JSON.parse(readFileSync('./package.json', 'utf8'));
const RAW = 'https://raw.githubusercontent.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/main';
const banner = `// ==UserScript==
// @name         JanitorAI UI Kit
// @namespace    https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer
// @version      ${pkg.version}
// @match        https://janitorai.com/*
// @match        https://*.janitorai.com/*
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        GM_xmlhttpRequest
// @grant        GM_info
// @connect      *
// @run-at       document-start
// @noframes
// @homepageURL   ${RAW}
// @supportURL    ${RAW}/issues
// @updateURL     ${RAW}/janitorai-kit.user.js
// @downloadURL   ${RAW}/janitorai-kit.user.js
// @license       MIT
// ==/UserScript==`;
await build({
  entryPoints: ['src/main.ts'],
  bundle: true, format: 'iife', target: ['es2020'],
  outfile: 'dist/janitorai-kit.user.js',
  banner: { js: banner },
  minify: process.env.NODE_ENV === 'production',
  legalComments: 'none',
});
```

Notes: `document-start` is required if the transport tap must see the page's earliest requests; UI init waits for `DOMContentLoaded`/route readiness. If the owner prefers to keep `document-idle`, the tap misses early traffic (today's behaviour) — acceptable but document it. The bundle should be committed as a release artifact (or built in CI), since Tampermonkey updates fetch the raw file.

### 5.3 Module seams and API sketches

**Landmark registry** — every selector lives here; features only use named landmarks. Each landmark reports how it resolved for diagnostics.

```ts
// dom/landmarks.ts
export type Health = 'ok' | 'degraded' | 'missing';
export interface Resolution {
  el: Element | null;
  strategy: string;        // 'data-testid', 'aria-label', 'fallback:data-index', ...
  health: Health;
  ms: number;
}
export interface LandmarkDef {
  id: 'messageList' | 'messageRow' | 'messageBody' | 'composer' | 'composerEditor'
    | 'composerControlRow' | 'sendButton' | 'botChoices' | 'chatRoot';
  find(): Element | Element[] | null;
  health(el: Element): boolean;
  fallbacks?: string[];    // ids of other landmarks to try
  minConfidence: number;   // for scoring candidate chains
}
export const landmarks: Record<string, LandmarkDef> = { /* ... */ };
export function resolve(id: string): Resolution;         // cached per tick
export function healthReport(): Record<string, Resolution>;
```

Rollout strategy for selectors: keep the current selectors as primary, add the `[T]`-corroborated fallbacks (`_sendButton_`, `_chatTextarea_`, `virtuoso-scroller`), and log which strategy fired. When primary and fallback disagree on the same page, prefer primary but record the conflict.

**Mount slots** — React-safe mount/unmount; the only code allowed to insert into site-owned subtrees.

```ts
export interface SlotDef {
  id: 'composerActions' | 'composerAbove' | 'chatHeader' | 'messageRowOverlay' | 'overlayRoot';
  findHost(): Element | null;
  create(): HTMLElement;
  insert(host: Element, el: HTMLElement): void;
  isHealthy(host: Element, el: HTMLElement): boolean;
}
export class SlotMounter {
  constructor(def: SlotDef, bus: Bus);
  tick(): void;              // idempotent; call from route/mutation scheduler
  unmount(): void;
  onMount(cb: (el: HTMLElement) => void): Disposable;
}
```

**Transport tap** — one implementation, generation/nonce, typed events. Runs in MAIN world; sandbox side only consumes.

```ts
// transport/tap.ts (injected as text, or via unsafeWindow)
interface TapConfig { gen: number; nonce: string; bridge: string; forward: boolean; }
type TapEvent =
  | { type: 'request'; url: string; method: string; origin: string }
  | { type: 'auth'; value: string }
  | { type: 'route'; path: string };          // NEW: pushState/replaceState/popstate
export function installTap(cfg: TapConfig): void;
// Sandbox:
export function createTapBridge(): {
  onRequest(cb: (e: Extract<TapEvent, {type:'request'}>) => void): Disposable;
  onAuth(cb: (e: Extract<TapEvent, {type:'auth'}>) => void): Disposable;
  onRoute(cb: (e: Extract<TapEvent, {type:'route'}>) => void): Disposable;
};
```

Extractors to add: `resource instanceof Request` (URL + headers), `init.method`, `EventSource`/WebSocket optional later, route changes. Keep the generation kill switch. Do **not** re-emit raw Authorization — either hash/proof it (bridge can accept a challenge) or bind inside the MAIN world and pass only a one-time proof; at minimum, document the exposure.

**Settings store** — schema v2 with migrations, secret redaction, change subscription.

```ts
export interface SettingsV2 {
  schema: 2;
  debug: boolean;
  bridge: { base: string; manual: boolean; pinned: boolean; learnedAt?: number; source?: 'sniff'|'localStorage'|'manual'; bridgeVersion?: string };
  auth: { token: string; storeOpen: boolean };
  forwardMode: boolean;
  ui: { placement: 'auto'|'composer'|'floating'; legacyCluster: boolean; exposeApi: boolean };
  attachments: { kinds: string[]; maxPerMessage: number };
  render: { previews: boolean; maxRowsPerMessage: number; lightbox: boolean };
  transport: { tapAtStart: boolean };
}
export function migrate(raw: unknown): SettingsV2;   // never throws; unknown -> defaults
export function load(): SettingsV2;
export function save(patch: Partial<SettingsV2>): void;
export function subscribe(cb: (s: SettingsV2) => void): Disposable;
export function redacted(s: SettingsV2): unknown;    // for diagnostics
```

**Theme tokens** — probe + fallback.

```ts
export interface ThemeTokens { fontFamily: string; fontSize: string; fg: string; muted: string; bg: string; elevated: string; border: string; accent: string; radius: string; }
export function probeTheme(probe: Element): ThemeTokens;   // getComputedStyle
export function applyTheme(root: ShadowRoot, t: ThemeTokens): void;
```

**Debug/recorder** — the support tool that replaces `debugLog` hunting.

```ts
export interface DiagEvent { t: number; module: string; level: 'info'|'warn'|'error'; msg: string; data?: unknown; }
export class Recorder {
  push(e: DiagEvent): void;
  snapshot(): { version: string; build: string; url: string; settings: unknown; landmarks: unknown; events: DiagEvent[]; errors: unknown[] };
  export(): string;   // JSON string, clipboard-ready, secret-redacted
}
```

**Event bus** — typed names (`slot:mounted`, `bridge:learned`, `bridge:health`, `attach:state`, `route:changed`, `renderer:healed`, `tap:request`, `diagnostic`).

**Public API (optional; gated by `ui.exposeApi`, off by default)** — future features / secondary agent build on this rather than raw DOM:

```ts
interface JanitorKitApi {
  version: string;
  route(): { kind: 'chat'|'other'; chatId?: string };
  chat: {
    getMessages(): { index: number; role: 'user'|'assistant'|'system'|'unknown'; text: string; images: string[] }[];
    getDraft(): string;
    insertAtCaret(text: string): boolean;
    replaceDraft(text: string): boolean;
  };
  attach(files: File[]): Promise<{ ok: boolean; attachments: Attachment[] }>;
  settings: { get(): Readonly<SettingsV2>; onChange(cb: () => void): Disposable };
  ui: { openQuickSheet(): void; openPanel(section?: string): void; toast(msg: string, kind?: 'info'|'warn'|'error'): void };
  diagnostics(): string;
}
declare global { interface Window { JanitorKit?: JanitorKitApi } }
```

Security rules for the API: token never exposed; `attach` performs uploads but returns URLs only; write actions require the user gesture/feature flag; the secondary agent should be a module inside the kit (bus/subscription) rather than a page global when possible.

### 5.4 Tampermonkey constraints

| Constraint | Consequence | Plan |
|---|---|---|
| Single file, no modules at runtime | Bundler required | esbuild IIFE; no dynamic `import()`. |
| MAIN-world access needed for fetch/XHR tap | Sandbox `window` is isolated in some managers | Keep inline `<script>` injection **or** use `@grant unsafeWindow` when available; detect which worked and record it in diagnostics. CSP may block inline injection (`[G]`, verify). |
| `@run-at document-start` vs `document-idle` | Tap efficacy vs edge-case DOM readiness | Start at `document-start`; UI waits for DOM; record tap install time. |
| `@connect *` needed for user-specific tunnels | Broad permission | Keep `*` with a runtime allowlist; document; consider a per-build `@connect` if a stable host is chosen. |
| GM storage/localStorage | Secrets | Token in GM storage only; never DOM/localStorage; redact diagnostics. |
| Auto-update | Version discipline | `@version` bump + `@updateURL`/`@downloadURL`; verify raw URL; optional update banner via `GM_info.script.version` vs bridge-served meta. |
| CSP | Site can tighten `script-src`/`connect-src` | Feature-detect tap; degrade to manual bridge + UI-only; surface "advanced features unavailable" in diagnostics rather than breaking silently. |
| Mobile userscript managers | Dialog/clipboard APIs vary | Feature-detect `navigator.clipboard`, `showOpenFilePicker`, `visualViewport`; fall back to file input. |

### 5.5 Serving and updating

Current mechanisms: Tampermonkey auto-update from GitHub raw (`:10-11`) and one-tap install from the bridge (`proxy:263-276`, `README:58-61`). The AUDIT flagged that the deployed copy can diverge from the repo; keep one artifact.

Proposed release flow:
1. Build `dist/janitorai-kit.user.js` in CI on tag; bump version in `meta.json`; commit/generate artifact.
2. GitHub raw remains the canonical `@updateURL`/`@downloadURL`.
3. Bridge serves `/intake.user.js` from the same committed artifact (fix `USERSCRIPT_FILE` to script-relative; `proxy:260`), so the tunnel installs exactly the release build.
4. Optional: bridge `/intake.meta.json` → `{version, sha256, minBridgeVersion}`; the script checks once a day and shows a non-blocking "Update available" toast. Do not use the bridge as the update transport (Tampermonkey already does it, and bridge availability is user-tunnel-dependent).
5. Release checklist: tests green → build reproducible → version bump → raw URL 200 → `/intake.user.js` 200 + correct version → smoke on live chat.

### 5.6 Existing features as the first modules

| Current code | First module | Notes |
|---|---|---|
| `:687-805` page hook | `transport/tap.ts` | Add Request-object auth, route events, keep gen/nonce; consider dropping forward mode. |
| `:807-937` learn/trust | `bridge/discover.ts` | Move host list to config; add cloudflared; typed diagnostics; fix 5xx ≠ foreign. |
| `:518-653` HTTP/upload/token | `bridge/client.ts` + `bridge/capabilities.ts` | Typed errors, retry policy, progress where available, capability handshake. |
| `:137-227` previews | `features/renderer/preview.ts` | Keep GM path; add IntersectionObserver/byte budget; fix `img.src` normalization compare. |
| `:289-433` renderer | `features/renderer/index.ts` + `dom/slots.ts` | Message-list slot; keep self-heal for the transition, then move to row-level mount hooks. |
| `:445-503` editor helpers | `dom/composer.ts` + `dom/react.ts` | One insertion adapter; caret everywhere; Quill model sync verified live; contenteditable fix. |
| `:559-662` token/toast | `bridge/discover.ts`, `ui/toast.ts` | Toast queue + aria-live. |
| `:949-1007` attach | `features/attach.ts` + `features/chips.ts` | State machine; progress; retry; multi-file. |
| `:1037-1074` drag&drop | `features/dragdrop.ts` | Keep; composer-scoped overlay. |
| `:1093-1111` send guard | `features/sendguard.ts` | Decide: rework for all binding failures + Enter, or drop (the chips/pre-flight status make it mostly unnecessary). |
| `:1113-1137` cluster | `ui/legacyCluster.ts` | Fallback only, behind flag. |
| `:1143-1262` sheet | `ui/sheet.ts` + `ui/panel.ts` + `settings/*` | Split IA; fix Save/manual bug and stale field. |
| `:1267-1426` CSS | `ui/theme.ts` + `ui/styles.css` | Tokens; shadow overlays. |
| `:1428-1455` boot/schedulers | `main.ts` + `core/scheduler.ts` | Route-driven, event-based; low-frequency safety net. |

### 5.7 Strangler-style migration order

Each phase ships independently, keeps the old path working, and has an exit criterion. The order minimizes time with two renderers, two insertion adapters, or two settings UIs at once.

| Phase | Work | Keeps working | Exit criterion |
|---|---|---|---|
| 0 | Capture live fixtures + mock page; set up TS/esbuild/test harness in a branch; add `dist` build of the **current** script (behaviour parity) | Current script | Existing 52 assertions pass against the bundled build; fixtures committed; one-click capture documented. |
| 1 | Extract settings schema v2 + migration; theme tokens; toast queue + shadow overlay root. No UI copy changes yet | All | v1 settings load after migration; toast output identical modulo queue; unit tests for migrate/redact. |
| 2 | Extract transport tap + bridge client/discovery behind the same events; move tap to `document-start`. Fix cloudflared list and 5xx heal bug | Learning/binding/upload | Parity tests for learn/pin/heal/auto-bind/forward; manual live test; diagnostics show tap installed. |
| 3 | Landmark registry + slot mounter; mount nothing visible; add health panel entry and recorder | All | Health report resolves message list/composer/editor/send on fixtures; misses logged. |
| 4 | Composer launcher + attachment pipeline (no chips yet); floating cluster hidden when mounted, legacy fallback flag on | Attach/preview/settings | Attach button in composer works on live desktop+mobile; fallback path exercised by forcing landmark failure. |
| 5 | Chips + upload state machine + paste/multi-select; fix insertion adapter (caret, Quill sync, contenteditable edit) | Attach | Chip lifecycle tests; no duplicate rows on rescan; insert-at-caret on all editor variants (verified live). |
| 6 | Settings split: quick sheet + full panel; copy rewrite; remove Save/manual trap; diagnostics export | All settings | All old settings reachable; status is ambient; no jargon in default path; a11y checks pass. |
| 7 | Renderer moved to slot lifecycle + targeted scanning; byte-budget cache; route events replace 2 s poll (keep 10 s safety net) | Previews | Renderer regression suite green; CPU/observer count measured lower; no missed re-renders in soak. |
| 8 | Public API + future agent hooks (read-only first); remove legacy cluster after the agreed release window | All | API gated; docs; secondary agent can read messages/draft without selectors. |
| 9 | Multimodal kinds (requires bridge work) behind capability flag | Images | Bridge capabilities advertised; audio/file chips appear only when supported; image path unchanged. |

**Kill criteria / over-engineering guard:** if phase 1-3 exceeds ~2 weeks of owner time, ship phases 4-6 on top of the current single-file script using the same module *sections* (no build step) instead of completing the framework. The user value is in the composer-first UX and attachment state, not in the framework; the framework should follow proven duplication, not precede it.

---

## 6. Test gaps and recommendations

### 6.1 What `test_render_smoke.js` covers today (run: 52 passed, 0 failed)

The harness loads the **whole userscript source** into jsdom with GM stubs (`test:27-96`), a fake chat DOM (`virtuoso-item-list` + one row, `test:30-36`), a deterministic nonce (`test:89-91`), and image-load emulation (`test:73-86`).

| Case | Test name | Coverage |
|---|---|---|
| 1 | single image link → inline figure, link hidden after load | renderer happy path, no duplicate on rescan |
| 2 | same image twice → two figures | anchor-identity design |
| 3 | React wipe (whole content replaced) → self-heal | re-attach exactly once, hide recreated link |
| 4 | anchor replaced, figure kept → orphan removed | self-heal, no stack |
| 5 | dead image (404) → link stays, no ghost | failure path |
| 6 | edit mode (textarea with raw markdown) → nothing injected | edit gate |
| 7 | non-image links untouched | URL filter |
| 8 | non-chat pages / chat URL without editor | page gate and fallback |
| 9 | drop image file while editing message → caret insert | drag&drop + textarea caret + upload stub |
| 10 | drop image link → markdown appended to main input | drag&drop + insertion (append path) |
| 11 | overlay opens/closes; non-image drop not swallowed | drag&drop UX |
| 12 | drag&drop outside chats does nothing | page gate |
| 13 | settings sheet is not a login form; token not pre-filled | password-manager regression |
| 14 | signed events only, trusted hosts only, verified then pinned | learn trust model |
| 15 | boot heal forgets a foreign base | heal |
| 16 | forward mode rewrites + tags origin; JanitorAI untouched | forward hook |
| 17 | forward off → no rewrite | forward hook |
| 18 | observed owner key binds (no message sent) | owner-key probe |
| 19 | metadata block parseable (`@connect *`, semver, no polluted lines) | packaging contract |

**Known gaps from AUDIT:** case 9's GM upload stub is unconditional, so it never asserts `X-Upload-Token` was sent (`AUDIT:294`); the GM stub always returns success. It also uses real timers and 700 ms `settle()` per case (`test:103-104`), making the suite slow and time-dependent.

### 6.2 Coverage matrix

| Capability | Tested? | Notes |
|---|---|---|
| Renderer happy/dead/React/duplicate/non-chat | ✅ mostly | Missing: >12 rows breaker, nested inline anchors, `data-ji-urls` staleness, URL normalization/`alreadyDisplayed`. |
| Drag & drop | ✅ partial | Missing: multiple files, non-image file drop, drop overlay on composer area (future), drop while no editor. |
| Upload / error taxonomy | ❌ | No 401/BAD_TOKEN retry, 413, ngrok interstitial, network timeout, open-store flow, relative URL. |
| Token/bootstrap | ✅ partial | Learn/heal/auto-bind; not `/img/token` retry, disabled branch, rotation retry, storeOpen. |
| Send guard | ❌ | No test at all. |
| Composer/cluster/launcher | ❌ | Cluster creation buttons never asserted/clicked in tests. |
| Settings behavior | ✅ partial | Only anti-login-form assertions; no save/manual/pinned semantics, no stale base, no testBridge copy. |
| Insertion matrix | ✅ partial | Textarea caret only; no Quill `.ql-editor`, no contenteditable edit bug, no main textarea append. |
| Transport tap | ✅ partial | Fetch forward only; no XHR, no Request headers, no generation/reapply, no emission of `ji-bridge-url` from the wrapper. |
| localStorage learn | ❌ | Not tested. |
| Lightbox | ❌ | Not tested. |
| Sheet a11y/focus/Escape | ❌ | Not tested. |
| CSS/mobile/responsive | ❌ | No style assertions. |
| Auth/key exposure | ❌ | No assertion that key isn't persisted/logged. |
| Bridge health copy vs bridge 2.9 | ❌ | `upstreams` mismatch. |
| Performance | ❌ | No mutation/scan counts. |

### 6.3 Fixture / DOM-snapshot strategy

The current test invents a miniature DOM. That is good for algorithm tests but cannot detect selector drift or real structure (nested `<p>` anchors, React wrappers, actual composer). Recommended layered strategy:

1. **Capture real, sanitized snapshots (do this first, before the rewrite).** On a live chat with: 2-3 messages including an image link, a dead image link, the same image twice, an edit-open state, and the composer. In DevTools console:
   ```js
   copy(JSON.stringify({
     capturedAt: new Date().toISOString(),
     url: location.pathname,
     host: location.host,
     composerOuter: document.querySelector('.ql-editor')?.closest('form, div[class]')?.outerHTML,
     composerPath: (() => { const out=[]; let el=document.querySelector('.ql-editor'); while(el && out.length<8){ out.push(el.tagName+'.'+(el.className||'')); el=el.parentElement; } return out; })(),
     sendButton: document.querySelector('button[aria-label*="Send" i]')?.outerHTML,
     messageList: document.querySelector('[data-testid="virtuoso-item-list"]')?.outerHTML,
     // edit-mode row: capture separately after opening edit on a message
     styles: (() => { const cs=getComputedStyle(document.body); return { bg: cs.backgroundColor, fg: cs.color }; })(),
   }, null, 2));
   ```
   Sanitize names/messages/URLs; keep `class`, `data-*`, `aria-*`, tag structure. Store under `test/fixtures/janitorai-chat-YYYY-MM-DD/`. Add a `FIXTURES.md` with capture date and JanitorAI UI notes. Re-capture on breakage and before major releases.
2. **Contract tests for landmarks** run directly against fixtures: each landmark must resolve, report its strategy, and pass `health()`; snapshot the `healthReport()` (golden JSON) so drift is a failing test with a diff, not a silent runtime miss.
3. **Golden snapshots of our own nodes** (not the whole site DOM): mount the kit on a fixture, normalize our subtree (strip generated IDs/classes order, keep structure/attributes/text), and snapshot. Site markup changes won't churn these; our UX changes will.
4. **Mock page** for integration: a self-contained HTML page reproducing the landmarks (virtuoso list + rows, Quill-ish `.ql-editor`, send button, model dropdown) plus a small "React-like re-render" simulator (replace row innerHTML) and a mock bridge server (or GM stub) with configurable responses. This is the workhorse for jsdom/Playwright tests and demos.
5. **Network/event fixtures:** JSON files of observed request shapes (method, URL path, header *names*, redacted values) and event sequences (bridge-url, observed-key, route changes). Drive the transport tap tests from them; assert both what is observed and what is dropped.
6. **Visual/E2E (optional but valuable for this UI):** Playwright against the mock page, screenshots at 390×844 and 1440×900, dark/light; axe-core scan. This is the only way to catch layout/z-index/focus regressions in a composer-mounted widget.
7. **Refactor guard snapshot:** keep a copy of the v1.9.3 source and its 52 assertions as the "legacy parity suite" while the new implementation is built; run both. Do not delete it until the new suite covers every legacy case.

### 6.4 Tests to write first after the refactor (ordered)

1. **Settings migration and redaction** (pure, fast): v1 flat JSON → v2; corrupt/partial JSON; unknown keys; token never in diagnostics; no DOM write of token.
2. **Landmark contract on fixtures**: resolve `messageList`, `messageRow`, `messageBody`, `composer`, `composerEditor`, `composerControlRow`, `sendButton`; assert strategy/health; golden `healthReport`; non-chat fixture resolves nothing.
3. **Composer detection**: common-ancestor scoring on fixtures (send left/right, toolbar row, no send button), fallback ladder, mount/unmount/idempotency, re-render replacement → remount once.
4. **Insertion adapter matrix**: Quill main, textarea main, contenteditable main, textarea message edit (caret), contenteditable message edit (must go to the edited message, not main), empty editor, selection ranges, React `_valueTracker` compatibility.
5. **Attach pipeline**: file → token ensure → upload → markdown inserted; per-file state transitions; 401 → clear/re-bootstrap → retry once; 413 → friendly error; network timeout → retry; ngrok interstitial; multi-file; remove chip deletes exact markdown; retry failed; duplicate attach idempotence.
6. **Renderer port + additions**: all 19 legacy cases with fake timers (no 700 ms sleeps); add >12 links, linked `<em>` nesting, URL query normalization, dead→refresh, route change cleanup, byte-cache bounds.
7. **Transport tap**: fetch string URL, fetch with `Request` (headers), XHR, non-chat-URL ignored, janitorai/supabase ignored, generation mismatch, nonce rejection, route events, forward string-only behaviour (if kept).
8. **Bridge discovery**: trust matrix (host list incl. cloudflared decision), healthz 200/HTML/403/500 (500 must not forget a base), pinning, heal verdicts, localStorage anchored keys, owner-key probe throttling.
9. **A11y/layout (Playwright)**: 44 px targets, focus trap, Escape, aria-live announcements, shadow root isolation, dark/light tokens, no horizontal overflow at 390 px.
10. **Perf budget**: simulate 200 streaming mutations and assert scan count/observer work stays under a threshold; assert no scans when document hidden/off-chat.

### 6.5 Harness improvements

- Replace wall-clock sleeps with an injected scheduler/fake timers; make the debounce/timer injection a first-class seam (`core/scheduler.ts`).
- A fake GM API module that records every `GM_xmlhttpRequest` (URL, headers, body) and can assert `X-Upload-Token`, healthz probes, token calls — closes the AUDIT T1 false-confidence gap.
- Split tests by seam (`unit/`, `integration/`); keep the legacy suite until parity.
- Add `npm run test` (all), `npm run build`, `npm run test:fixtures` scripts; optional GitHub Actions: `npm ci`, `npm test`, `npm run build`, upload artifact — no secrets, no live site.
- Keep Python bridge suites separate; add one cross-language contract test for the upload/token/healthz JSON shapes (the userscript consumes them) so version drift is caught in CI (the `upstreams` mismatch D9 is exactly this class).

---

## 7. Appendix

### 7.1 Verification log

| Action | Result |
|---|---|
| `git status --short` before writing | clean (HEAD `f21c241`) |
| `npm run test:render` | `RESULT: 52 passed, 0 failed` (cases 1-19, §6.1) |
| Read full userscript | 1-1455 read in 4 passes |
| Read bridge endpoints needed by userscript | `/healthz` `proxy:910-914`; `/img/token` `proxy:1186-1219`; `/img/upload` `proxy:1295-1380`; `/intake.user.js` `proxy:263-276`; stream handling `proxy:1443-1462` |
| Third-party DOM corroboration | `zephyr_send_images.user.js` (gitignored reference): `.ql-editor`/textarea/contenteditable (`zephyr:88-114`), send aria-label/exact (`zephyr:97-102`, `zephyr:3091`, `zephyr:3428`), virtuoso list (`zephyr:695`, `zephyr:857`, `zephyr:2406`), `_botChoicesContainer_` (`zephyr:696`), `_messageBody_` (`zephyr:2413`), `_chatTextarea_` (`zephyr:3131`), `virtuoso-scroller` (`zephyr:4538`) |
| Live JanitorAI | **Not accessed** (no browser/session in this task); all live-DOM claims marked `[G]`/`[S]`. |

### 7.2 Open questions for the owner

1. **Current DOM capture:** can you capture a sanitized snapshot of the live chat + composer (see §6.3 snippet) *before* the rewrite? It would settle whether the current selectors still work and what the composer layout is.
2. **Scope of "multimodal":** image + audio? PDF? The bridge is image-only end to end (`proxy:233`, `proxy:1360-1361`, `proxy:557-610`); the userscript alone can't deliver audio/file. Should the rewrite include bridge changes (capability endpoint + content parts), and which provider(s) are in scope?
3. **Forward mode:** keep it? Bridge 2.9 route slots make in-page rerouting mostly obsolete and it conflicts with JanitorAI's CSP; dropping it removes the riskiest hook. If kept, it needs re-verification against the current CSP.
4. **Tunnel assumptions:** should auto-learn support Cloudflare Tunnel (`trycloudflare.com` or custom domains)? If yes, the hardcoded host allowlist must change; if no, document it loudly.
5. **Composer layout verification:** does the send button share a flex parent with the editor on desktop and mobile? Any dedicated composer toolbar row? This decides whether the mount is a flex child or a measured absolute overlay.
6. **Token/API exposure:** are you comfortable moving key observation to a proof/handshake that is not readable by page scripts (the current `ji-observed-key` event is), and exposing a gated `window.JanitorKit` API for the future agent?
7. **Update channel:** is the bridge allowed to serve the canonical userscript (and a version/capabilities endpoint), or should GitHub raw stay the only source?
8. **Send guard:** keep `window.confirm`, replace with an in-UI preflight, or remove it once chips/status make bind failures visible before send?
9. **Test stack appetite:** jsdom-only (fast, limited layout) vs add Playwright + mock page (slower CI, catches the UI classes of bugs this rewrite is about)?
10. **Route formats:** are all chats `/chats/<digits>`? Any UUID or character-page composer flows that should be supported?

### 7.3 References

- Repo files: `janitorai-image-intake.user.js` (v1.9.3), `zen-cors-proxy.py` (v2.9), `test_render_smoke.js`, `README.md`, `CHANGELOG.md`, `AUDIT-REPORT.md`, `CONTRIBUTING.md`, `package.json`.
- Third-party reference (not ours, gitignored): `zephyr_send_images.user.js` — used only as corroboration for JanitorAI class/aria hints.
- External corroboration (untrusted, verify on the live site): public JanitorV5 userscript on GreasyFork reports the real send button as `<button aria-label="Send" class="_sendButton_HASH_NN">` and mentions Virtuoso `data-testid` drift — [JanitorV5 source listing](https://greasyfork.org/sv/scripts/576844-janitorv5/code). Treat as a hint, not ground truth.
- Background on the bridge/route-slot design and CSP: `README.md` §"Why the bridge learns itself", §"Routes", §"Security notes"; `CHANGELOG.md` entries 2.4-2.9; `AUDIT-REPORT.md` §3 (userscript findings US-1…US-8).

### 7.4 One-screen summary for planning

- **Keep:** anchor-identity renderer + deferred reveal + self-heal (works; port it), GM-only secret storage, nonce/generation kill-switch pattern, constant `innerHTML` settings template (no dynamic HTML injection), bridge auto-learn UX, drag&drop and caret insertion for textarea editors.
- **Fix/replace first:** composer mount + chips + insertion adapter (goals #1/#4), settings IA/copy + Save-pins-manual bug, error/progress states, transport tap extraction + route events, cloudflared/5xx trust issues.
- **Defer:** general multimodal (needs bridge), public kit API/secondary agent, full framework build. The framework is worth it only after the composer UX proves itself on the current single-file script; extract seams that hurt, not a platform.
