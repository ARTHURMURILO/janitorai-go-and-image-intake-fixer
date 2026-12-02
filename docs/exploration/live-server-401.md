# Live diagnosis — the "401 Invalid API Key" on OpenCode Go (2026-12-02)

**Status: root cause found, not fixed.** The owner asked for exploration/plan first, so the
live bridge was left untouched. This document records the evidence and the proposed fix.

**TL;DR** — The key was valid. Bridge 2.9's *model-name self-routing* silently sent
OpenCode Go requests to **Xiaomi MiMo's** API (and in the past to **DeepSeek's** API)
with the owner's OpenCode key. Those APIs answered with their own 401; JanitorAI showed
that upstream message as "Invalid API Key". OpenCode Go now serves `MiMo-V2.6-*` and
DeepSeek models, whose names collide with the bridge's `mimo*` / `deepseek*` prefixes.

---

## 1. What the owner sees

> "lately with OpenCodeGO i started getting '401 - Invalid API Key' even when the key
> was completely valid"

Screenshot context: JanitorAI chat, "using proxy" badge, the custom proxy configured
with the bridge URL. The failure is inside a chat reply, i.e. JanitorAI is relaying the
upstream error it received from the bridge.

## 2. Where the traffic actually went

Live bridge runs on `server-arthur` (systemd → tmux → `zen-cors-proxy.py 8081`, bridge
v2.9, running since 2026-11-04). Its rotating log at `~/logs/zen-bridge.log` records the
chosen provider for every call. Excerpts (local time, sanitized):

```
2026-12-02 12:47:07  POST /v1/chat/completions -> https://opencode.ai/zen/go/v1/chat/completions
                     [opencode, ...] stream=False 99b
2026-12-02 12:47:08  <- 403 ... (123b, 0.7s)          # genuine OpenCode entitlement error, see §6

2026-12-02 13:00:53  POST /v1/chat/completions -> https://opencode.ai/zen/go/v1/chat/completions
                     [opencode, ...] stream=True 190661b
2026-12-02 13:01:27  POST /v1/chat/completions -> https://api.xiaomimimo.com/v1/chat/completions
                     [xiaomi, ...]  stream=False 114b
2026-12-02 13:01:29  <- 401 https://api.xiaomimimo.com/v1/chat/completions (165b, 1.4s)
2026-12-02 13:01:30  <- 200 https://opencode.ai/zen/go/v1/chat/completions (stream, 37.5s)

2026-12-02 13:02:14  POST /v1/chat/completions -> https://api.xiaomimimo.com/v1/chat/completions
                     [xiaomi, ...]  stream=True 190607b     # a real chat message, hijacked
2026-12-02 13:02:16  <- 401 https://api.xiaomimimo.com/v1/chat/completions (stream, 2.6s)

2026-12-02 13:03:36 / 13:05:45 / 13:06:20 / 16:02:00
                     POST /v1/chat/completions -> api.xiaomimimo.com   <- 401 (165b)
                     # after the owner rotated to a new OpenCode key — still 401, because
                     # the key is not the problem; the destination is.
```

Note the two requests at 13:00:53 and 13:01:27 carry the **same Authorization key**
(same per-key derived session in the log): one was routed to OpenCode and succeeded, the
next was routed to Xiaomi and got 401. The path was the same (`/v1/chat/completions`);
only the body (and therefore the model name) differed.

Same signature on 2026-11-01 09:55:

```
POST /v1/chat/completions -> https://api.deepseek.com/v1/chat/completions [deepseek, ...] 118b
<- 401 https://api.deepseek.com/v1/chat/completions (204b)
```

## 3. Why: model-name self-routing

`zen-cors-proxy.py:965-1010` resolves a provider in this order:

1. explicit path prefix (`/xiaomi`, `/deepseek`, `/hemmingway`, …)
2. explicit `X-Upstream` header
3. API key prefix (`hemmingway_live_`, none of the others have one)
4. **model name prefix** (`deepseek*`, `mimo*`/`xiaomi*`, `hemmingway*`)
5. default provider (`opencode`)

