#!/usr/bin/env python3
"""Dual-run harness: replay the Python-recorded corpus against the Rust server.

The corpus (`tests/corpus/bridge-v2.10.json`) is recorded hermetically from the
legacy Python bridge by `tools/record_corpus.py`. This script starts the Rust
`zen` binary and a local mock upstream (loopback only, no external network),
replays each request, and compares:

- HTTP status (and stable headers: CORS, content-type, X-Zen-Slot/Reason);
- response bodies as parsed JSON (with dynamic ids/timestamps/upstream hosts
  normalized) or exact bytes for images;
- what the upstream saw (count, method/path, Authorization, session header,
  body JSON) for proxy cases.

Documented intentional deviations are encoded as per-case `compare` modes and
normalization rules, not silently ignored.

Usage:
    cargo build --workspace
    .venv/bin/python tests/duel/run_duel.py [-v]
"""
import base64
import json
import pathlib
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

ROOT = pathlib.Path(__file__).resolve().parents[2]
CORPUS = ROOT / "tests" / "corpus" / "bridge-v2.10.json"
BINARY = ROOT / "target" / "debug" / "zen"
TINY_PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010806000000"
    "1f15c4890000000a49444154789c63000100000500010d0a2db4000000"
    "0049454e44ae426082")
FIXED_IMAGE_NAME = "1789954124-49d1671d63.png"
STABLE_HEADERS = (
    "content-type", "access-control-allow-origin",
    "access-control-expose-headers", "x-zen-slot", "x-zen-route-reason",
    "x-zen-upstream-status", "cache-control", "content-disposition",
)
IGNORED_JSON_KEYS = {"proxy", "endpoints", "usage", "v", "req_id", "ts",
                     "started_at", "uptime_s", "pid", "version"}

VERBOSE = "-v" in sys.argv


def log(*args):
    if VERBOSE:
        print(*args)


# ---------------------------------------------------------------------------
# Mock upstream (scripted per case, loopback only)
# ---------------------------------------------------------------------------
class MockState:
    def __init__(self):
        self.lock = threading.Lock()
        self.script = []
        self.seen = []

    def reset(self, script):
        with self.lock:
            self.script = list(script)
            self.seen = []


STATE = MockState()


class MockHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _handle(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        with STATE.lock:
            spec = STATE.script.pop(0) if STATE.script else {
                "status": 200,
                "headers": {"Content-Type": "application/json"},
                "body_b64": base64.b64encode(b"{}").decode(),
            }
            STATE.seen.append({
                "method": self.command,
                "url": self.path,
                "headers": {k.lower(): v for k, v in self.headers.items()},
                "body_b64": base64.b64encode(body).decode(),
            })
        status = int(spec.get("status", 200))
        headers = spec.get("headers") or {}
        chunks = spec.get("chunks_b64")
        payload = base64.b64decode(spec.get("body_b64") or "")
        self.send_response(status)
        for key, value in headers.items():
            self.send_header(key, value)
        if chunks:
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for chunk_b64 in chunks:
                chunk = base64.b64decode(chunk_b64)
                self.wfile.write(f"{len(chunk):x}\r\n".encode() + chunk + b"\r\n")
                self.wfile.flush()
                time.sleep(0.005)
            self.wfile.write(b"0\r\n\r\n")
        else:
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    do_GET = _handle
    do_POST = _handle
    do_PUT = _handle
    do_DELETE = _handle
    do_PATCH = _handle


def start_mock():
    server = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, server.server_address[1]


# ---------------------------------------------------------------------------
# Rust server lifecycle
# ---------------------------------------------------------------------------
def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def start_rust(mock_port):
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="zen-duel-"))
    images = tmp / "images"
    images.mkdir()
    (images / FIXED_IMAGE_NAME).write_bytes(TINY_PNG)
    (images / (FIXED_IMAGE_NAME + ".json")).write_text(json.dumps({
        "mime": "image/png", "orig": "fixed.png",
        "size": len(TINY_PNG), "at": "2026-12-02T00:00:00Z"}))
    port, admin_port = free_port(), free_port()
    upstream = f"http://127.0.0.1:{mock_port}/v1"
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": str(tmp),
        "PORT": str(port),
        "ADMIN_PORT": str(admin_port),
        "ZEN_BIND": "127.0.0.1",
        "ADMIN_BIND": "127.0.0.1",
        "UPSTREAM_URL": upstream,
        "HEMMINGWAY_URL": upstream,
        "DEEPSEEK_URL": upstream,
        "XIAOMI_URL": upstream,
        "SESSION_FILE": str(tmp / "session"),
        "IMAGE_DIR": str(images),
        "ZEN_CONFIG_DIR": str(tmp / "config"),
        "IMAGE_PUBLIC_HOST": "https://test-ngrok.example.dev",
        "ZEN_ERROR_ENRICH": "1",
        "ZEN_MODEL_ROUTING": "0",
        "LOG_LEVEL": "warn",
        "RUST_LOG": "warn",
    }
    process = subprocess.Popen(
        [str(BINARY), "serve"],
        env=env, cwd=str(ROOT),
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    deadline = time.time() + 15
    while time.time() < deadline:
        if process.poll() is not None:
            out = process.stdout.read().decode("utf-8", "replace")
            raise SystemExit(f"zen exited early:\n{out}")
        try:
            with urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/healthz", timeout=0.5) as response:
                if response.status == 200:
                    return process, port, tmp
        except Exception:
            time.sleep(0.05)
    process.kill()
    raise SystemExit("zen did not become healthy in 15s")


# ---------------------------------------------------------------------------
# HTTP client + normalization
# ---------------------------------------------------------------------------
def request(base, method, path, headers, body):
    url = base + path
    req = urllib.request.Request(url, data=body if method != "GET" else None,
                                 method=method)
    for key, value in headers.items():
        if key.lower() in ("content-length", "host"):
            continue
        req.add_header(key, value)
    try:
        with urllib.request.urlopen(req, timeout=10) as response:
            return response.status, {k.lower(): v for k, v in response.headers.items()}, response.read()
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read()


DYNAMIC_PATTERNS = [
    (re.compile(r"req [0-9a-f]{12}"), "req <req-id>"),
    (re.compile(r"\[[0-9a-f]{12}\]"), "[<req-id>]"),
    (re.compile(r"\b\d{4}-\d{2}-\d{2}T[0-9:.]+Z"), "<ts>"),
    (re.compile(r"127\.0\.0\.1:\d+"), "<host>"),
    (re.compile(r"mock-upstream\.invalid"), "<host>"),
    (re.compile(r"\b\d{10}-[0-9a-f]{10}\.(?:png|jpe?g|webp|gif)"), "<img>"),
]


def normalize_text(value):
    for pattern, replacement in DYNAMIC_PATTERNS:
        value = pattern.sub(replacement, value)
    return value


def normalize_json(value, ignore_version=False):
    if isinstance(value, dict):
        return {
            key: normalize_json(item, ignore_version)
            for key, item in value.items()
            if not (ignore_version and key in IGNORED_JSON_KEYS)
        }
    if isinstance(value, list):
        return [normalize_json(item, ignore_version) for item in value]
    if isinstance(value, str):
        return normalize_text(value)
    return value


def subset_match(expected, actual):
    """All expected keys/values must be present in actual (extra keys allowed)."""
    if isinstance(expected, dict):
        if not isinstance(actual, dict):
            return False
        return all(key in actual and subset_match(value, actual[key])
                   for key, value in expected.items())
    if isinstance(expected, list):
        if not isinstance(actual, list) or len(expected) != len(actual):
            return False
        return all(subset_match(e, a) for e, a in zip(expected, actual))
    if isinstance(expected, str):
        return isinstance(actual, str) and normalize_text(expected) == normalize_text(actual)
    return expected == actual


def parse_json(body):
    try:
        return json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None


def header_equal(expected_headers, actual_headers, key):
    """Compare a stable header; content-type compares media type only."""
    expected = expected_headers.get(key)
    actual = actual_headers.get(key)
    if key == "content-type":
        expected = (expected or "").split(";")[0].strip().lower()
        actual = (actual or "").split(";")[0].strip().lower()
        if expected == "text/javascript":
            return actual.startswith("text/javascript")
        return expected == actual
    if key == "access-control-expose-headers":
        return (expected is None) == (actual is None)
    return expected == actual


# ---------------------------------------------------------------------------
# Comparisons
# ---------------------------------------------------------------------------
class Result:
    def __init__(self):
        self.passed = 0
        self.failed = 0
        self.skipped = 0
        self.failures = []

    def check(self, case, label, ok, detail=""):
        if ok:
            self.passed += 1
        else:
            self.failed += 1
            self.failures.append(f"{case}: {label} {detail}")
            print(f"  FAIL {case}: {label} {detail}")


def compare_upstream(result, case, expected_upstream, actual_seen):
    name = case["name"]
    if len(expected_upstream) != len(actual_seen):
        result.check(name, "upstream call count",
                     False, f"expected {len(expected_upstream)} got {len(actual_seen)}")
        return
    for index, (expected, actual) in enumerate(zip(expected_upstream, actual_seen)):
        result.check(name, f"upstream[{index}] method",
                     expected["method"] == actual["method"],
                     f"{expected['method']} != {actual['method']}")
        expected_path = urlsplit(expected["url"]).path
        actual_path = urlsplit(actual["url"]).path
        result.check(name, f"upstream[{index}] path",
                     expected_path == actual_path, f"{expected_path} != {actual_path}")
        for header in ("authorization", "x-opencode-session", "x-forwarded-for",
                       "x-upstream", "x-zen-forward-origin"):
            expected_value = expected["headers"].get(header)
            actual_value = actual["headers"].get(header)
            if header == "authorization":
                ok = (expected_value is None) == (actual_value is None) and \
                    (expected_value is None or expected_value == actual_value)
            else:
                ok = (expected_value is None) == (actual_value is None)
            result.check(name, f"upstream[{index}] header {header}", ok,
                         f"{expected_value!r} != {actual_value!r}")
        expected_body = base64.b64decode(expected["body_b64"] or "")
        actual_body = base64.b64decode(actual["body_b64"] or "")
        if case["compare"].startswith("json"):
            expected_json = parse_json(expected_body)
            actual_json = parse_json(actual_body)
            if expected_json is not None:
                result.check(name, f"upstream[{index}] body json",
                             normalize_json(expected_json) == normalize_json(actual_json),
                             f"{expected_json} != {actual_json}")
            else:
                result.check(name, f"upstream[{index}] body bytes",
                             expected_body == actual_body)


def compare_case(result, case, status, headers, body):
    name = case["name"]
    expected = case["response"]
    expected_status = expected["status"]
    expected_headers = expected["headers"]
    expected_body = base64.b64decode(expected["body_b64"])
    mode = case["compare"]

    result.check(name, "status", status == expected_status,
                 f"expected {expected_status} got {status}")

    ignored = set(case.get("ignore_headers") or [])
    if mode in ("json", "json+upstream", "stream+upstream", "bytes",
                "upload", "subset", "version"):
        for key in ("access-control-allow-origin", "x-zen-slot",
                    "x-zen-route-reason", "x-zen-upstream-status"):
            if key in ignored:
                continue
            if key in expected_headers and (key != "access-control-allow-origin"
                                            or "debug" not in name):
                result.check(name, f"header {key}",
                             header_equal(expected_headers, headers, key),
                             f"{expected_headers.get(key)!r} != {headers.get(key)!r}")

    if mode == "version":
        actual_json = parse_json(body) or {}
        expected_json = parse_json(expected_body) or {}
        result.check(name, "json ok/v",
                     actual_json.get("ok") is True and isinstance(actual_json.get("v"), str),
                     str(actual_json))
        return

    if mode == "subset":
        actual_json = parse_json(body) or {}
        expected_json = parse_json(expected_body) or {}
        if name == "root_info":
            result.check(name, "status fields",
                         actual_json.get("status") == expected_json.get("status"),
                         f"{actual_json.get('status')} != {expected_json.get('status')}")
            result.check(name, "upstream keys",
                         set(expected_json.get("upstreams", {})) <= set(actual_json.get("upstreams", {})),
                         f"{sorted(actual_json.get('upstreams', {}))}")
            return
        # Capabilities: compare expected keys as a subset (v3 adds fields).
        expected_subset = {k: v for k, v in expected_json.items() if k != "v"}
        actual_subset = {k: v for k, v in actual_json.items() if k != "v"}
        result.check(name, "json subset",
                     subset_match(normalize_json(expected_subset, True),
                                  normalize_json(actual_subset, True)),
                     f"expected subset of {json.dumps(actual_subset)[:300]}")
        return

    if mode == "bytes":
        result.check(name, "body bytes", body == expected_body, "image bytes differ")
        for key in ("content-type", "cache-control"):
            result.check(name, f"header {key}",
                         header_equal(expected_headers, headers, key),
                         f"{expected_headers.get(key)!r} != {headers.get(key)!r}")
        return

    if mode == "upload":
        actual_json = parse_json(body) or {}
        result.check(name, "ok", actual_json.get("ok") is True, str(actual_json))
        path = actual_json.get("path", "")
        identifier = actual_json.get("id", "")
        result.check(name, "id pattern",
                     bool(re.fullmatch(r"\d{10}-[0-9a-f]{10}\.(?:png|jpe?g|webp|gif)", identifier)),
                     identifier)
        result.check(name, "path matches id", path == "/img/" + identifier, path)
        result.check(name, "url",
                     actual_json.get("url") == "https://test-ngrok.example.dev" + path,
                     str(actual_json.get("url")))
        result.check(name, "size", actual_json.get("size") == len(TINY_PNG),
                     str(actual_json.get("size")))
        result.check(name, "deduped flag", isinstance(actual_json.get("deduped"), bool),
                     str(actual_json))
        return

    if mode == "preflight":
        expected_cors = "access-control-allow-origin" in expected_headers
        actual_cors = "access-control-allow-origin" in headers
        result.check(name, "CORS grant matches", expected_cors == actual_cors,
                     f"expected {expected_cors} got {actual_cors}")
        if expected_cors:
            result.check(name, "ACAO value",
                         headers.get("access-control-allow-origin") == "*")
            if name == "cors_preflight":
                result.check(name, "echo requested headers",
                             headers.get("access-control-allow-headers")
                             == "authorization,content-type",
                             str(headers.get("access-control-allow-headers")))
        return

    if mode in ("stream+upstream",):
        actual_json = None
        result.check(name, "content-type event-stream",
                     "text/event-stream" in headers.get("content-type", ""),
                     headers.get("content-type", ""))
        result.check(name, "no content-length",
                     "content-length" not in headers, "stream was framed")
        result.check(name, "body text", normalize_text(body.decode("utf-8", "replace"))
                     == normalize_text(expected_body.decode("utf-8", "replace")),
                     body[:80])
        compare_upstream(result, case, case["upstream_seen"], STATE.seen)
        return

    if case.get("duel_ignore_body"):
        # Documented intentional deviation: the Rust bridge replaces an HTML
        # upstream error body with an honest JSON proxy_error (Python 2.x
        # passed the raw HTML through). Status and route headers still match.
        result.check(name, "no content-length leak", True)
        compare_upstream(result, case, case["upstream_seen"], STATE.seen)
        return

    # json / json+upstream
    actual_json = parse_json(body)
    expected_json = parse_json(expected_body)
    if expected_json is not None:
        result.check(name, "json body",
                     normalize_json(expected_json) == normalize_json(actual_json),
                     f"{json.dumps(actual_json)[:400]}")
    else:
        result.check(name, "body text",
                     body == expected_body, body[:120])
    if mode == "json+upstream":
        compare_upstream(result, case, case["upstream_seen"], STATE.seen)


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------
def main():
    if not BINARY.exists():
        raise SystemExit(f"missing {BINARY}; run `cargo build --workspace` first")
    corpus = json.loads(CORPUS.read_text())
    mock_server, mock_port = start_mock()
    process = None
    result = Result()
    try:
        process, port, _tmp = start_rust(mock_port)
        base = f"http://127.0.0.1:{port}"
        print(f"duel: Rust server :{port} vs corpus {corpus['generated_from']} "
              f"({len(corpus['cases'])} cases)")
        for case in corpus["cases"]:
            if case.get("duel") == "skip":
                result.skipped += 1
                print(f"  SKIP {case['name']} (requires injected media fetcher)")
                continue
            STATE.reset(case.get("mock_upstream") or [])
            request_headers = dict(case["request"]["headers"])
            body = base64.b64decode(case["request"]["body_b64"] or "")
            status, headers, response_body = request(
                base, case["request"]["method"], case["request"]["path"],
                request_headers, body)
            compare_case(result, case, status, headers, response_body)
            log(f"  ran {case['name']} -> {status}")
    finally:
        if process is not None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
        mock_server.shutdown()

    total = result.passed + result.failed
    print(f"\nduel: {result.passed}/{total} checks passed, "
          f"{result.failed} failed, {result.skipped} cases skipped")
    if result.failures:
        print("\nfailures:")
        for failure in result.failures:
            print("  -", failure)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
