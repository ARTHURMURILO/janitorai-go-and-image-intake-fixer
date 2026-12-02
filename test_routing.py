"""Routing + diagnostics regression tests for bridge 2.10 (hermetic).

Pins the 2026-12-02 incident: a model name must NOT re-route a request to a
different provider unless model routing is explicitly enabled, and a failed
request must carry route context (slot, reason, model, key fingerprint,
redacted upstream body) so JanitorAI's 401 can be explained in-chat.

Run: .venv/bin/python test_routing.py
"""
import importlib.util
import json
import os
import pathlib
import tempfile

_tmp = pathlib.Path(tempfile.mkdtemp(prefix="zen-route-"))
os.environ["IMAGE_PUBLIC_HOST"] = "https://test-ngrok.example.dev"
os.environ["IMAGE_DIR"] = str(_tmp / "images")
os.environ["ZEN_CONFIG_DIR"] = str(_tmp / "config")
os.environ.pop("ZEN_MODEL_ROUTING", None)
os.environ.pop("ZEN_DEBUG_TOKEN", None)
os.environ["ZEN_ERROR_ENRICH"] = "1"

spec = importlib.util.spec_from_file_location(
    "zenproxy", pathlib.Path(__file__).with_name("zen-cors-proxy.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
client = m.app.test_client()

_fail = []


def check(name, cond, detail=""):
    if cond:
        print("  OK", name)
    else:
        print("  FAIL", name, ("- " + str(detail)) if detail else "")
        _fail.append(name)


# Deterministic fake fetcher so intake never touches the network.
_fetch_calls = []


def fake_fetch(url):
    _fetch_calls.append(url)
    return "data:image/png;base64,FAKE" + url[-8:]


m.fetch_image_data_url = fake_fetch


class FakeResponse:
    def __init__(self, status=200, body=b"", headers=None, chunks=None):
        self.status_code = status
        self._body = body if isinstance(body, bytes) else str(body).encode()
        self.headers = headers or {"content-type": "application/json"}
        self.text = self._body.decode("utf-8", "replace")
        self.content = self._body
        self._chunks = chunks

    def json(self):
        return json.loads(self.text)

    def iter_content(self, chunk_size=None):
        if self._chunks is not None:
            for c in self._chunks:
                yield c
        else:
            yield self._body


_calls = []
_queue = []


def fake_request(method, url, **kw):
    _calls.append({"method": method, "url": url, "kw": kw})
    if not _queue:
        return FakeResponse(200, b'{"ok":true}')
    item = _queue.pop(0)
    if callable(item):
        return item(url)
    return item


m.requests.request = fake_request


def call_proxy(path, payload, headers=None):
    h = {"Authorization": "Bearer sk-testkey-123456", "Content-Type": "application/json"}
    h.update(headers or {})
    return client.post(path, data=json.dumps(payload), headers=h)


def preview(path, model, auth="Bearer sk-testkey-123456", headers=None):
    return client.post("/route/preview", json={
        "path": path, "model": model, "authorization": auth,
        "headers": headers or {},
    }).json


# ---------------------------------------------------------------------------
# 1. Routing safety: model names must not hijack the default /v1 slot
# ---------------------------------------------------------------------------
print("1) model-name routing is off by default (the 401 regression)")
Queue = None
for model in ("mimo-v2.6-flash", "MiMo-V2.6-Pro", "deepseek-v4.1-flash",
              "hemmingway-1.5"):
    d = preview("/v1/chat/completions", model)
    check("default /v1 + %r -> opencode/default" % model,
          d["slot"] == "opencode" and d["reason"] == "default", d)
    check("  ... no model-prefix warning", d["warnings"] == [], d["warnings"])

d = preview("/v1/chat/completions", "mimo-v2.6-flash")
check("model prefix is still reported for diagnostics",
      (d.get("model_prefix_match") or {}).get("slot") == "xiaomi", d)

# 2. explicit paths still win
print("2) explicit path slots still route")
checks = [
    ("/xiaomi/v1", "mimo-v2.6-flash", "xiaomi", "path:/xiaomi"),
    ("/deepseek/v1/chat/completions", "deepseek-v4.1-flash", "deepseek",
     "path:/deepseek"),
    ("/hemmingway/v1", "hemmingway-1.5", "hemmingway", "path:/hemmingway"),
    ("/v1", "anything", "opencode", "default"),
]
for path, model, slot, reason in checks:
    d = preview(path, model)
    check("%s -> %s (%s)" % (path, slot, reason),
          d["slot"] == slot and d["reason"] == reason, d)

# 3. key prefix + explicit header
print("3) key prefix and X-Upstream header")
d = preview("/v1", "x", auth="Bearer hemmingway_live_abc123")
check("hemmingway key prefix -> hemmingway", d["slot"] == "hemmingway", d)
d = preview("/v1", "x", headers={"X-Upstream": "deepseek"})
check("X-Upstream header -> deepseek", d["slot"] == "deepseek", d)

# 4. opt-in model routing still works if deliberately enabled
print("4) opt-in model routing")
m.MODEL_ROUTING = True
d = preview("/v1/chat/completions", "mimo-v2.6-flash")
check("MODEL_ROUTING=1 -> xiaomi/model-prefix",
      d["slot"] == "xiaomi" and d["reason"].startswith("model-prefix"), d)
m.MODEL_ROUTING = False

# ---------------------------------------------------------------------------
# 5. Proxy path: the wrong provider is never contacted by default
# ---------------------------------------------------------------------------
print("5) proxy /v1 + MiMo goes to OpenCode (not Xiaomi) and is diagnosable")
_calls.clear()
_queue.clear()
_queue.append(FakeResponse(401, json.dumps({
    "error": {"message": "Invalid credential", "type": "authentication_error"}})))
r = call_proxy("/v1/chat/completions",
               {"model": "mimo-v2.6-flash",
                "messages": [{"role": "user", "content": "hi"}]})
check("upstream URL is opencode", _calls and "opencode.ai" in _calls[0]["url"],
      _calls)
check("response is 401", r.status_code == 401, r.status_code)
check("X-Zen-Slot header", r.headers.get("X-Zen-Slot") == "opencode",
      dict(r.headers))
check("X-Zen-Route-Reason header", r.headers.get("X-Zen-Route-Reason") == "default")
check("X-Zen-Request-Id header", bool(r.headers.get("X-Zen-Request-Id")))
check("X-Zen-Key-Fp header", r.headers.get("X-Zen-Key-Fp") not in (None, "", "none"),
      r.headers.get("X-Zen-Key-Fp"))
body = json.loads(r.get_data(as_text=True))
msg = body["error"]["message"]
check("upstream message preserved", "Invalid credential" in msg, msg)
check("enriched with route context", "[zen:" in msg and "opencode" in msg, msg)
check("enrichment names the model", "mimo-v2.6-flash" in msg, msg)

# 6. diagnostics ring + last401
print("6) diagnostics")
last = client.get("/debug/last?n=5&errors=1").json
check("/debug/last returns the exchange", last["count"] >= 1, last)
entry = last["entries"][-1]
for field in ("req_id", "slot", "route_reason", "model", "key_fp",
              "upstream_status", "upstream_body", "hints"):
    check("ring entry has %s" % field, field in entry, list(entry))
check("ring keeps only a redacted error body",
      "Invalid credential" in (entry["upstream_body"] or ""), entry["upstream_body"])
check("no bearer token in ring", "sk-testkey" not in json.dumps(last), "leak")
check("last401 recorded", client.get("/debug/last401").json["count"] >= 1)
rid = entry["req_id"]
check("request detail by id", client.get("/debug/requests/%s" % rid).status_code == 200)

# 7. owner gate for /debug
print("7) debug endpoints are owner-only")
r = client.get("/debug/last", headers={"X-Forwarded-For": "203.0.113.9"})
check("tunneled request gets 404", r.status_code == 404, r.status_code)
r = client.get("/debug/config")
cfg = r.json
check("/debug/config flags", cfg["flags"]["MODEL_ROUTING"] is False, cfg["flags"])
check("/debug/config upstreams", "opencode" in cfg["upstreams"], cfg["upstreams"])
check("/debug/config warnings", any("ZEN_DEBUG_TOKEN" in w for w in cfg["warnings"]),
      cfg["warnings"])

# 8. 404 has no intake side effects (fetch happened before routing in 2.9)
print("8) unroutable paths never fetch media")
_fetch_calls.clear()
_queue.clear()
r = client.post("/not-an-api/chat/completions", data=json.dumps({
    "model": "m", "messages": [{"role": "user",
                                "content": "![x](https://example.com/a.png)"}]}),
    headers={"Authorization": "Bearer k"})
check("unroutable -> 404", r.status_code == 404, r.status_code)
check("no image fetch for unroutable path", _fetch_calls == [], _fetch_calls)

# 9. streaming passthrough still works and carries diagnostics headers
print("9) streaming responses")
_calls.clear()
_queue.clear()
_queue.append(FakeResponse(200, b"", {"content-type": "text/event-stream"},
                           chunks=[b"data: a\n\n", b"data: b\n\n", b"data: [DONE]\n\n"]))
r = call_proxy("/v1/chat/completions",
               {"model": "m", "stream": True,
                "messages": [{"role": "user", "content": "hi"}]})
check("stream status 200", r.status_code == 200)
check("stream content-type", "text/event-stream" in r.headers.get("Content-Type", ""))
check("stream slot header", r.headers.get("X-Zen-Slot") == "opencode")
data = r.get_data()
check("stream body forwarded", b"[DONE]" in data, data[-40:])

# 9b. a *streamed* 401 is buffered and enriched (real chat traffic streams)
print("9b) streaming 401 error enrichment")
_calls.clear()
_queue.clear()
_queue.append(FakeResponse(401, json.dumps({
    "error": {"type": "authentication_error", "message": "Invalid credential"}}),
    {"content-type": "application/json"},
    chunks=[json.dumps({"error": {"type": "authentication_error",
                                  "message": "Invalid credential"}}).encode()]))
r = call_proxy("/v1/chat/completions",
               {"model": "mimo-v2.6-flash", "stream": True,
                "messages": [{"role": "user", "content": "hi"}]})
body = r.get_data(as_text=True)
check("stream 401 stays 401", r.status_code == 401, r.status_code)
check("stream 401 is JSON", "application/json" in r.headers.get("Content-Type", ""),
      r.headers.get("Content-Type"))
check("stream 401 gets route context", "[zen:" in body and "opencode" in body, body)
check("stream 401 keeps upstream message", "Invalid credential" in body, body)

# 10. error enrichment can be turned off (raw passthrough)
print("10) ZEN_ERROR_ENRICH=0 passthrough")
_calls.clear()
_queue.clear()
_queue.append(FakeResponse(401, json.dumps({"error": {"message": "raw msg"}})))
m.ERROR_ENRICH = False
r = call_proxy("/v1/chat/completions", {"model": "m", "messages": [
    {"role": "user", "content": "hi"}]})
raw = json.loads(r.get_data(as_text=True))
check("raw message untouched when disabled", raw["error"]["message"] == "raw msg",
      raw)
m.ERROR_ENRICH = True

# 11. forward refusal never contacts the target
print("11) refused forward is cheap")
_calls.clear()
r = client.post("/v1/chat/completions", data='{"model":"m","messages":[]}',
                headers={"Authorization": "Bearer k",
                         "X-Zen-Forward-Origin": "http://127.0.0.1:9"})
check("refused forward -> 403", r.status_code == 403, r.status_code)
check("refused forward made no upstream call", _calls == [], _calls)

# 12. capabilities advertisement
print("12) capabilities")
caps = client.get("/capabilities").json
check("capabilities version", caps["v"] == m.VERSION, caps.get("v"))
check("images advertised", caps["features"]["images"] is True, caps["features"])
check("model routing advertised off", caps["features"]["model_routing"] is False)
check("route preview advertised", caps["features"]["route_preview"] is True)
slots = {s["name"]: s for s in caps.get("slots", [])}
check("capabilities advertise the full slot table",
      {"opencode", "hemmingway", "deepseek", "xiaomi", "subq", "inferx"} <= set(slots),
      list(slots))
check("slot table names path aliases", slots["deepseek"]["paths"] == ["/deepseek", "/ds"],
      slots["deepseek"])
check("subq/inferx advertise their compat profile",
      slots["subq"].get("compat") == "subq" and slots["inferx"].get("compat") == "inferx",
      (slots["subq"].get("compat"), slots["inferx"].get("compat")))

# 13. new provider routing + quirk profiles
print("13) SubQ + InferX slots and compat shims")
for path, slot in (("/subq/v1", "subq"), ("/sq/v1", "subq"),
                   ("/inferx/v1", "inferx"), ("/ix/v1", "inferx")):
    d = preview(path, "x")
    check("%s -> %s" % (path, slot), d["slot"] == slot, d)
check("subq model prefix lists only subq",
      m._model_prefix_hit("subq-savant-1.4")[0] == "subq",
      m._model_prefix_hit("subq-savant-1.4"))
check("inferx takes no model prefixes (avoids deepseek/qwen collisions)",
      m.UPSTREAMS["inferx"]["model_prefixes"] == (),
      m.UPSTREAMS["inferx"]["model_prefixes"])

subq_raw = json.dumps({
    "model": "subq-savant-1.4", "temperature": 0.2, "logprobs": True,
    "top_logprobs": 3, "logit_bias": {"1": 1}, "web_search_options": {},
    "functions": [], "function_call": "auto", "audio": {},
    "modalities": ["text", "audio"], "max_completion_tokens": 0,
    "reasoning_effort": "none",
    "messages": [{"role": "user", "content": [
        {"type": "text", "text": "hi"},
        {"type": "image_url", "image_url": {"url": "https://x/a.png"}},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA"}},
        {"type": "input_audio", "input_audio": {"data": "AA", "format": "wav"}},
        {"type": "file", "file": {"file_data": "data:application/pdf;base64,JV"}},
        {"type": "file", "file": {"file_data": "data:text/plain;base64,aGk="}},
    ]}],
}).encode()
out, notes = m.adapt_body_for_slot("subq", subq_raw)
v = json.loads(out)
parts = v["messages"][0]["content"]
check("subq forces temperature 1", v["temperature"] == 1, v.get("temperature"))
check("subq drops restricted params",
      not any(k in v for k in ("logprobs", "top_logprobs", "logit_bias",
                               "web_search_options", "functions",
                               "function_call", "audio", "modalities")),
      sorted(v))
check("subq moves max_completion_tokens and floors at 1", v.get("max_tokens") == 1,
      v.get("max_tokens"))
check("subq maps reasoning none -> low", v.get("reasoning_effort") == "low",
      v.get("reasoning_effort"))
check("subq keeps inline image, drops remote/audio/non-pdf",
      parts[1]["type"] == "text" and parts[2]["type"] == "image_url"
      and parts[3]["type"] == "text" and parts[4]["type"] == "file"
      and parts[5]["type"] == "text", [p.get("type") for p in parts])
check("subq notes explain the rewrite", len(notes) >= 5, notes)

inferx_raw = json.dumps({
    "model": "deepseek-v4-flash", "reasoning_effort": "high",
    "max_completion_tokens": 128,
    "messages": [{"role": "developer", "content": "be nice"},
                 {"role": "user", "content": "hi"}],
}).encode()
out, notes = m.adapt_body_for_slot("inferx", inferx_raw)
v = json.loads(out)
check("inferx downgrades developer -> system", v["messages"][0]["role"] == "system",
      v["messages"][0])
check("inferx uses max_tokens", v.get("max_tokens") == 128
      and "max_completion_tokens" not in v, v)
check("inferx maps thinking to chat_template_kwargs",
      v["chat_template_kwargs"]["thinking"]["enabled"] is True, v)
check("inferx drops reasoning_effort", "reasoning_effort" not in v, v)

glm_raw = json.dumps({"model": "glm-52", "reasoning_effort": "none",
                      "messages": [{"role": "user", "content": "hi"}]}).encode()
out, _ = m.adapt_body_for_slot("inferx", glm_raw)
check("inferx maps reasoning none -> thinking disabled",
      json.loads(out)["chat_template_kwargs"]["thinking"]["enabled"] is False,
      json.loads(out))
out, notes = m.adapt_body_for_slot("opencode", subq_raw)
check("other slots are untouched", out == subq_raw and notes == [], notes)

print()
if _fail:
    print("RESULT: %d FAILED -> %s" % (len(_fail), ", ".join(_fail)))
    raise SystemExit(1)
print("RESULT: all routing/diagnostics checks passed")