Step 4 was added in Bridge 2.9 (`CHANGELOG.md`, "model names self-route"). It assumed a
model name identifies its provider. OpenCode Go breaks that assumption: it is a
gateway that serves **MiMo-V2.6-Pro / MiMo-V2.6-Flash** and **DeepSeek V4.1 Flash / V4
Pro** among its included models (see <https://opencode.ai/docs/console/go/>). JanitorAI's
model dropdown is populated from `GET /v1/models`, which the bridge forwards from
OpenCode, so the owner picked an OpenCode-hosted `MiMo-V2.6-*` model from a list that
looks like it belongs to OpenCode. On send, the bridge saw `mimo…` and forwarded the
request — *and the OpenCode key* — to `api.xiaomimimo.com`.

## 4. Reproduction (safe, dummy key, against the live bridge)

Requests made with `Authorization: Bearer sk-fake-…` and a one-line chat payload; no
real key, no billable traffic, no data:

| path | model | slot chosen | upstream status | body |
|---|---|---|---|---|
| `/v1/chat/completions` | `mimo-v2-flash` | **xiaomi** | 401 | 165 bytes |
| `/v1/chat/completions` | `deepseek-v4.1-flash` | **deepseek** | 401 | 203 bytes |
| `/v1/chat/completions` | `hemmingway-x` | **hemmingway** | 401 | 72 bytes |

The 165-byte Xiaomi body is byte-for-byte the shape JanitorAI displayed:

```json
{
    "error": {
        "message": "Invalid API Key",
        "param": "Please provide valid API Key",
        "code": "401",
        "type": "invalid_key"
    }
}
```

DeepSeek's 203-byte body (`Authentication Fails, Your api key: ****0000 is invalid`) is
exactly the size of the 2026-11-01 log entry, so that incident had the same cause.

## 5. Impact

* **401s on a valid OpenCode key** whenever a Go-served model's name starts with
  `mimo`, `xiaomi`, `deepseek` or `hemmingway`.
* **Silent key leakage to third-party APIs.** The OpenCode key (and any other key the
  owner configures on a generic `/v1` URL) is sent to whichever provider the model name
  matches. A rejected request means the key was transmitted to an unrelated vendor.
* **Impossible to debug from the UI or the current log** — the bridge logs the slot but
  not the model, the routing reason, the key fingerprint or the upstream error body, so
  "which provider got my key?" is unanswerable without replaying the request.

## 6. Not the same bug: the 403 (EntitlementError)

The 99-byte request at 12:47 that OpenCode answered with 403 is a genuine OpenCode
gate: per its docs, "Keys Go doesn't cover return HTTP 403" with
`{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}`
(~123 bytes) — matching the logged 123b. Likely a key without Go coverage (e.g. a
Console/Zen key pasted into the Go slot). Diagnostics must distinguish 401 (wrong
destination/key) from 403 (key valid, plan missing).

There was also a genuine OpenCode 401 on 2026-11-17 (two streaming requests, then
success after a key change) — see §2 note on key rotation. The proposal below keeps
these distinguishable.

## 7. Proposed fix (not applied yet)

Immediate (hotfix, ~10 lines, deploy on approval):

1. **Make model-name routing opt-in and default OFF** (`ZEN_MODEL_ROUTING=1` to enable),
   or delete step 4. Explicit paths + key prefixes remain; `/v1` behaves as OpenCode Go,
   which is what a Go user expects. This alone kills the 401s and the key leak.
2. **Log the model and the routing reason** on every request
   (`route=default|path|header|key-prefix|model-prefix:<prefix>`), plus a key fingerprint
   (first 8 hex of SHA-256), never the key.
3. **Enrich upstream errors** for JanitorAI: keep the status and the upstream body, but
   append the bridge's context to `error.message`, e.g.
   `[zen] routed to xiaomi because model matched "mimo"; this key last succeeded on
   opencode. Use /xiaomi/v1 with a xiaomi key, or the opencode model id.` JanitorAI
   already surfaces the upstream message, so the fix reaches the user in-chat.
4. Add a regression test: `POST /v1/chat/completions` + `model: MiMo-V2.6-Flash` +
   any key must **not** select the xiaomi slot under default settings.

Structural (part of the rewrite, see PLAN.md):

* Routing becomes explicit in the control panel: one column per config with "slot",
  "why", key fingerprint affinity. Key affinity is learned: a key that succeeded on
  OpenCode should never be silently sent to Xiaomi.
* Request ring buffer + `/api/requests` with route reason, model, key fingerprint,
  upstream status and a redacted error body. Error enrichment is generated from it.
* Optional per-model capability catalog synced from `/v1/models` (OpenCode Go lists the
  modality metadata for its models), so the UI can warn "this model is hosted by
  OpenCode; it will not consume `/xiaomi` features".
* `zen doctor` check that flags: model names matching another slot on a generic `/v1`
  URL, a key that has only ever succeeded on a different slot, and keys with no Go
  entitlement (403).

## 8. Other live findings from this investigation

* **Large-image requests time out upstream.** `write operation timed out` appears for
  ~2 MB / ~5 MB JSON bodies to Xiaomi (`timeout=(10,120)`, socket write). This points at
  payload size as a reliability problem — a content-addressed store with smaller derived
  variants (webp, capped dimension/bytes) should be part of the multimodal/caching work,
  not just a token optimisation.
* **The image store has real duplication:** 64 images / 56 MB, 9 duplicate SHA-256s
  (~14% of files) — content-addressed storage would already save ~14% here and more once
  visitors repeat.
* **Deployment is a tmux session under a systemd `server-tmux.service`** (not a real
  service for the bridge), no remote status/log access, no request history. Observability
  is SSH-only. The control panel/CLI work in the rewrite should make the bridge a
  first-class service (systemd unit, structured logs, health/diagnostics API).
* **`/v1/models` is only ever fetched once per JanitorAI config change** (few entries in
  the log), so the model dropdown can be stale; capability metadata should be cached and
  refreshed by the bridge/control panel.
