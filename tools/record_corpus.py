#!/usr/bin/env python3
"""Record the golden HTTP corpus from the legacy Python bridge (dev tool).

Hermetic: loads `zen-cors-proxy.py` in-process (Flask test_client) with temp
config/image dirs, monkeypatches `requests.request` with a scripted fake
upstream and `fetch_image_data_url` with a deterministic fake fetcher. No
network, no real keys, no side effects outside a temp dir.

Output: `tests/corpus/bridge-v2.10.json` — one object per case:
    {name, request{method,path,headers,body_b64}, response{status,headers,body,
     body_encoding,body_json}, upstream_seen[{method,path,headers,body_b64}]}

Used by `tests/duel/run_duel.py` to replay the same requests against the Rust
server and compare status/shape/upstream-visible behavior.

Usage: .venv/bin/python tools/record_corpus.py
"""
import base64
import importlib.util
import json
import os
import pathlib
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / "tests" / "corpus" / "bridge-v2.10.json"

TMP = pathlib.Path(tempfile.mkdtemp(prefix="zen-corpus-"))
os.environ.update(
    IMAGE_PUBLIC_HOST="https://test-ngrok.example.dev",
    IMAGE_DIR=str(TMP / "images"),
    ZEN_CONFIG_DIR=str(TMP / "config"),
    SESSION_FILE=str(TMP / "session"),
    UPSTREAM_URL="http://mock-upstream.invalid/v1",
    HEMMINGWAY_URL="http://mock-upstream.invalid/v1",
    DEEPSEEK_URL="http://mock-upstream.invalid/v1",
    XIAOMI_URL="http://mock-upstream.invalid/v1",
    IMAGE_INTAKE="1",
    ZEN_MODEL_ROUTING="0",
    ZEN_ERROR_ENRICH="1",
    ZEN_DEBUG_TOKEN="",
)
os.environ.pop("ZEN_DEBUG_TOKEN", None)

spec = importlib.util.spec_from_file_location(
    "zenproxy", ROOT / "zen-cors-proxy.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
client = m.app.test_client()

TINY_PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010806000000"
    "1f15c4890000000a49444154789c63000100000500010d0a2db4000000"
    "0049454e44ae426082")


# ---------------------------------------------------------------------------
# Scripted upstream
# ---------------------------------------------------------------------------
class FakeResponse:
    def __init__(self, status=200, body=b"{}", headers=None, chunks=None):
        self.status_code = status
        self._body = body if isinstance(body, bytes) else str(body).encode()
        self.headers = headers or {"Content-Type": "application/json"}
        self.text = self._body.decode("utf-8", "replace")
        self.content = self._body
        self._chunks = chunks

    def json(self):
        return json.loads(self.text)

    def iter_content(self, chunk_size=None):
        if self._chunks is not None:
            for chunk in self._chunks:
                yield chunk
        else:
            yield self._body


calls = []
queue = []


def fake_request(method, url, **kw):
    calls.append({
        "method": method,
        "url": url,
        "headers": kw.get("headers") or {},
        "body_b64": base64.b64encode(kw.get("data") or b"").decode(),
    })
    if not queue:
        return FakeResponse(200, b'{"choices":[]}')
    item = queue.pop(0)
    return item() if callable(item) else item


m.requests.request = fake_request
m.fetch_image_data_url = lambda url: "data:image/png;base64,FAKE-" + url[-8:]

# Fixed, safe name already present in the store: lets us record GET /img/<name>
# deterministically despite upload names being random.
IMAGES = pathlib.Path(os.environ["IMAGE_DIR"])
IMAGES.mkdir(parents=True, exist_ok=True)
FIXED_NAME = "1789954124-49d1671d63.png"
(IMAGES / FIXED_NAME).write_bytes(TINY_PNG)
(IMAGES / (FIXED_NAME + ".json")).write_text(
    json.dumps({"mime": "image/png", "orig": "fixed.png",
                "size": len(TINY_PNG), "at": "2026-12-02T00:00:00Z"}))

CASES = []
STABLE_HEADERS = (
    "content-type", "access-control-allow-origin",
    "access-control-expose-headers", "x-zen-slot", "x-zen-route-reason",
    "x-zen-upstream-status", "cache-control", "content-disposition",
)


def capture_headers(response):
    out = {}
    for key, value in response.headers.items():
        if key.lower() in STABLE_HEADERS:
            out[key.lower()] = value
    return out


def record(name, method, path, headers=None, body=b"", responses=None,
           compare="json", mock=None):
    calls.clear()
    queue.clear()
    for response in responses or []:
        queue.append(response)
    request_headers = {"Authorization": "Bearer sk-testkey-123456",
                       "Content-Type": "application/json"}
    request_headers.update(headers or {})
    if method == "GET":
        response = client.get(path, headers=request_headers)
    elif method == "POST":
        response = client.post(path, data=body, headers=request_headers)
    elif method == "OPTIONS":
        response = client.options(path, headers=request_headers)
    else:
        raise ValueError(method)
    raw = response.get_data()
    case = {
        "name": name,
        "compare": compare,
        "duel_ignore_body": name == "proxy_html_error",
        "ignore_headers": (["x-zen-route-reason", "x-zen-slot"]
                           if name == "proxy_forward_refused" else []),
        "request": {
            "method": method,
            "path": path,
            "headers": request_headers,
            "body_b64": base64.b64encode(body).decode(),
        },
        "response": {
            "status": response.status_code,
            "headers": capture_headers(response),
            "body_b64": base64.b64encode(raw).decode(),
        },
        "mock_upstream": mock or [],
        "duel": "skip" if name.startswith("intake_") else "run",
        "upstream_seen": [
            {
                "method": call["method"],
                "url": call["url"],
                "headers": {
                    key.lower(): value
                    for key, value in (call["headers"] or {}).items()
                    if key.lower() in ("authorization", "x-opencode-session",
                                       "user-agent", "x-forwarded-for",
                                       "x-upstream", "x-zen-forward-origin")
                },
                "body_b64": call["body_b64"],
            }
            for call in calls
        ],
    }
    CASES.append(case)
    print("recorded", name, "->", response.status_code)


