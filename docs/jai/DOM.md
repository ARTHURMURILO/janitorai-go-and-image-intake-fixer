# JanitorAI DOM map (working draft)

**Source of truth:** `docs/jai/generated/dom-map.json` (machine-readable) and the public frontend
bundle v10.0.0.228 (`generated/bundle-info.json`). Selectors below are derived from the real
production bundle (CSS-module class names, JSX structure, i18n labels), not guessed from memory.

**The one rule:** CSS-module hashes (`_chatTextarea_1e2lg_1`) change every deploy. Always match by
name prefix `[class*="_chatTextarea_"]`, prefer `data-*` attributes and element ids where they exist,
and keep every selector behind the JanitorKit landmark registry with fallbacks + health reporting.

## Stability ranking

| rank | hook | example | notes |
|---|---|---|---|
| 1 | data attribute | `div[data-chat-composer]`, `div[data-chat-header]` | most stable; React renders them deliberately |
| 2 | id in settings forms | `#proxy-url`, `#proxy-model`, `#proxy-key` | stable in the API settings modal |
| 3 | aria-label from i18n | `button[aria-label="Send"]` | label text is localized; match with a list of locales |
| 4 | class-prefix | `[class*="_sendButton_"]` | survives hash changes, breaks if the module is renamed |
| 5 | text heuristics | label text "Proxy URL", section title | last resort; language-dependent |
| 6 | full class name / DOM path | `._chatTextarea_1e2lg_1` | never in production code; tests only |

## Chat page (`/chats/<numeric id>`)

```
._chatLayoutWrapper_aei6y_1
└─ ._chatLayoutContainer_aei6y_11
   ├─ div[data-chat-header]                     ← stable header hook (. _headerContainer_1bx5t_1)
   │   back · character name/avatar · "using <api>" badge · right-side actions
   ├─ ._messagesWrapper_1reev_1
   │  └─ ._messagesMain_1reev_15 (max-width 42rem)
   │     └─ ._scroller_1reev_25                ← react-virtuoso scroller
   │        └─ li[class*="_messageDisplayWrapper_"]   ← one message row (aria-busy while generating)
   │           └─ ._messageContent_1iman_72
   │              ├─ ._messageControls_1iman_64 (absolute top-right hover actions)
   │              ├─ avatar (._messageAvatarContainer_1gbf7_271)
   │              └─ ._messageBody_1iman_116
   │                 ├─ ._nameContainer_1gbf7_243 > ._nameText_1gbf7_250
   │                 └─ message text / images / bot-choices slider
   └─ ._chatInputContainer_1ffjz_1 (fixed bottom, full width)
      └─ ._chatInputWrapper_1ffjz_17
         └─ div[data-chat-composer] ._chatInputInner_1ffjz_30
            ├─ (command palette / enhance panel when open)
            ├─ textarea._chatTextarea_1e2lg_1   ← main composer (plain autosize textarea)
            └─ ._controlsRow_1ffjz_45
               ├─ ._controlsLeft_1ffjz_53   ← command button + our attach slot
               └─ ._controlsRight_1ffjz_61  ← thinking trigger + send button
```

Facts that matter for JanitorKit:

- The composer is a **plain React-controlled `<textarea>`**, not Quill. Insert text with the native
  value setter + `input` event; set the caret afterwards. Enter sends, Shift+Enter newlines.
- `data-chat-composer` is the stable anchor for the composer root; `data-chat-header` for the header.
- The composer is `position:fixed` at the bottom, max width 42rem; attachment chips belong **inside**
  `._chatInputInner_` above the textarea, and the attach button inside `._controlsLeft_`.
- Message rows are virtualized: only visible rows exist; re-inject after scrolling. Match rows with
  `li[class*="_messageDisplayWrapper_"]` (each carries `aria-busy` while streaming).
- Stable text labels from the app bundle: send: `translation.send`, placeholder:
  `chat.placeholderDesktop` = "Enter to send. Shift+Enter for linebreak."; proxy badge:
  `chat.usingApi` = "using {{api}}"; thinking: `chat.composerThinkingLevel`.
- Message editing opens an in-place panel (`[class*="_editor_p0zr0_"]` with
  `textarea[class*="_textarea_p0zr0_"]`) — insertion logic must prefer it over the main composer,
  exactly like the 1.x userscript does, but keyed on these new selectors too.

### Native assistant / enhance (verified from the public bundle, 2026-12-14)

