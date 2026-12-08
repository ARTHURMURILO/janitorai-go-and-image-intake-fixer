# JanitorKit — the browser layer

Composer-first multimodal companion for JanitorAI, built as a TypeScript bundle that runs as a
Tampermonkey userscript and talks to the Zen bridge.

**Status:** v2.0.1 published on the userscript auto-update channel.

## Commands

```bash
npm install            # esbuild, typescript, jsdom
npm run build          # -> dist/janitorai-zen.user.js (v2, minified)
npm run build:dev      # unminified + inline sourcemap
npm test               # jsdom integration tests against the mock JanitorAI page
npm run serve:mock     # http://127.0.0.1:4173/  (mock chat + mock bridge + built script)
```

Visual checks (from the repo root):

```bash
UI=~/.dsh/skills/ui-loop/scripts/ui-check.mjs
node $UI audit http://127.0.0.1:4173/ --view 1280x800,390x844
node $UI shoot http://127.0.0.1:4173/ --out shots/base
node $UI shoot 'http://127.0.0.1:4173/?state=chips' --out shots/chips
node $UI shoot 'http://127.0.0.1:4173/?state=route' --out shots/route
node $UI shoot 'http://127.0.0.1:4173/?state=route&recos=1' --out shots/recos
node $UI shoot 'http://127.0.0.1:4173/?state=long' --out shots/long
node $UI shoot 'http://127.0.0.1:4173/?state=doc' --out shots/doc
node $UI shoot 'http://127.0.0.1:4173/?state=sheet' --out shots/sheet
node $UI shoot 'http://127.0.0.1:4173/?theme=light' --out shots/light
```

The mock page implements the real JanitorAI DOM from the production bundle map
(`docs/jai/DOM.md`): `[data-chat-composer]`, `textarea._chatTextarea_*`, `li._messageDisplayWrapper_*`,
the proxy settings modal with `#proxy-url/#proxy-model/#proxy-key`, and a mock Zen bridge on the
origin + `/mock-bridge/*` so uploads, route preview and the test-chat button work locally.

## Assistant tab research

`../docs/ASSISTANT.md` — a proposal/review-hold assistant that formats and edits the draft, based
on `dramaturg`'s agent pane + writer sub-agent. Research only; not built.

## Architecture

- `src/settings.ts` — versioned settings (v1 → v2 migration), GM-backed, secret-free diagnostics.
- `src/gm.ts` — GM_xmlhttpRequest adapter with a page-fetch fallback (dev/mock only).
- `src/tap.ts` — MAIN-world transport tap (fetch/XHR/SSE errors/SPA routes), nonce-signed events.
- `src/bridge.ts` — discovery/health/pinning, capabilities, token binding, upload, route preview,
  tiny test-chat.
- `src/dom.ts` — **the only place with JanitorAI selectors**: landmark registry with fallbacks,
  composer detection, React-safe textarea insertion, message rows, route hooks.
- `src/ui.ts` — inline SVG icons, injected CSS (built on the site's CSS variables, light+dark),
  toast, accessible modal with focus trap/escape, buttons.
- `src/features.ts` — attach pipeline + state machine (uploads for images/audio/PDF, local inline
  text for readable documents), markdown-derived chips (remote thumbnails restored after paste),
  per-link inline media rows in messages, drag & drop, paste, quick sheet, editable proxy-editor
  route harness (path field + slot presets that write the real Proxy URL + recommended-URL table),
  diagnostics, floating fallback.
- `src/main.ts` — boot, discovery wiring, observers, public `window.JanitorZen` API.

## Safety rules

- Markdown in the composer is the source of truth; chips are a view over it (removing a chip
  removes the exact link).
- Only `dom.ts` may contain site selectors; features use landmarks.
- The API key is only read from the proxy editor on explicit user action (route test), never
  stored, never logged, never put in the DOM by us.
- Bridge tokens stay in GM storage; diagnostics are redacted.
- Every mount degrades: composer → floating fallback; preview failure → original link restored.