# ---------------------------------------------------------------------------
# Cases
# ---------------------------------------------------------------------------
record("healthz", "GET", "/healthz", compare="version")
record("capabilities", "GET", "/capabilities", compare="subset")
record("root_info", "GET", "/", compare="subset")
record("route_preview_default", "POST", "/route/preview",
       body=json.dumps({"path": "/v1/chat/completions",
                         "model": "MiMo-V2.6-Flash",
                         "authorization": "Bearer sk-testkey-123456"}).encode(),
       compare="json")
record("proxy_buffered_success", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "m", "messages": [
           {"role": "user", "content": "hi"}]}).encode(),
       responses=[lambda: FakeResponse(200, b'{"choices":[{"message":"ok"}]}')],
       compare="json+upstream",
       mock=[{"status": 200, "headers": {"Content-Type": "application/json"},
              "body_b64": base64.b64encode(b'{"choices":[{"message":"ok"}]}').decode()}])
record("proxy_401_enriched", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "MiMo-V2.6-Flash", "messages": [
           {"role": "user", "content": "hi"}]}).encode(),
       responses=[lambda: FakeResponse(401, json.dumps({
           "error": {"message": "Invalid credential",
                     "type": "authentication_error"}}).encode())],
       compare="json+upstream",
       mock=[{"status": 401, "headers": {"Content-Type": "application/json"},
              "body_b64": base64.b64encode(json.dumps({
                  "error": {"message": "Invalid credential",
                            "type": "authentication_error"}}).encode()).decode()}])
record("proxy_html_error", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "m", "messages": []}).encode(),
       responses=[lambda: FakeResponse(401, b"<html>WAF</html>",
                                       {"Content-Type": "text/html"})],
       compare="json+upstream",
       mock=[{"status": 401, "headers": {"Content-Type": "text/html"},
              "body_b64": base64.b64encode(b"<html>WAF</html>").decode()}])
record("proxy_stream", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "m", "stream": True, "messages": []}).encode(),
       headers={"Accept": "text/event-stream"},
       responses=[lambda: FakeResponse(
           200, b"", {"Content-Type": "text/event-stream"},
           chunks=[b"data: a\n\n", b"data: b\n\n", b"data: [DONE]\n\n"])],
       compare="stream+upstream",
       mock=[{"status": 200, "headers": {"Content-Type": "text/event-stream"},
              "chunks_b64": [base64.b64encode(c).decode() for c in
                             [b"data: a\n\n", b"data: b\n\n", b"data: [DONE]\n\n"]]}])
record("proxy_404_no_route", "POST", "/not-an-api/chat/completions",
       body=json.dumps({"model": "m", "messages": []}).encode(),
       compare="json")
record("proxy_forward_refused", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "m", "messages": []}).encode(),
       headers={"X-Zen-Forward-Origin": "http://127.0.0.1:9"},
       compare="json")
record("intake_image_attached", "POST", "/v1/chat/completions",
       body=json.dumps({"model": "m", "messages": [
           {"role": "user",
            "content": "look ![cat](https://example.com/cat.png)"}]}).encode(),
       responses=[lambda: FakeResponse(200, b'{"choices":[]}')],
       compare="json+upstream",
       mock=[{"status": 200, "headers": {"Content-Type": "application/json"},
              "body_b64": base64.b64encode(b'{"choices":[]}').decode()}])
record("upload_json", "POST", "/img/upload",
       body=json.dumps({"name": "cat.png",
                        "data": base64.b64encode(TINY_PNG).decode()}).encode(),
       compare="upload")
record("img_get_fixed", "GET", f"/img/{FIXED_NAME}", compare="bytes")
record("img_get_bad_name", "GET", "/img/notes.txt", compare="json")
record("debug_gate_xff", "GET", "/debug/last",
       headers={"X-Forwarded-For": "8.8.8.8"}, compare="json")
record("cors_preflight", "OPTIONS", "/v1/chat/completions",
       headers={"Origin": "https://janitorai.com",
                "Access-Control-Request-Method": "POST",
                "Access-Control-Request-Headers": "authorization,content-type"},
       compare="preflight")
record("cors_preflight_img", "OPTIONS", "/img/token",
       headers={"Origin": "https://evil.tld",
                "Access-Control-Request-Method": "GET"},
       compare="preflight")

OUT.parent.mkdir(parents=True, exist_ok=True)
payload = {
    "generated_from": "zen-cors-proxy.py v" + m.VERSION,
    "cases": CASES,
}
OUT.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
print(f"wrote {len(CASES)} cases -> {OUT.relative_to(ROOT)}")
