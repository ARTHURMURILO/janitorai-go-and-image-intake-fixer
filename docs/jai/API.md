# JanitorAI internal API map (working draft)

**Status:** initial map from the public frontend bundle v10.0.0.228 and observed network traffic.
Payload shapes still need a logged-in capture to be authoritative; treat everything here as
"observed/reconstructed", not documentation. Machine-readable copy: `docs/jai/generated/api-map.json`.

**ToS note:** JanitorAI's Terms of Service explicitly permit *configuring an API proxy in settings*
(which this project relies on) but forbid automated/unofficial clients that sign in or send requests
on your behalf. This map is for personal tooling and read-only understanding; do not build
unattended account automation. See `docs/exploration/external.md` §2.1.

## Hosts and bases

| base | purpose |
|---|---|
| `https://janitorai.com/hampter` | main internal API (profile, chats, characters, personas, settings) |
| `https://janitorai.com/hampter/api-settings` | proxy/API configuration CRUD |
| `https://janitorai.com/notifs` + `wss://janitorai.com/notifs/ws/hub?client-session=…` | notifications and live updates |
| `https://janitorai.com/closet/api/features/<key>` | feature flags / SDK config |
| `https://janitorai.com/dustpan/v1/track` | telemetry |
| `<generation base>/generateAlpha` | Janitor's own generation stream (SSE, used for JLLM/Janitor models, bypassed by custom proxies) |
| `https://mcmzxtzommpnxkynddbo.supabase.co` | Supabase auth/storage backend |

Auth: Supabase session cookie chunks `sb-<project>-auth-token.0/.1` (httpOnly false) plus
`cf_clearance`/`__cf_bm`; the frontend bundle embeds the public Supabase anon key (public by design).
Never copy, log, or commit session token values.

## Known / reconstructed endpoints

| method | path | notes |
|---|---|---|
| GET | `/hampter/api-settings` | current API settings (includes proxy config list) |
| PATCH | `/hampter/api-settings` | update API settings |
| POST | `/hampter/api-settings/proxy-configs` | create proxy config |
| PATCH | `/hampter/api-settings/proxy-configs/{id}` | update proxy config |
| DELETE | `/hampter/api-settings/proxy-configs/{id}` | delete proxy config |
| POST | `/hampter/api-settings/prompts/import` | import prompt |
| GET | `/hampter/my_chats` | chat list |
| GET | `/hampter/chats/{id}` | chat detail / messages |
| GET | `/hampter/notifs/api/notifications/count/{userId}` | unread count |
| GET | `/hampter/profiles/mine` | own profile |
| GET | `/hampter/personas` | personas |
| POST | `<generation base>/generateAlpha` | SSE generation stream; headers include `Authorization: Bearer <session access token>`, `x-app-version`, `X-Request-ID`, `Accept: text/event-stream` |

Proxy config fields seen in the editor: `name`, `apiUrl`, `apiKey`, `model`, `reasoning`
(protocol + supported effort levels + optional default effort), `jailbreakPrompt` (custom prompt),
`id`. The UI appends `/chat/completions` to the proxy URL when the user clicks the helper button.

### `generateAlpha` suggestion modes (native assistant, 2026-12-14)

Composer “Enhance” and message-editor “Assistant” are not separate endpoints: both are
`POST /generateAlpha` (SSE) with `generateMode: "SUGGESTION"` in the request body.

- Composer write: `suggestionMode: "write"`, `chatMessages` = all main messages + the draft as
  `newMessage`, no instruction field. Result streams into the composer; Keep/Regenerate/Discard
  decides whether it stays.
- Editor revise: `suggestionMode: "revise"`, `chatMessages` = **only the target message**
  (the call site passes an empty history array), plus `suggestionPerspective` ("bot"/"user")
  and `suggestionInstruction` (preset instruction or the ≤500-char Ask text). Both modes also
  carry `chat.summary` (truncated), `character_id` (card resolved server-side), persona/profile
  and the full `userConfig` — with a custom proxy that includes the proxy URL/key/model, so
  native enhance traffic passes through the configured Zen bridge like normal chat.
- Client context budget before trimming: 80k chars (free) or 4M chars (premium/proxy/router),
  newest messages kept. `GET /generateAlpha/budget` reports `enhancement_credits` (the
  enhanced-swipes pool). Server-side prompt assembly for SUGGESTION modes is not in the public
  bundle.

## What the bridge relies on

Custom proxies make JanitorAI POST an OpenAI-style `chat/completions` body to the configured URL
with the user's provider key in `Authorization`; that is the entire sanctioned integration surface.
The Zen bridge only needs that request (and its streaming response) — it never needs internal API
credentials. This is why the bridge can stay low-risk while the browser extensions do the UI work.

## Open questions for a logged-in capture

1. Exact chat message payload fields and SSE event format (`generateAlpha` and the proxy path).
2. `/hampter/chats/{id}` response shape (messages, swipes, metadata) for the future agent.
3. Character/lorebook/persona endpoints used by the settings UI.
4. Rate limits/abuse signals around the proxy path (error bodies, retry hints).