JanitorAI ships two built-in AI editing flows (full write-up: `docs/ASSISTANT.md`):

- **Composer enhance**: sparkle button `_sparkleButton_2rja9_` toggles a command palette;
  the persona-menu trigger (`_triggerSparkle_sp7uv_`) offers the same actions —
  “Enhance my draft”, “Write something for me”, “Summarize this chat”. While generating, the
  composer shows a generating row and then a review row (`_reviewRow_f4qbo_`) with
  Keep / Regenerate / Discard. All hooks live in the same chunk as the composer
  (`ScrollToBottom-*.js`); store is `inputStore` (`writeForMe`, `enhancePhase`).
- **Message-editor Assistant**: an “Assistant” toggle (`_toolsToggle_p0zr0_`) inside
  `_assistantControls_p0zr0_` opens preset chips (`_preset_p0zr0_`: Shorter, Longer, More
  dialogue, More descriptive, Fix grammar) and an “Ask for changes” input
  (`_askRow_p0zr0_`, `_askInput_p0zr0_`, `_askButton_p0zr0_`), with undo/redo
  (`_history_p0zr0_`), a status line (`_status_p0zr0_`), and an info popover
  (`_infoButton_p0zr0_`, `_infoPopover_p0zr0_`) that admits the editor model only receives
  that one message. Results typewriter into `_textarea_p0zr0_`; the user saves with the
  native Save button — insertion logic must keep preferring this textarea over the composer.
- **Hold-to-enhance swipes**: `_holdEnhanceButton_6h8aw_` + `_holdTooltip*_6h8aw_` on bot
  swipe controls (credits-gated “enhanced swipes”; separate from draft enhance).

## Proxy configuration modal (the model editor)

Opened from app/profile menu → Settings → API settings. The edit form (real DOM hooks):

```
[class*="_editForm_rum1c_"]  (also ._docsEditCard_)
├─ ._editFormHeader_ > ._editFormTitle_            "Editing: <name>"
├─ ._formGroup_ > label[for="proxy-name"] + input#proxy-name
├─ ._formGroup_ > ._formFieldLabelRow_ > label[for="proxy-url"] "Proxy URL"
│                + button[class*="_fieldActionBtn_"] "Add /chat/completions"
│              > input#proxy-url
├─ ._formGroup_ > label[for="proxy-key"] + fieldInlineActions (Show / copy) + input#proxy-key
├─ ._formGroup_ > label[for="proxy-model"] + input#proxy-model
├─ thinking-levels component
├─ ._formGroup_ > label[for="proxy-prompt"] + textarea#proxy-prompt
└─ ._editFormFooter_
   ├─ ._docsEditVerbs_  Test · Duplicate · Delete
   └─ ._docsEditCommit_ Cancel · Save
```

This is where the owner's **route harness** lives: a small card mounted inside the Proxy URL group
(below `#proxy-url`). It shows the slot + reason for the current proxy URL, has an **editable
"Proxy URL path"** field prefilled from that URL with `<datalist>` presets generated from the
bridge's slot table (`/capabilities.slots` -> `/v1`, `/deepseek/v1`, `/xiaomi/v1`, `/subq/v1`,
`/inferx/v1`, ...), and previews the hypothetical path through `POST /route/preview` without saving
anything in JanitorAI. A reset link restores the live path. "Test through bridge" sends one tiny
chat request to the selected path with the key currently in `#proxy-key` (never stored, never
logged), which is how a preset/key mismatch (401) is diagnosed in one click. See `PLAN.md` and the
userscript design.

## Design tokens

The site exposes its design system as CSS custom properties at runtime (`--spacing`,
`--colour-purple-500/600`, `--bg-primary`, `--colour-black-a15`, `--composer-button-size`,
`--editor-control-size`, `--text-base`, radii, etc.). JanitorKit probes computed styles from the
composer and settings form and uses the same variables for its own UI, so it follows theme changes
(including light/dark and custom chat themes) instead of hardcoding a palette.

## How this map is maintained

1. Capture with the in-browser probe (`docs/jai/CAPTURE.md`) or the public bundle extractor
   (`tools/probe/extract_bundle.py`, safe, no login).
2. Diff new class families / attributes against `generated/dom-map.json`.
3. Update the registry in `browser/src/dom/landmarks.ts`; bump its schema version.
4. The runtime health report tells us which landmark degraded in the field.
