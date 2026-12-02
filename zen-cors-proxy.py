#!/usr/bin/env python3
"""CORS bridge for JanitorAI -> OpenAI-compatible providers.

JanitorAI runs in a browser, so every provider it talks to must answer CORS
preflight. Neither OpenCode Go nor Hemmingway does, so both are routed through
here instead.

Providers are selected per-request (see resolve_route), so one ngrok endpoint
serves all of them -- you only swap the API key in JanitorAI, not the URL.

Fixes carried over from v2:
  - JanitorAI connectivity check does GET /  -> 200 JSON instead of 404
  - OpenCode Go requires `x-opencode-session` (400 MissingSessionID otherwise)
    -> injected for OpenCode only; never sent to other providers
  - OpenCode Go wants a real client User-Agent, not python-requests/curl
  - Old code only forwarded 3 headers, stripping native session headers
  - Old code ran with Flask debug=True (double process via reloader)
    -> runs threaded, no reloader

Point JanitorAI at: https://<ngrok-host>/v1

Env config:
  UPSTREAM_URL       override the default (OpenCode) upstream base
  PORT               (default 8081)
  PROXY_USER_AGENT   (default janitorai-bridge/2.1)
  SESSION_FILE       (default ~/.zen-proxy-default-session)
  LOG_LEVEL          (default INFO)
"""

import base64
import hashlib
import hmac
import io
import ipaddress
import json
import logging
import os
import pathlib
import re
import socket
import sys
import threading
import time
import urllib.parse
import itertools
import uuid
from collections import OrderedDict, deque
from datetime import datetime, timezone

import requests
from flask import Flask, Response, request as flask_req

VERSION = "2.13"
PORT = int(os.environ.get("PORT", sys.argv[1] if len(sys.argv) > 1 else 8081))
PROXY_UA = os.environ.get("PROXY_USER_AGENT", "janitorai-bridge/" + VERSION)
SESSION_FILE = os.environ.get(
    "SESSION_FILE", os.path.expanduser("~/.zen-proxy-default-session")
)
LOG_LEVEL = os.environ.get("LOG_LEVEL", "INFO").upper()

# --- 2.10: routing safety + diagnostics -----------------------------------
# Model-name self-routing was added in 2.9 as a convenience, but gateways
# (OpenCode Go) serve other vendors' model names (MiMo-*, deepseek-*), so it
# silently forwarded those requests — and the user's key — to unrelated APIs
# (the "401 Invalid API Key with a valid key" bug of 2026-12-02). Default OFF;
# explicit path slots (/xiaomi/v1, /deepseek/v1) and key prefixes still route.
MODEL_ROUTING = os.environ.get("ZEN_MODEL_ROUTING", "0").lower() in (
    "1", "true", "yes", "on")
# Append route context to upstream error messages so JanitorAI's chat shows
# WHY a request failed, not just the upstream text. Set 0 for raw passthrough.
ERROR_ENRICH = os.environ.get("ZEN_ERROR_ENRICH", "1").lower() not in (
    "0", "false", "no", "off")
# Owner gate for /debug/*: loopback/private peer with no proxy headers passes;
# a remote caller needs this token in X-Zen-Debug-Token (constant time).
DEBUG_TOKEN = os.environ.get("ZEN_DEBUG_TOKEN", "").strip()
DEBUG_RING = max(10, int(os.environ.get("ZEN_DEBUG_RING", "200")))

# ---------------------------------------------------------------------------
# Provider registry.
#
# `ua_tag`   - User-Agent the bridge presents upstream (generic SDK UAs are
#              replaced; a real browser UA is kept but tagged).
# `key_prefix` - API keys starting with this auto-select the provider, so the
#              same ngrok URL works for every provider just by swapping keys.
# `paths`    - explicit URL prefixes that force the provider, for when a client
#              cannot set the key (e.g. /hemmingway/v1/chat/completions).
# `session_header` - whether to inject OpenCode's x-opencode-session.
# ---------------------------------------------------------------------------
def _slot_base(env_name, default):
    """Slot base URL: env wins; bare origins (no path) get /v1 appended so
    any OpenAI compatible host can be dropped in as-is."""
    v = os.environ.get(env_name, "").strip().rstrip("/") or default.strip().rstrip("/")
    if not v:
        return ""
    p = urllib.parse.urlsplit(v)
    if p.scheme and p.netloc and (not p.path or p.path == "/"):
        v = v.rstrip("/") + "/v1"
    return v


# Route slots: ONE tunnel origin (the only one JanitorAI's CSP allows per
# config) serving one path per API. Switch APIs in JanitorAI by editing only
# the path in the proxy URL: /xiaomi/v1, /deepseek/v1, /hemmingway/v1,
# /custom1/v1 ... No server restart, no in-page reroute, no CSP problem.
_OPencode_URL = _slot_base("UPSTREAM_URL", "https://opencode.ai/zen/go/v1")

UPSTREAMS = {
    "opencode": {
        "base": _OPencode_URL,
        "label": "OpenCode Go",
        "ua_tag": f"{PROXY_UA} (OpenCode-Go-Compatible)",
        "key_prefix": None,
        "paths": ("/zen/go", "/zen"),
        "model_prefixes": (),
        # Only OpenCode Zen wants x-opencode-session; an overridden base
        # (mimo, anything else) points at a different API that does not.
        "session_header": "opencode" in _OPencode_URL,
        "compat": None,
    },
    "hemmingway": {
        "base": _slot_base("HEMMINGWAY_URL", "https://hemmingway.io/v1"),
        "label": "Hemmingway",
        "ua_tag": f"{PROXY_UA} (Hemmingway-Compatible)",
        "key_prefix": "hemmingway_live_",
        "paths": ("/hemmingway", "/hw"),
        "model_prefixes": ("hemmingway",),
        "session_header": False,
        "compat": None,
    },
    "deepseek": {
        "base": _slot_base("DEEPSEEK_URL", "https://api.deepseek.com/v1"),
        "label": "DeepSeek",
        "ua_tag": f"{PROXY_UA} (DeepSeek-Compatible)",
        "key_prefix": None,
        "paths": ("/deepseek", "/ds"),
        "model_prefixes": ("deepseek",),
        "session_header": False,
        "compat": None,
    },
    "xiaomi": {
        "base": _slot_base("XIAOMI_URL", "https://api.xiaomimimo.com/v1"),
        "label": "Xiaomi MiMo",
        "ua_tag": f"{PROXY_UA} (Xiaomi-MiMo-Compatible)",
        "key_prefix": None,
        "paths": ("/xiaomi", "/mimo"),
        "model_prefixes": ("mimo", "xiaomi"),
        "session_header": False,
        "compat": None,
    },
    "subq": {
        "base": _slot_base("SUBQ_URL", "https://api.subq.ai/v1"),
        "label": "SubQ",
        "ua_tag": PROXY_UA,
        "key_prefix": None,
        "paths": ("/subq", "/sq"),
        "model_prefixes": ("subq",),
        "session_header": False,
        # Quirks: temperature fixed at 1, restricted params rejected, inline
        # images only, no audio, PDF-only file parts, reasoning can't be off.
        "compat": "subq",
    },
    "inferx": {
        # Tenant-scoped in the InferX console; set INFERX_URL if the public
        # shared-endpoint URL is not yours.
        "base": _slot_base("INFERX_URL",
                           "https://model.inferx.net/endpoints/v1"),
        "label": "InferX",
        "ua_tag": PROXY_UA,
        "key_prefix": None,
        "paths": ("/inferx", "/ix"),
        "model_prefixes": (),
        "session_header": False,
        # vLLM quirks: no developer role, max_tokens, thinking via
        # chat_template_kwargs.thinking.enabled (DeepSeek/GLM).
        "compat": "inferx",
    },
}

# Two user configurable slots for any other OpenAI compatible endpoint.
# They only exist when their URL is set; unset means the path 404s like any
# unknown route, which is honest: there is nothing configured behind it.
for _k, _env, _label, _short in (
        ("custom1", "CUSTOM1_URL", "Custom 1", "/c1"),
        ("custom2", "CUSTOM2_URL", "Custom 2", "/c2")):
    _b = _slot_base(_env, "")
    if _b:
        UPSTREAMS[_k] = {
            "base": _b,
            "label": _label,
            "ua_tag": PROXY_UA,
            "key_prefix": None,
            "paths": ("/" + _k, _short),
            "model_prefixes": (),
            "session_header": False,
            "compat": None,
        }
DEFAULT_PROVIDER = "opencode"

logging.basicConfig(
    level=getattr(logging, LOG_LEVEL, logging.INFO),
    format="%(asctime)s [%(levelname)s] %(message)s",
)
log = logging.getLogger("zen-proxy")

# Durable file log: the tmux pane wraps long lines and its scrollback is
# finite, so keep a rotating file copy on a box that runs unattended.
try:
    import logging.handlers as _lh
    _logdir = pathlib.Path.home() / "logs"
    _logdir.mkdir(parents=True, exist_ok=True)
    _fh = _lh.RotatingFileHandler(_logdir / "zen-bridge.log",
                                  maxBytes=8 * 1024 * 1024, backupCount=4)
    _fh.setFormatter(logging.Formatter(
        "%(asctime)s [%(levelname)s] %(message)s"))
    log.addHandler(_fh)
except Exception as _e:  # never let logging setup break the bridge
    print("file-log setup failed: %r" % (_e,), file=sys.stderr)

app = Flask(__name__)

# Hop-by-hop headers that must never be forwarded (requests recalculates some).
HOP_HEADERS = {
    "host", "content-length", "transfer-encoding", "connection",
    "keep-alive", "proxy-authenticate", "proxy-authorization",
    "te", "trailer", "upgrade",
}

# Generic UAs that trigger Go's abuse heuristics — always override these.
GENERIC_UA_SUBSTRINGS = (
    "python-requests", "python-urllib", "urllib3", "curl/",
    "wget/", "go-http-client", "axios", "node-fetch", "undici",
    "java/", "okhttp", "apache-httpclient",
)

# ---------------------------------------------------------------------------
# Image intake — turn markdown image links inside chat messages into real
# OpenAI multimodal image parts before the payload is forwarded upstream.
#
# JanitorAI persists `![alt](https://ella.janitorai.com/media-approved/....webp)`
# in message text (its own Media Library CDN), and users paste external image
# URLs the same way. The LLM only receives that URL as plain text — it cannot
# fetch it — so this module downloads each referenced image, base64-encodes it
# and rewrites the message `content` string into
#   [{"type":"text",...},{"type":"image_url",...}]
# Everything else in the payload is left untouched.
#
# Env knobs:
#   IMAGE_INTAKE            1=on (default), 0=off
#   IMAGE_INTAKE_MAX_IMAGES max images attached per request (default 4 —
#                           providers reject prompts with more image parts)
#   IMAGE_INTAKE_LAST_N     attach only within the last N messages (0 = all)
#   IMAGE_INTAKE_MAX_DIM    downscale images whose longest side exceeds this
#                           (default 1568, 0=never resize)
#   IMAGE_INTAKE_MAX_BYTES  per-image download cap (default 12 MiB)
#   IMAGE_INTAKE_HOSTS      comma-separated host allowlist (empty = all hosts)
#   IMAGE_INTAKE_CACHE      LRU size for url -> dataURL cache (default 128)
#
# Self-hosted image store (userscript attach button default target):
#   IMAGE_PUBLIC_HOST       public base for returned upload URLs,
#                           e.g. https://<ngrok-host>. Set in start script.
#   IMAGE_UPLOAD_TOKEN      required X-Upload-Token for POST /img/upload;
#                           generated + persisted under IMAGE_DIR when unset.
#   IMAGE_DIR               storage dir (default ~/Documents/zen-images)
# ---------------------------------------------------------------------------
IMAGE_INTAKE = os.environ.get("IMAGE_INTAKE", "1") not in ("0", "false", "no")
# Providers commonly reject prompts with more than 4 image parts
# ("At most 4 image(s) may be provided in one prompt"), so default to 4.
IMAGE_INTAKE_MAX_IMAGES = int(os.environ.get("IMAGE_INTAKE_MAX_IMAGES", "4"))
IMAGE_INTAKE_MAX_DIM = int(os.environ.get("IMAGE_INTAKE_MAX_DIM", "1568"))
IMAGE_INTAKE_MAX_BYTES = int(os.environ.get("IMAGE_INTAKE_MAX_BYTES", str(12 * 1024 * 1024)))

# Hard request-body ceiling (Flask answers 413 past this). The JSON upload
# shape inflates bytes by 4/3 in base64, so it needs headroom over the
# decoded image cap; without any ceiling a single request could exhaust RAM.
app.config["MAX_CONTENT_LENGTH"] = int(IMAGE_INTAKE_MAX_BYTES * 1.45) + (1 << 20)
IMAGE_INTAKE_HOSTS = tuple(
    h.strip().lower() for h in os.environ.get("IMAGE_INTAKE_HOSTS", "").split(",")
    if h.strip()
)
IMAGE_INTAKE_CACHE_SIZE = int(os.environ.get("IMAGE_INTAKE_CACHE", "128"))
IMAGE_INTAKE_LAST_N = int(os.environ.get("IMAGE_INTAKE_LAST_N", "0"))  # 0 = all messages

# --- 2.11: multimodal media (opt-in per kind; provider support varies) -----
def _env_flag(name, default="0"):
    return os.environ.get(name, default).lower() in ("1", "true", "yes", "on")


MEDIA_AUDIO = _env_flag("MEDIA_AUDIO")
MEDIA_FILES = _env_flag("MEDIA_FILES")
MEDIA_MAX_AUDIO = max(0, int(os.environ.get("MEDIA_MAX_AUDIO", "1")))
MEDIA_MAX_FILES = max(0, int(os.environ.get("MEDIA_MAX_FILES", "2")))
MEDIA_TEXT_MAX_CHARS = max(1000, int(os.environ.get("MEDIA_TEXT_MAX_CHARS",
                                                    str(50_000))))

_IMG_MIME_BY_EXT = {".png": "image/png", ".jpg": "image/jpeg",
                    ".jpeg": "image/jpeg", ".webp": "image/webp",
                    ".gif": "image/gif"}

_AUDIO_MIME_BY_EXT = {".mp3": "audio/mpeg", ".wav": "audio/wav",
                      ".ogg": "audio/ogg", ".flac": "audio/flac",
                      ".m4a": "audio/mp4", ".opus": "audio/opus"}
_FILE_MIME_BY_EXT = {".pdf": "application/pdf", ".txt": "text/plain",
                     ".md": "text/markdown", ".csv": "text/csv",
                     ".json": "application/json"}


def _store_mime_map():
    """Extension -> MIME for the self-hosted store, gated by enabled kinds."""
    m = dict(_IMG_MIME_BY_EXT)
    if MEDIA_AUDIO:
        m.update(_AUDIO_MIME_BY_EXT)
    if MEDIA_FILES:
        m.update(_FILE_MIME_BY_EXT)
    return m


_ALL_STORE_MIME = {}
_ALL_STORE_MIME.update(_IMG_MIME_BY_EXT)
_ALL_STORE_MIME.update(_AUDIO_MIME_BY_EXT)
_ALL_STORE_MIME.update(_FILE_MIME_BY_EXT)


def _safe_store_name_re():
    # Serving accepts every extension we have ever stored; upload gating is
    # separate (_store_mime_map), so disabling a media kind never 404s old links.
    exts = "|".join(re.escape(e.lstrip(".")) for e in sorted(_ALL_STORE_MIME))
    return re.compile(r"^\d{10}-[0-9a-f]{10}\.(?:" + exts + r")$")

# --- self-hosted image store (the "own server" attachment pipeline) ---------
# POST /img/upload -> {url: PUBLIC/img/<id>.<ext>}; GET /img/<id> serves it.
# Uploads land on this box and persist; intake fetches them back via localhost
# so ngrok/CDN quirks never affect vision attachment.
IMAGE_DIR = pathlib.Path(os.environ.get("IMAGE_DIR",
                                        str(pathlib.Path.home() / "Documents" / "zen-images")))
IMAGE_PUBLIC_HOST = os.environ.get("IMAGE_PUBLIC_HOST", "").rstrip("/")

# Abuse ceiling for the (open) image store: once the store exceeds this,
# oldest files are evicted on the next upload. This is the entire security
# model for casual use: public reads, open writes, bounded disk.
IMAGE_DIR_MAX_BYTES = int(os.environ.get(
    "IMAGE_DIR_MAX_BYTES", str(2 * 1024 * 1024 * 1024)))  # default 2 GiB

# Secrets live OUTSIDE IMAGE_DIR on purpose. The store is served publicly, so
# anything parked next to the images is one routing slip away from being
# readable — /img/.upload-token being publicly fetchable is exactly that bug.
ZEN_CONFIG_DIR = pathlib.Path(os.environ.get(
    "ZEN_CONFIG_DIR", str(pathlib.Path.home() / ".config" / "zen-proxy")))

# One-tap userscript install: GET /intake.user.js serves the companion script.
USERSCRIPT_FILE = pathlib.Path(os.environ.get(
    "USERSCRIPT_FILE",
    str(pathlib.Path(__file__).with_name("janitorai-image-intake.user.js"))))


@app.route("/intake.user.js", methods=["GET"])
def serve_userscript():
    """Serve the companion userscript so any device can install it by URL.

    Public and secret-free (the script contains no credentials); Tampermonkey
    offers to install when the phone's browser opens this URL.
    """
    try:
        data = USERSCRIPT_FILE.read_text()
    except OSError:
        return json_resp({"error": {"message": "Userscript file missing on server",
                                    "type": "not_found"}}, 404)
    h = cors_headers()
    h["Content-Disposition"] = 'attachment; filename="janitorai-image-intake.user.js"'
    h.pop("Access-Control-Max-Age", None)
    return Response(data, status=200, content_type="text/javascript; charset=utf-8",
                    headers=h)


def _load_or_create_upload_token():
    """Open by default: the store exists for casual images and a quota
    (IMAGE_DIR_MAX_BYTES, 2 GiB by default) with oldest-first eviction is
    the abuse control.

    The optional token system stays for setups that want it:
      IMAGE_UPLOAD_TOKEN=on      -> generate one once, persist it, enforce it
      IMAGE_UPLOAD_TOKEN=<value> -> enforce your own value
      unset / off / open         -> no token needed at all (the default)
    """
    raw = os.environ.get("IMAGE_UPLOAD_TOKEN", "").strip()
    if not raw or raw.lower() in ("off", "0", "no", "none", "open"):
        return ""
    if raw.lower() not in ("on", "auto", "1", "yes"):
        return raw
    tokfile = ZEN_CONFIG_DIR / "upload-token"
    try:
        if tokfile.exists():
            t = tokfile.read_text().strip()
            if t:
                return t
        ZEN_CONFIG_DIR.mkdir(parents=True, exist_ok=True)
        tok = uuid.uuid4().hex
        tokfile.write_text(tok + "\n")
        try:
            tokfile.chmod(0o600)
        except OSError:
            pass
        log.info("[imghost] upload token enabled (generated) in %s", tokfile)
        return tok
    except OSError as e:
        log.warning("[imghost] token persistence failed (%s) — using ephemeral", e)
        return uuid.uuid4().hex


IMAGE_UPLOAD_TOKEN = _load_or_create_upload_token()


def _localize_url(url):
    """Own-hosted images are fetched via localhost, not the public ngrok host."""
    if IMAGE_PUBLIC_HOST and url.startswith(IMAGE_PUBLIC_HOST + "/img/"):
        return "http://127.0.0.1:" + str(PORT) + url[len(IMAGE_PUBLIC_HOST):]
    return url

IMG_MARKDOWN_RE = re.compile(r"!\[([^\]]*)\]\(\s*(https?://[^\s)\]\"'>,;]+)")
# Bare URL ending in an image extension, not already inside markdown parens.
IMG_BARE_RE = re.compile(
    r"(?<![()\[\]])https?://[^\s)\]\"'<>]+"
    r"\.(?:png|jpe?g|webp|gif)(?:\?[^\s)\]\"'<>]*)?",
    re.IGNORECASE,
)

# 2.11 media links: explicit keyword so ordinary markdown links are never
# hijacked. Images keep the legacy ![alt](url) / bare-URL forms above.
AUDIO_MEDIA_RE = re.compile(
    r"\[audio(?::([^\]]{1,120}))?\]\(\s*(https?://[^\s)\]\"'<>]+?)\s*\)",
    re.IGNORECASE)
FILE_MEDIA_RE = re.compile(
    r"\[file(?::([^\]]{1,160}))?\]\(\s*(https?://[^\s)\]\"'<>]+?)\s*\)",
    re.IGNORECASE)

# LRU cache url -> data URL (str) or None (recent failure, negative cache).
_image_cache = OrderedDict()
_image_cache_lock = threading.Lock()
_image_fail_times = {}
_fail_lock = threading.Lock()   # bounded dict, but still shared across threads
_FAIL_TTL = 60.0

try:
    from PIL import Image as _PILImage
    _HAVE_PIL = True
    # Bound pixel count explicitly: a small file can still decompress into an
    # enormous bitmap (decompression bomb). Pillow warns at this threshold and
    # refuses past 2x; the byte cap in _persist_image_bytes/fetch covers the rest.
    _PILImage.MAX_IMAGE_PIXELS = int(os.environ.get("IMAGE_INTAKE_MAX_PIXELS",
                                                    "50000000"))
except ImportError:
    _PILImage = None
    _HAVE_PIL = False
    log.warning("Pillow not available — image intake will forward original bytes without downscaling")

# A browser-ish UA so image hosts that block python-requests don't 403 us.
_IMG_FETCH_HEADERS = {
    "User-Agent": "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0",
    "Accept": "image/avif,image/webp,image/png,image/*;q=0.8,*/*;q=0.5",
}


def _is_loopback_url(url):
    try:
        host = (urllib.parse.urlsplit(url).hostname or "").lower()
        return host in ("127.0.0.1", "localhost", "::1")
    except ValueError:
        return False


def _host_allowed(url):
    m = re.match(r"https?://([^/?#]+)/", url + "/")
    if not m:
        return False
    host = m.group(1).lower()
    # Compare BARE hostnames. The old form compared 'host:port' against the
    # bare allowlist entries, so a URL with an explicit port silently skipped
    # the check entirely. Also strip any user:pass@ prefix.
    host = host.rpartition("@")[2]
    if host.startswith("["):           # [::1]:8081
        host = host.split("]")[0][1:]
    else:
        host = host.split(":")[0]
    if not IMAGE_INTAKE_HOSTS:
        return True
    return any(host == h or host.endswith("." + h) for h in IMAGE_INTAKE_HOSTS)


def _is_fetchable_public_url(url):
    """SSRF gate for every hop of an intake fetch.

    Conversation text supplies these URLs, so a crafted link would otherwise
    turn the bridge into a blind prober of LAN/loopback services (routers,
    cloud metadata, the bridge's own admin surface). Hostnames are resolved
    and every answer must be a public address.
    """
    try:
        parts = urllib.parse.urlsplit(url)
    except ValueError:
        return False
    if parts.scheme not in ("http", "https") or not parts.hostname:
        return False
    port = parts.port or (443 if parts.scheme == "https" else 80)
    try:
        infos = socket.getaddrinfo(parts.hostname, port,
                                   proto=socket.IPPROTO_TCP)
    except OSError:
        return False
    if not infos:
        return False
    return all(not _is_private_ip(info[4][0]) for info in infos)


def _cache_get(url):
    """Return (state, data_url): state is 'hit', 'negative' or 'miss'."""
    with _image_cache_lock:
        if url in _image_cache:
            _image_cache.move_to_end(url)
            return "hit", _image_cache[url]
    with _fail_lock:
        fail_t = _image_fail_times.get(url)
    if fail_t and (time.time() - fail_t) < _FAIL_TTL:
        return "negative", None
    return "miss", None


def _note_failure(url):
    """Remember a recent fetch failure so we stop hammering the host for a bit."""
    with _fail_lock:
        _image_fail_times[url] = time.time()
        while len(_image_fail_times) > 1024:  # bounded (it used to grow forever)
            _image_fail_times.pop(next(iter(_image_fail_times)))


def _cache_put(url, data_url):
    with _image_cache_lock:
        _image_cache[url] = data_url
        _image_cache.move_to_end(url)
        while len(_image_cache) > IMAGE_INTAKE_CACHE_SIZE:
            _image_cache.popitem(last=False)


def _encode_image(mime, raw):
    """Return a data: URL. Optionally downscale/reshape via Pillow."""
    if not (_HAVE_PIL and IMAGE_INTAKE_MAX_DIM):
        return f"data:{mime};base64,{base64.b64encode(raw).decode('ascii')}"
    try:
        img = _PILImage.open(io.BytesIO(raw))
        w, h = img.size
    except Exception:
        return f"data:{mime};base64,{base64.b64encode(raw).decode('ascii')}"
    if max(w, h) <= IMAGE_INTAKE_MAX_DIM and len(raw) <= 1_500_000:
        # Small enough already — original bytes, no re-encode.
        return f"data:{mime};base64,{base64.b64encode(raw).decode('ascii')}"
    scale = IMAGE_INTAKE_MAX_DIM / float(max(w, h))
    resample = getattr(_PILImage, "LANCZOS", 1)
    img = img.resize((max(1, round(w * scale)), max(1, round(h * scale))),
                     resample)
    buf = io.BytesIO()
    try:
        if (img.mode in ("RGBA", "LA", "P") and
                "A" in img.convert("RGBA").getbands()):
            img.convert("RGBA").save(buf, "PNG", optimize=True)
            out_mime = "image/png"
        else:
            img.convert("RGB").save(buf, "JPEG", quality=85, optimize=True)
            out_mime = "image/jpeg"
    except Exception:
        return f"data:{mime};base64,{base64.b64encode(raw).decode('ascii')}"
    return f"data:{out_mime};base64,{base64.b64encode(buf.getvalue()).decode('ascii')}"


def fetch_image_data_url(url):
    """Download url, cache the data URL. Returns str or None on failure."""
    if not _host_allowed(url):
        log.warning("[imgintake] host not allowlisted, skipped: %s", url[:120])
        return None
    hit_state, hit = _cache_get(url)
    if hit_state == "hit":
        return hit
    if hit_state == "negative":  # recent failure, don't hammer the host
        return None
    fetch_url = _localize_url(url)
    own_host = fetch_url != url  # our own store: loopback is intentional
    if not own_host and not _is_fetchable_public_url(fetch_url):
        log.warning("[imgintake] blocked non-public fetch target: %s", url[:120])
        _note_failure(url)
        return None
    try:
        def _one_get(target):
            return requests.get(target, headers=_IMG_FETCH_HEADERS, stream=True,
                                timeout=(8, 30), allow_redirects=False)

        r = _one_get(fetch_url)
        hops = 0
        while r.is_redirect and hops < 3:
            nxt = urllib.parse.urljoin(fetch_url, r.headers.get("Location", ""))
            if not _is_fetchable_public_url(nxt) and not (
                    own_host and _is_loopback_url(nxt)):
                raise RuntimeError("redirect to non-public target blocked")
            fetch_url = nxt
            hops += 1
            r = _one_get(fetch_url)
        if r.status_code != 200:
            raise RuntimeError(f"HTTP {r.status_code}")
        chunks, total = [], 0
        for chunk in r.iter_content(65536):
            if chunk:
                total += len(chunk)
                if total > IMAGE_INTAKE_MAX_BYTES:
                    raise RuntimeError(f"image exceeds {IMAGE_INTAKE_MAX_BYTES} byte cap")
                chunks.append(chunk)
        raw = b"".join(chunks)
        mime = r.headers.get("Content-Type", "").split(";")[0].strip()
        if not mime.startswith("image/"):
            mime = "image/webp" if ".webp" in url.lower() else "image/jpeg"
        data_url = _encode_image(mime, raw)
        _cache_put(url, data_url)
        with _fail_lock:
            _image_fail_times.pop(url, None)
        return data_url
    except Exception as e:
        log.warning("[imgintake] fetch failed for %s: %s", url[:120], e)
        _note_failure(url)
        return None


def _extract_urls(text):
    """Ordered unique image URLs in text: markdown ones first, then bare ones
    found in the text that remains after markdown removal."""
    md_urls = [m.group(2) for m in IMG_MARKDOWN_RE.finditer(text)]
    remaining = IMG_MARKDOWN_RE.sub("", text)
    bare = [m.group(0) for m in IMG_BARE_RE.finditer(remaining)]
    urls, seen = [], set()
    for u in md_urls + bare:
        if u not in seen:
            seen.add(u)
            urls.append(u)
    return urls


def _strip_urls_from_text(text, urls_to_strip):
    """Remove exactly the given URLs (markdown-wrapped or bare) from text.

    Tolerates malformed markdown — missing closing paren, trailing quote/bracket
    — and consumes a couple of stray characters after the URL.
    """
    for u in urls_to_strip:
        md = re.compile(r"!\[[^\]]*\]\(\s*" + re.escape(u) + r"[\)\]\"'>,;]{0,2}")
        text = md.sub("", text)
        text = re.sub(r"(?<![\\w./-])" + re.escape(u) + r"[\)\]\"'>,;]{0,2}(?![\\w./-])", "", text)
    # Collapse runs of blanks left behind by removals (newlines preserved).
    return re.sub(r"[ \t]{2,}", " ", text)


def _media_refs(text, kinds=("audio", "file")):
    """Ordered media links in text: [{kind,name,url,markdown}], reading order."""
    refs = []
    if "audio" in kinds and MEDIA_AUDIO:
        for m in AUDIO_MEDIA_RE.finditer(text):
            refs.append({"kind": "audio", "name": (m.group(1) or "audio").strip(),
                         "url": m.group(2), "markdown": m.group(0),
                         "start": m.start()})
    if "file" in kinds and MEDIA_FILES:
        for m in FILE_MEDIA_RE.finditer(text):
            name = (m.group(1) or "").strip() or \
                urllib.parse.unquote(m.group(2).rsplit("/", 1)[-1].split("?")[0])
            refs.append({"kind": "file", "name": name,
                         "url": m.group(2), "markdown": m.group(0),
                         "start": m.start()})
    refs.sort(key=lambda r: r["start"])
    return refs


def fetch_media_bytes(url, max_bytes=None):
    """Fetch a media URL with the same SSRF/redirect/size guards as images.

    Returns (raw_bytes, content_type) or None. No Pillow, no re-encoding:
    audio/files must arrive byte-identical for provider parts.
    """
    max_bytes = max_bytes or IMAGE_INTAKE_MAX_BYTES
    if not _host_allowed(url):
        log.warning("[media] host not allowlisted, skipped: %s", url[:120])
        return None
    fetch_url = _localize_url(url)
    own_host = fetch_url != url
    if not own_host and not _is_fetchable_public_url(fetch_url):
        log.warning("[media] blocked non-public fetch target: %s", url[:120])
        return None
    try:
        def _one_get(target):
            return requests.get(target, headers=_IMG_FETCH_HEADERS, stream=True,
                                timeout=(8, 30), allow_redirects=False)

        r = _one_get(fetch_url)
        hops = 0
        while r.is_redirect and hops < 3:
            nxt = urllib.parse.urljoin(fetch_url, r.headers.get("Location", ""))
            if not _is_fetchable_public_url(nxt) and not (
                    own_host and _is_loopback_url(nxt)):
                raise RuntimeError("redirect to non-public target blocked")
            fetch_url = nxt
            hops += 1
            r = _one_get(fetch_url)
        if r.status_code != 200:
            raise RuntimeError(f"HTTP {r.status_code}")
        chunks, total = [], 0
        for chunk in r.iter_content(65536):
            if chunk:
                total += len(chunk)
                if total > max_bytes:
                    raise RuntimeError(f"media exceeds {max_bytes} byte cap")
                chunks.append(chunk)
        raw = b"".join(chunks)
        ctype = (r.headers.get("Content-Type", "") or "").split(";")[0].strip().lower()
        return raw, ctype
    except Exception as e:
        log.warning("[media] fetch failed for %s: %s", url[:120], e)
        return None


def _audio_format(raw, name="", ctype=""):
    """'wav'/'mp3' for OpenAI input_audio, else None (no transcoding)."""
    head = raw[:16]
    if head[:4] == b"RIFF" and head[8:12] == b"WAVE":
        return "wav"
    if head[:3] == b"ID3" or (len(raw) > 2 and raw[0] == 0xFF and
                              (raw[1] & 0xE0) == 0xE0):
        return "mp3"
    ext = pathlib.Path(name).suffix.lower()
    if ext == ".wav" and "wav" in ctype:
        return "wav"
    if ext == ".mp3" and ("mpeg" in ctype or "mp3" in ctype):
        return "mp3"
    return None


def _media_part(ref, raw, ctype):
    """Build the provider content part for a converted media ref, or None."""
    name = ref.get("name") or "file"
    if ref["kind"] == "audio":
        fmt = _audio_format(raw, name, ctype)
        if not fmt:
            return None, "unsupported audio format (wav/mp3 only, no transcode)"
        return {"type": "input_audio",
                "input_audio": {"data": base64.b64encode(raw).decode("ascii"),
                                "format": fmt}}, None
    # file kind
    if raw[:5] == b"%PDF-":
        return {"type": "file",
                "file": {"filename": name if name.lower().endswith(".pdf") else name + ".pdf",
                         "file_data": "data:application/pdf;base64,"
                                      + base64.b64encode(raw).decode("ascii")}}, None
    text_ext = pathlib.Path(name).suffix.lower()
    if text_ext in (".txt", ".md", ".csv", ".json") or ctype.startswith("text/"):
        try:
            text = raw.decode("utf-8", "replace")
        except Exception:
            return None, "could not decode text file"
        if len(text) > MEDIA_TEXT_MAX_CHARS:
            text = text[:MEDIA_TEXT_MAX_CHARS] + "\n…(truncated)"
        return {"type": "text",
                "text": f"[attached file: {name}]\n{text}"}, None
    return None, "unsupported file type (pdf/txt/md/csv/json only)"


def _strip_media_markdown(text, markdowns):
    for md in markdowns:
        text = text.replace(md, "")
    return re.sub(r"[ \t]{2,}", " ", text)


def _apply_media_attachments(msg, refs, role, idx):
    """Attach media refs to one message; strip only converted links."""
    content = msg.get("content")
    converted, parts = [], []
    for ref in refs:
        got = fetch_media_bytes(ref["url"])
        if not got:
            log.info("[media] msg#%d (%s): skipped unreadable %s", idx, role,
                     ref["url"].rsplit("/", 1)[-1][:80])
            continue
        raw, ctype = got
        part, why = _media_part(ref, raw, ctype)
        if part is None:
            log.info("[media] msg#%d (%s): skipped %s: %s", idx, role,
                     ref["url"].rsplit("/", 1)[-1][:80], why)
            continue
        parts.append(part)
        converted.append(ref["markdown"])
        log.info("[media] msg#%d (%s): attached %s %s (%.1f KB)", idx, role,
                 ref["kind"], (ref["name"] or ref["url"])[:60], len(raw) / 1024.0)
    if not converted:
        return 0
    if isinstance(content, str):
        text = _strip_media_markdown(content, converted)
        out = ([{"type": "text", "text": text.strip()}] if text.strip() else []) + parts
        msg["content"] = out
    elif isinstance(content, list):
        new_parts = []
        for part in content:
            if (isinstance(part, dict) and part.get("type") == "text"
                    and isinstance(part.get("text"), str)
                    and _media_refs(part["text"])):
                txt = _strip_media_markdown(part["text"], converted)
                if txt.strip():
                    new_parts.append({"type": "text", "text": txt.strip()})
            else:
                new_parts.append(part)
        new_parts.extend(parts)
        msg["content"] = new_parts
    return len(converted)


def _transform_media(parsed):
    """Attach opt-in audio/file links. Returns number converted."""
    if not (MEDIA_AUDIO or MEDIA_FILES) or not isinstance(parsed, dict):
        return 0
    messages = parsed.get("messages")
    if not isinstance(messages, list):
        return 0
    eligible = []
    for idx, msg in enumerate(messages):
        if not isinstance(msg, dict):
            continue
        role = str(msg.get("role", "")).lower()
        if role not in ("user", "assistant"):
            continue
        _, text, _ = _message_text(msg)
        if not text:
            continue
        refs = _media_refs(text)
        if refs:
            eligible.append((idx, msg, role, refs))
    if not eligible:
        return 0
    if IMAGE_INTAKE_LAST_N > 0:
        eligible = eligible[-IMAGE_INTAKE_LAST_N:]

    budgets = {"audio": MEDIA_MAX_AUDIO, "file": MEDIA_MAX_FILES}
    seen_urls = set()
    attach_map = {}
    for idx, _msg, _role, refs in reversed(eligible):
        for ref in refs:
            if budgets[ref["kind"]] <= 0:
                continue
            if ref["url"] in seen_urls:
                continue
            seen_urls.add(ref["url"])
            budgets[ref["kind"]] -= 1
            attach_map.setdefault(idx, []).append(ref)
    attached = 0
    for idx, msg, role, _refs in eligible:
        refs = attach_map.get(idx)
        if refs:
            attached += _apply_media_attachments(msg, refs, role, idx)
    return attached


def _message_text(msg):
    """Return (content, combined_text, already_multimodal) for a message."""
    content = msg.get("content")
    if isinstance(content, str):
        return content, content, False
    if isinstance(content, list):
        texts = [p.get("text", "") for p in content
                 if isinstance(p, dict) and p.get("type") == "text"]
        return content, "\n".join(texts), True
    return None, None, False


def _apply_attachments(msg, urls, role, idx):
    """Attach urls to one message. Mutates content. Returns images attached."""
    content = msg.get("content")
    attached = 0
    if isinstance(content, str):
        parts = []
        attached_urls = []
        for u in urls:
            du = fetch_image_data_url(u)
            if du:
                parts.append({"type": "image_url", "image_url": {"url": du}})
                attached_urls.append(u)
                attached += 1
                log.info("[imgintake] msg#%d (%s): attached %s (%.1f KB)",
                         idx, role, u.rsplit("/", 1)[-1][:60], len(du) / 1024.0)
        # Strip ONLY the links that actually became images: a fetch failure
        # must leave its link visible in the text (and visible to the model).
        new_text = _strip_urls_from_text(content, attached_urls) if attached_urls else content
        if new_text.strip():
            parts.insert(0, {"type": "text", "text": new_text.strip()})
        if parts:
            msg["content"] = parts
    elif isinstance(content, list):
        attached_urls = []
        for u in urls:
            du = fetch_image_data_url(u)
            if du:
                attached_urls.append(u)
                attached += 1
                log.info("[imgintake] msg#%d (%s): attached %s (%.1f KB)",
                         idx, role, u.rsplit("/", 1)[-1][:60], len(du) / 1024.0)
        new_parts = []
        for part in content:
            if (isinstance(part, dict) and part.get("type") == "text"
                    and isinstance(part.get("text"), str)
                    and _extract_urls(part["text"])):
                txt = _strip_urls_from_text(part["text"], attached_urls) \
                    if attached_urls else part["text"]
                if txt.strip():
                    new_parts.append({"type": "text", "text": txt.strip()})
            else:
                new_parts.append(part)
        for u in attached_urls:
            du = fetch_image_data_url(u)
            if du:
                new_parts.append({"type": "image_url", "image_url": {"url": du}})
        msg["content"] = new_parts
    return attached


def transform_chat_payload(parsed):
    """Mutate parsed payload in place. Returns number of images attached.

    Budget is spent newest-first and each distinct URL is attached only once
    per request, so re-sent history and repeated links never exceed the
    provider's per-prompt image cap."""
    if not isinstance(parsed, dict):
        return 0
    messages = parsed.get("messages")
    if not isinstance(messages, list):
        return 0

    # Pass 1 — collect eligible (user/assistant) messages that carry image URLs.
    eligible = []  # (idx, msg, role, text)
    for idx, msg in enumerate(messages):
        if not isinstance(msg, dict):
            continue
        role = str(msg.get("role", "")).lower()
        # System/developer messages hold character cards and lorebook text —
        # image URLs there must stay plain text.
        if role not in ("user", "assistant"):
            continue
        _, text, _ = _message_text(msg)
        if not text or ("![" not in text and not IMG_BARE_RE.search(text)):
            continue
        eligible.append((idx, msg, role, text))
    if not eligible:
        return 0
    if IMAGE_INTAKE_LAST_N > 0:
        eligible = eligible[-IMAGE_INTAKE_LAST_N:]

    # Pass 2 — spend the budget newest-first; dedupe across the whole request.
    budget = IMAGE_INTAKE_MAX_IMAGES
    seen_urls = set()
    attach_map = {}  # idx -> ordered urls to attach on that message
    for idx, _msg, _role, text in reversed(eligible):
        if budget <= 0:
            break
        for u in _extract_urls(text):
            if budget <= 0:
                break
            if u in seen_urls:
                continue
            seen_urls.add(u)
            attach_map.setdefault(idx, []).append(u)
            budget -= 1
    if not attach_map:
        return 0

    # Pass 3 — apply (fetch + rewrite content).
    attached = 0
    for idx, msg, role, _text in eligible:
        urls = attach_map.get(idx)
        if urls:
            attached += _apply_attachments(msg, urls, role, idx)
    return attached


def maybe_transform_body(body_bytes, path):
    """Fast-path body transform for chat-completions payloads."""
    if not body_bytes:
        return body_bytes, 0
    decoded = body_bytes.decode("utf-8", "ignore")
    wants_media = ((MEDIA_AUDIO and "[audio" in decoded.lower())
                   or (MEDIA_FILES and "[file" in decoded.lower()))
    wants_images = IMAGE_INTAKE and ("![" in decoded or bool(IMG_BARE_RE.search(decoded)))
    if not wants_images and not wants_media:
        return body_bytes, 0
    try:
        parsed = json.loads(body_bytes)
    except (json.JSONDecodeError, UnicodeDecodeError):
        return body_bytes, 0
    if not (isinstance(parsed, dict) and isinstance(parsed.get("messages"), list)):
        return body_bytes, 0
    n = transform_chat_payload(parsed) if IMAGE_INTAKE else 0
    n_media = _transform_media(parsed)
    if n == 0 and n_media == 0:
        return body_bytes, 0
    log.info("[imgintake] %s: %d image(s), %d media item(s) attached this request",
             path, n, n_media)
    return json.dumps(parsed, ensure_ascii=False).encode("utf-8"), n + n_media


# ---------------------------------------------------------------------------
# Provider quirk profiles (SubQ, InferX/vLLM)
# ---------------------------------------------------------------------------
def _compat_text_part(text):
    return {"type": "text", "text": text}


def _compat_subq(payload, notes):
    """SubQ Savant: temperature fixed at 1, restricted params rejected,
    inline images only, no audio, PDF-only file parts, reasoning can't be off."""
    temp = payload.get("temperature")
    if temp is not None and temp != 1:
        payload["temperature"] = 1
        notes.append("subq:temperature=1")
    for key in ("logprobs", "top_logprobs", "logit_bias", "web_search_options",
                "functions", "function_call", "audio", "modalities"):
        if key in payload:
            payload.pop(key, None)
            notes.append("subq:dropped-%s" % key)
    if "max_completion_tokens" in payload:
        moved = payload.pop("max_completion_tokens")
        if "max_tokens" not in payload:
            payload["max_tokens"] = moved
        notes.append("subq:max_completion_tokens->max_tokens")
    mt = payload.get("max_tokens")
    if isinstance(mt, int) and mt < 1:
        payload["max_tokens"] = 1
        notes.append("subq:max_tokens-min-1")
    effort = payload.get("reasoning_effort")
    if isinstance(effort, str) and effort.lower() in ("none", "off", "disabled"):
        payload["reasoning_effort"] = "low"
        notes.append("subq:reasoning-none->low")
    reasoning = payload.get("reasoning")
    if isinstance(reasoning, dict):
        disabled = (reasoning.get("enabled") is False
                    or str(reasoning.get("effort", "")).lower() == "none")
        if disabled:
            payload.pop("reasoning", None)
            notes.append("subq:dropped-disabled-reasoning-object")

    for msg in payload.get("messages") or []:
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for i, part in enumerate(content):
            if not isinstance(part, dict):
                continue
            kind = part.get("type")
            replacement = None
            if kind == "image_url":
                url = ((part.get("image_url") or {}).get("url") or "")
                if not str(url).lower().startswith("data:"):
                    replacement = ("[image omitted: SubQ chat accepts inline "
                                   "image data only]", "subq:dropped-remote-image")
            elif kind == "input_audio":
                replacement = ("[audio omitted: SubQ chat does not accept audio "
                               "input]", "subq:dropped-audio")
            elif kind == "file":
                f = part.get("file") or {}
                has_id = bool(f.get("file_id"))
                data = str(f.get("file_data") or "")
                if not has_id and not data.lower().startswith("data:application/pdf"):
                    replacement = ("[file omitted: SubQ chat accepts PDF file "
                                   "parts only]", "subq:dropped-non-pdf-file")
            if replacement:
                content[i] = _compat_text_part(replacement[0])
                notes.append(replacement[1])


def _compat_inferx(payload, notes):
    """InferX (vLLM): no developer role, max_tokens field, and DeepSeek/GLM
    thinking via chat_template_kwargs.thinking.enabled (not reasoning_effort)."""
    for msg in payload.get("messages") or []:
        if isinstance(msg, dict) and str(msg.get("role", "")).lower() == "developer":
            msg["role"] = "system"
            notes.append("inferx:developer->system")
    if "max_completion_tokens" in payload:
        moved = payload.pop("max_completion_tokens")
        if "max_tokens" not in payload:
            payload["max_tokens"] = moved
        notes.append("inferx:max_completion_tokens->max_tokens")

    model = str(payload.get("model") or "").lower()
    thinking = None
    if "thinking" in payload:
        raw = payload.pop("thinking")
        if isinstance(raw, bool):
            thinking = raw
        elif isinstance(raw, dict) and isinstance(raw.get("enabled"), bool):
            thinking = raw["enabled"]
        notes.append("inferx:dropped-thinking-field")
    if "reasoning_effort" in payload:
        raw = payload.pop("reasoning_effort")
        if thinking is None and isinstance(raw, str):
            thinking = raw.lower() not in ("none", "off", "disabled", "minimal")
        notes.append("inferx:dropped-reasoning_effort")
    if "reasoning" in payload:
        raw = payload.pop("reasoning")
        if thinking is None and isinstance(raw, dict) and isinstance(raw.get("enabled"), bool):
            thinking = raw["enabled"]
        notes.append("inferx:dropped-reasoning-object")
    if thinking is not None and (model.startswith("deepseek") or model.startswith("glm")):
        kwargs = payload.setdefault("chat_template_kwargs", {})
        if isinstance(kwargs, dict):
            t = kwargs.setdefault("thinking", {})
            if isinstance(t, dict):
                t["enabled"] = bool(thinking)
                notes.append("inferx:thinking.enabled=%s" % str(bool(thinking)).lower())


def adapt_body_for_slot(provider_key, body_bytes):
    """Apply the slot's provider-quirk profile. Returns (body, notes)."""
    cfg = UPSTREAMS.get(provider_key) or {}
    profile = cfg.get("compat")
    if not profile or not body_bytes:
        return body_bytes, []
    try:
        payload = json.loads(body_bytes)
    except (json.JSONDecodeError, UnicodeDecodeError):
        return body_bytes, []
    if not isinstance(payload, dict):
        return body_bytes, []
    notes = []
    if profile == "subq":
        _compat_subq(payload, notes)
    elif profile == "inferx":
        _compat_inferx(payload, notes)
    if not notes:
        return body_bytes, []
    return json.dumps(payload, ensure_ascii=False).encode("utf-8"), notes


def get_default_session():
    """Single persistent UUID used when we have nothing better (no auth, no client session)."""
    try:
        if os.path.exists(SESSION_FILE):
            with open(SESSION_FILE) as f:
                sid = f.read().strip()
                if sid:
                    return sid
    except OSError as e:
        log.warning("Could not read session file: %s", e)
    sid = f"zen-bridge-{uuid.uuid4()}"
    try:
        with open(SESSION_FILE, "w") as f:
            f.write(sid + "\n")
        log.info("Generated new default session ID: %s", sid)
    except OSError as e:
        log.warning("Could not persist session file: %s", e)
    return sid


DEFAULT_SESSION = get_default_session()
log.info("Default session ID: %s", DEFAULT_SESSION)
for _k, _v in UPSTREAMS.items():
    log.info("Upstream[%s]: %s", _k, _v["base"])


def derive_session_from_auth(auth_value):
    """Deterministic stable session per API key so different keys don't share cache."""
    if not auth_value:
        return None
    # Don't leak the key: hash it.
    digest = hashlib.sha256(auth_value.strip().encode()).hexdigest()[:16]
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"zen-bridge:{digest}"))


def pick_session_id(incoming_headers, body_bytes, auth_value):
    """Resolution order: client x-opencode-session > native session headers > body id > per-key > default."""
    # 1. Direct header (case-insensitive — Flask/Werkzeug already lowercases in .headers keys,
    #    but be explicit).
    for k, v in incoming_headers.items():
        if k.lower() == "x-opencode-session" and v.strip():
            return v.strip(), "client"

    # 2. Native session headers from validated clients (Codex, Claude Code, ZCode, Pi, etc).
    #    Go recognises these natively, so we forward them AND mirror into x-opencode-session.
    native_candidates = {}
    for k, v in incoming_headers.items():
        lk = k.lower()
        if not v or not v.strip():
            continue
        if lk in ("x-session-id", "x-codex-session", "x-claude-code-session",
                  "anthropic-session-id", "x-anthropic-session",
                  "x-stainless-session-id", "x-request-id") or (
                      lk.startswith("x-") and "session" in lk):
            native_candidates[k] = v.strip()
    if native_candidates:
        # prefer anything with 'opencode' in the name, else first
        for k, v in native_candidates.items():
            if "opencode" in k.lower():
                return v, f"native:{k}"
        k, v = next(iter(native_candidates.items()))
        return v, f"native:{k}"

    # 3. Body-embedded conversation identifiers (some OpenAI-compatible clients send these).
    if body_bytes:
        try:
            parsed = json.loads(body_bytes)
            if isinstance(parsed, dict):
                for field in ("session_id", "sessionId", "conversation_id",
                              "conversationId", "chat_id", "chatId"):
                    val = parsed.get(field)
                    if isinstance(val, str) and val.strip():
                        return val.strip(), f"body:{field}"
                # `user` field is often stable per JanitorAI character/chat.
                user = parsed.get("user")
                if isinstance(user, str) and user.strip():
                    stable = str(uuid.uuid5(uuid.NAMESPACE_URL,
                                            f"zen-bridge-user:{user.strip()}"))
                    return stable, "body:user-derived"
        except (json.JSONDecodeError, UnicodeDecodeError):
            pass

    # 4. Deterministic per-API-key session (isolates cache between keys).
    derived = derive_session_from_auth(auth_value)
    if derived:
        return derived, "derived:api-key"

    # 5. Global fallback.
    return DEFAULT_SESSION, "default"


def bearer_token(auth_value):
    """'Bearer xyz' -> 'xyz' (case-insensitive), else the raw value."""
    v = (auth_value or "").strip()
    if v.lower().startswith("bearer "):
        return v[7:].strip()
    return v


def _validated_forward_origin():
    """(origin, refusal_reason) for the X-Zen-Forward-Origin relay request.

    An absent header is not a forward request at all: (None, ""). A present
    but refused header returns a reason that is handed to JanitorAI verbatim.

    No key ceremony: forward mode exists to relay to whatever
    OpenAI-compatible API JanitorAI is configured with, using the key the
    user gave JanitorAI. The only checks left are shape ones: https, no
    embedded credentials, and a public target (the bridge must never become
    an LAN/metadata prober if a tunnel URL ever leaks).
    """
    raw = (flask_req.headers.get("X-Zen-Forward-Origin") or "").strip()
    if not raw:
        return None, ""
    if "," in raw:  # duplicated header (or a comma): refuse to guess
        return None, "duplicated X-Zen-Forward-Origin header"
    try:
        parts = urllib.parse.urlsplit(raw)
    except ValueError:
        return None, "unparsable target URL"
    if parts.scheme != "https" or not parts.hostname:
        return None, "target must be a public https origin (OpenAI compatible)"
    if parts.username or parts.password:
        return None, "target must not embed credentials"
    if not _is_fetchable_public_url(raw):
        return None, "target is not a public host (private/loopback/link-local refused)"
    return raw.rstrip("/"), ""


def build_upstream_headers(provider_key, neutral=False):
    incoming = dict(flask_req.headers)
    auth_value = incoming.get("Authorization", "")
    body = flask_req.get_data()

    session_id, session_source = pick_session_id(incoming, body, auth_value)

    out = {}
    for k, v in incoming.items():
        lk = k.lower()
        if lk in HOP_HEADERS:
            continue
        # Never leak client network details to the LLM provider.
        if lk in ("x-forwarded-for", "x-forwarded-host", "x-forwarded-proto",
                  "x-real-ip", "forwarded"):
            continue
        # Bridge-internal routing headers must not travel downstream.
        if lk in ("x-zen-forward-origin", "x-upstream", "x-zen-upstream",
                  "x-zen-debug-token", "x-upload-token", "x-zen-admin-token"):
            continue
        # Forward: auth, content negotiation, all x-*, anthropic/openai namespaced headers.
        if lk in ("authorization", "content-type", "accept",
                  "accept-language", "accept-encoding") or \
           lk.startswith(("x-", "anthropic-", "openai-", "stainless-")):
            out[k] = v

    # x-opencode-session is OpenCode-specific. Sending it to another provider
    # leaks a session identifier and can trip strict request validation.
    # neutral=True means "relay to someone else's API": no session header at all.
    if not neutral and UPSTREAMS[provider_key]["session_header"]:
        out["x-opencode-session"] = session_id

    # User-Agent: override generic SDK names, keep real custom ones but tag them.
    incoming_ua = incoming.get("User-Agent", "")
    tag = PROXY_UA if neutral else UPSTREAMS[provider_key]["ua_tag"]
    if not incoming_ua or any(g in incoming_ua.lower() for g in GENERIC_UA_SUBSTRINGS):
        out["User-Agent"] = tag
    else:
        # Keep client identity but make clear this hop is our bridge.
        out["User-Agent"] = f"{tag} (via {incoming_ua[:120]})"

    return out, session_id, session_source


def cors_headers():
    """CORS for the API surface JanitorAI calls cross-origin (/v1/*).

    Deliberately NOT applied to /img/* — a wildcard ACAO on the token
    endpoint let any website read the owner's upload token from their browser.
    """
    return {
        "Access-Control-Allow-Origin": "*",
        "Access-Control-Allow-Methods": "GET, POST, PUT, DELETE, PATCH, OPTIONS",
        # Allow everything JanitorAI/browser might send, incl. session header.
        "Access-Control-Allow-Headers": "*",
        # 2.10: let the companion userscript read the route decision from the
        # page's own fetch response (request id, slot, reason, upstream status).
        "Access-Control-Expose-Headers": (
            "X-Zen-Request-Id, X-Zen-Slot, X-Zen-Route-Reason, "
            "X-Zen-Key-Fp, X-Zen-Upstream-Status, X-Zen-Intake, X-Zen-Intake-Skipped, X-Zen-Compat"),
        "Access-Control-Max-Age": "86400",
    }


@app.before_request
def handle_preflight():
    if flask_req.method == "OPTIONS":
        if flask_req.path.startswith("/img/"):
            # No CORS grant for the image store: browsers must not be able to
            # read /img/token (or anything else there) cross-origin.
            return Response(status=204)
        h = cors_headers()
        # Echo requested headers explicitly for picky browsers.
        req_h = flask_req.headers.get("Access-Control-Request-Headers")
        if req_h:
            h["Access-Control-Allow-Headers"] = req_h
        return Response(status=204, headers=h)


INFO_BODY = {
    "status": "ok",
    "proxy": "janitorai-bridge/" + VERSION,
    "upstreams": {k: v["base"] for k, v in UPSTREAMS.items()},
    "usage": "Point JanitorAI base URL at /v1 (e.g. http://SERVER:8081/v1) "
             "and paste the provider's key — it is routed by key prefix.",
    "endpoints": ["/v1/models", "/v1/chat/completions", "/healthz"],
}


def json_resp(obj, status=200, cors=True):
    h = cors_headers() if cors else {}
    h.pop("Access-Control-Max-Age", None)
    h["Content-Type"] = "application/json"
    return Response(json.dumps(obj), status=status, headers=h)


# ===========================================================================
# 2.10 diagnostics: request ids, a redacted ring buffer of upstream attempts,
# owner-only introspection, and human hints for 401/failed requests.
#
# This exists because the 2.9 bridge could only log "401 (165b)" — it kept no
# model, route reason, key fingerprint or upstream error body, so a wrong-slot
# 401 was indistinguishable from an expired key. Everything here is bounded,
# redacted and disabled for unauthenticated remote callers.
# ===========================================================================
_STARTED_AT = time.time()
_REQ_COUNTER = itertools.count(1)
_DIAG_LOCK = threading.Lock()
_DIAG_RING = deque(maxlen=DEBUG_RING)
_LAST_SUCCESS = {}          # key fingerprint -> {"slot","ts","model"}
_LAST_401 = deque(maxlen=5)  # distinct recent 401 summaries


def new_request_id():
    """Short, log-friendly correlation id (monotonic prefix + random suffix)."""
    return "%04x%08x" % (next(_REQ_COUNTER) & 0xFFFF, int.from_bytes(
        os.urandom(4), "big"))


def key_fingerprint(auth_value):
    """Non-secret identity of the caller's key: first 8 hex of sha256(token)."""
    token = bearer_token(auth_value)
    if not token:
        return "none"
    return hashlib.sha256(token.encode()).hexdigest()[:8]


def body_facts(body_bytes):
    """(model, wants_stream, message_count, parsed) from a request body."""
    if not body_bytes:
        return "", False, 0, None
    try:
        parsed = json.loads(body_bytes)
    except (json.JSONDecodeError, UnicodeDecodeError):
        return "", False, 0, None
    if not isinstance(parsed, dict):
        return "", False, 0, None
    model = str(parsed.get("model") or "")
    stream = parsed.get("stream") is True
    msgs = parsed.get("messages")
    count = len(msgs) if isinstance(msgs, list) else 0
    return model, stream, count, parsed


_REDACT_PATTERNS = (
    (re.compile(r"(?i)(bearer\s+)[A-Za-z0-9._\-]{6,}"), r"\1[redacted]"),
    (re.compile(r"\b(sk|oc_sk|hemmingway_live|ry)[-_][A-Za-z0-9._\-]{4,}"),
     "[redacted]"),
)


def redact_text(text, limit=4096):
    """Mask credential-looking strings and truncate. Never returns a key."""
    if not text:
        return ""
    if isinstance(text, bytes):
        text = text.decode("utf-8", "replace")
    out = str(text)
    for pat, repl in _REDACT_PATTERNS:
        out = pat.sub(repl, out)
    if len(out) > limit:
        out = out[:limit] + "…(truncated)"
    return out


def diag_record(entry):
    with _DIAG_LOCK:
        _DIAG_RING.append(entry)
        status = entry.get("upstream_status")
        if status == 401:
            summary = {
                "req_id": entry.get("req_id"),
                "ts": entry.get("ts"),
                "slot": entry.get("slot"),
                "route_reason": entry.get("route_reason"),
                "model": entry.get("model"),
                "key_fp": entry.get("key_fp"),
                "upstream_url": entry.get("upstream_url"),
                "upstream_body": entry.get("upstream_body"),
                "hints": entry.get("hints") or [],
            }
            if not any(x.get("key_fp") == summary["key_fp"]
                       and x.get("slot") == summary["slot"]
                       and x.get("upstream_body") == summary["upstream_body"]
                       for x in _LAST_401):
                _LAST_401.appendleft(summary)


def note_success(slot, keyfp, model):
    if keyfp and keyfp != "none":
        with _DIAG_LOCK:
            _LAST_SUCCESS[keyfp] = {
                "slot": slot, "ts": time.time(), "model": model}


def last_success_slot(keyfp):
    with _DIAG_LOCK:
        rec = _LAST_SUCCESS.get(keyfp)
        return rec["slot"] if rec else None


def error_hints(slot, reason, model, keyfp, status, upstream_suffix=""):
    """Human explanations for a failed upstream exchange (shown in the chat,
    the debug ring and the control panel)."""
    hints = []
    prev = last_success_slot(keyfp)
    if status in (401, 403) and prev and prev != slot:
        hints.append(
            "this key last succeeded on %r but the request was routed to %r "
            "(%s) — the key probably belongs to a different provider"
            % (prev, slot, reason))
    if reason.startswith("model-prefix"):
        hints.append(
            "the slot was chosen by model-name self-routing (%r) — pin the "
            "provider with an explicit path such as /deepseek/v1 or /xiaomi/v1, "
            "or leave ZEN_MODEL_ROUTING=0" % model)
    if status == 401:
        hints.append(
            "upstream rejected the API key (invalid/expired key, wrong provider "
            "for this key, or a key type the plan does not cover)")
    elif status == 403:
        hints.append(
            "upstream accepted transport but refused this key/plan (e.g. "
            "OpenCode 'EntitlementError' means the key has no active Go plan)")
    elif status == 404:
        hints.append(
            "upstream path or model not found — check the model name and the "
            "path prefix in JanitorAI's proxy URL")
    if upstream_suffix and upstream_suffix not in ("/chat/completions",):
        hints.append("upstream suffix was %r" % upstream_suffix)
    return hints


def enrich_error_object(parsed, slot, reason, model, keyfp, status,
                        req_id, upstream_url, upstream_suffix=""):
    """Append a compact `[zen: …]` explanation to a JSON error message.

    We keep the upstream status and the original message; the note only says
    where the request went and why, which is exactly what was missing during
    the 2026-12-02 wrong-slot 401. If the JSON has no obvious message field the
    object is returned untouched.
    """
    if not isinstance(parsed, dict):
        return parsed
    container = None
    message = None
    err = parsed.get("error")
    if isinstance(err, dict) and isinstance(err.get("message"), str):
        container, message = err, err["message"]
    elif isinstance(parsed.get("message"), str):
        container, message = parsed, parsed["message"]
    elif isinstance(parsed.get("detail"), str):
        container, message = parsed, parsed["detail"]
    if container is None or message is None:
        return parsed
    hints = error_hints(slot, reason, model, keyfp, status, upstream_suffix)
    bits = ["routed to %s because %s" % (slot, reason)]
    if model:
        bits.append("model %s" % model)
    if upstream_url:
        display = upstream_url.split("//", 1)[-1]
        if upstream_suffix and display.endswith(upstream_suffix):
            display = display[: -len(upstream_suffix)]
        bits.append("upstream %s%s answered %s"
                    % (display, upstream_suffix or "", status))
    if hints:
        bits.append(hints[0])
    note = "[zen: " + "; ".join(bits) + " | req " + req_id + "]"
    container["message"] = message.rstrip() + "  " + note
    return parsed


def diag_entry(req_id, method, path, extra):
    entry = {
        "req_id": req_id,
        "ts": datetime.now(timezone.utc).isoformat(),
        "method": method,
        "path": path,
        "slot": None,
        "route_reason": None,
        "model": "",
        "stream": False,
        "messages": 0,
        "key_fp": "none",
        "forward": False,
        "upstream_url": None,
        "upstream_status": None,
        "upstream_content_type": None,
        "upstream_body": None,
        "upstream_headers": {},
        "duration_ms": None,
        "hints": [],
    }
    entry.update(extra or {})
    return entry


def _diag_owner_ok():
    """Loopback/private peer with no proxy headers, or the debug token."""
    tok = flask_req.headers.get("X-Zen-Debug-Token", "")
    if DEBUG_TOKEN and tok and hmac.compare_digest(tok, DEBUG_TOKEN):
        return True
    if flask_req.headers.get("X-Forwarded-For"):
        return False  # arrived through a tunnel/proxy: not the owner path
    try:
        addr = ipaddress.ip_address(_client_ip())
    except ValueError:
        return False
    return addr.is_loopback or addr.is_private


def _diag_404():
    # 404 (not 403) so a stranger cannot tell whether /debug exists.
    return json_resp({"error": {"message": "Not found",
                                "type": "invalid_request_error"}}, 404)

def _zen_headers(req_id, slot, reason, keyfp, upstream_status=None):
    """Non-secret routing metadata attached to every proxied response.

    Exposed via CORS so the page's own fetch (and the companion userscript)
    can read which slot answered and why — the missing piece in 2.9.
    """
    h = {
        "X-Zen-Request-Id": req_id or "",
        "X-Zen-Slot": slot or "",
        "X-Zen-Route-Reason": reason or "",
        "X-Zen-Key-Fp": keyfp or "none",
    }
    if upstream_status is not None:
        h["X-Zen-Upstream-Status"] = str(upstream_status)
    return h


def _diag_json(obj, status, entry):
    h = _zen_headers(entry.get("req_id"), entry.get("slot"),
                     entry.get("route_reason"), entry.get("key_fp"),
                     entry.get("upstream_status"))
    resp_h = cors_headers()
    resp_h.pop("Access-Control-Max-Age", None)
    resp_h.update(h)
    resp_h["Content-Type"] = "application/json"
    return Response(json.dumps(obj), status=status, headers=resp_h)


def _maybe_record_last_401(entry):
    """Kept for call-site symmetry; diag_record() already keeps the summaries."""
    return None




@app.route("/", methods=["GET"])
def root():
    # JanitorAI does a GET connectivity check here — must be 200, not 404.
    return json_resp(INFO_BODY)


@app.route("/healthz", methods=["GET"])
def healthz():
    # Minimal on purpose: a public health probe should not fingerprint which
    # upstreams a stranger's tunnel is wired to.
    return json_resp({"ok": True, "v": VERSION})


@app.route("/v1", methods=["GET"])
@app.route("/zen/v1", methods=["GET"])
def base_info():
    return json_resp(INFO_BODY)


def looks_like_chat_request(body_bytes):
    """True if the body is a chat-completions payload (has a `messages` list)."""
    if not body_bytes:
        return False
    try:
        parsed = json.loads(body_bytes)
    except (json.JSONDecodeError, UnicodeDecodeError):
        return False
    return isinstance(parsed, dict) and isinstance(parsed.get("messages"), list)


def strip_api_prefix(full, method=None, body_bytes=None):
    """Map a public path onto an upstream suffix, ignoring which provider it is.

    '/v1/chat/completions' -> '/chat/completions'
    '/zen/go/v1/models'    -> '/models'
    '/models'              -> '/models'   (bare, misconfiguration tolerance)
    Returns None if the path isn't a recognised API path.

    A POST straight at a bare slot root ('/xiaomi') or base ('/v1') means
    the completions endpoint AS the URL (JanitorAI's custom-proxy field
    works that way) and posts to exactly that. Forwarding that to an
    upstream's root returns a 404 page, so map it to '/chat/completions'
    instead.
    """
    if full == "/" and method == "POST" and looks_like_chat_request(body_bytes):
        return "/chat/completions"
    for prefix in ("/zen/go/v1", "/zen/v1", "/v1"):
        if full == prefix or full.startswith(prefix + "/"):
            rest = full[len(prefix):]
            if rest:
                return rest
            if method == "POST" and looks_like_chat_request(body_bytes):
                return "/chat/completions"
            return "/"
    if full in ("/models", "/chat/completions", "/responses", "/messages"):
        return full
    if full.startswith(("/models/", "/chat/", "/responses/", "/messages/")):
        return full
    return None


def _model_prefix_hit(model):
    """(slot, prefix) whose model_prefixes match this model name, or (None,None)."""
    m = (model or "").strip().lower()
    if not m:
        return None, None
    for key, cfg in UPSTREAMS.items():
        for p in cfg.get("model_prefixes", ()):
            if m.startswith(p):
                return key, p
    return None, None


def resolve_route_ex(path, auth_value, body_bytes, incoming_headers, method=None):
    """Pick the provider for this request, and say WHY.

    Order matters: an explicit URL prefix or header beats key sniffing, so a
    client that cannot change its key can still be pinned to a provider.

    Model-name routing is deliberately OFF by default (2.10). Gateways such as
    OpenCode Go serve other vendors' model names (MiMo-*, deepseek-*), so the
    2.9 behaviour silently forwarded a Go key to Xiaomi/DeepSeek's API — the
    "401 Invalid API Key with a valid key" incident of 2026-12-02. Set
    ZEN_MODEL_ROUTING=1 to re-enable it deliberately.

    Returns (provider_key, upstream_suffix, reason) or (None, None, None).
    """
    full = "/" + path if path else "/"

    # 1. Explicit provider path prefix: /hemmingway/v1/chat/completions
    for key, cfg in UPSTREAMS.items():
        for p in cfg["paths"]:
            if full == p or full.startswith(p + "/"):
                suffix = strip_api_prefix(full[len(p):] or "/", method, body_bytes)
                if suffix is not None:
                    return key, suffix, "path:%s" % p

    # 2. Explicit header, e.g. X-Upstream: hemmingway
    hdr = (incoming_headers.get("X-Upstream")
           or incoming_headers.get("X-Zen-Upstream") or "").strip().lower()
    if hdr in UPSTREAMS:
        suffix = strip_api_prefix(full, method, body_bytes)
        if suffix is not None:
            return hdr, suffix, "header:x-upstream"

    # 3. API key prefix — lets one ngrok URL serve every provider with no
    #    per-provider path. This is the normal path for JanitorAI.
    token = bearer_token(auth_value)
    for key, cfg in UPSTREAMS.items():
        if cfg["key_prefix"] and token.startswith(cfg["key_prefix"]):
            suffix = strip_api_prefix(full, method, body_bytes)
            if suffix is not None:
                return key, suffix, "key-prefix:%s" % cfg["key_prefix"]

    # 4. Model name in the body — OPT-IN ONLY (see docstring). Kept for users
    #    who really want "generic URL + model says the provider".
    if MODEL_ROUTING and body_bytes:
        try:
            parsed = json.loads(body_bytes)
            if isinstance(parsed, dict):
                model = str(parsed.get("model") or "")
                mkey, mprefix = _model_prefix_hit(model)
                if mkey:
                    suffix = strip_api_prefix(full, method, body_bytes)
                    if suffix is not None:
                        return mkey, suffix, "model-prefix:%s" % mprefix
        except (json.JSONDecodeError, UnicodeDecodeError):
            pass

    # 5. Default provider.
    suffix = strip_api_prefix(full, method, body_bytes)
    if suffix is not None:
        return DEFAULT_PROVIDER, suffix, "default"
    return None, None, None


def resolve_route(path, auth_value, body_bytes, incoming_headers, method=None):
    """Backwards-compatible (slot, suffix) wrapper around resolve_route_ex."""
    key, suffix, _reason = resolve_route_ex(
        path, auth_value, body_bytes, incoming_headers, method)
    return key, suffix


def preview_route(path, method, body_bytes, auth_value="", incoming_headers=None):
    """Dry-run routing decision for /route/preview and the editor harness.

    Never forwards anything and never echoes the key — only a fingerprint.
    """
    incoming_headers = incoming_headers or {}
    display_path = "/" + str(path or "").lstrip("/")
    slot, suffix, reason = resolve_route_ex(
        display_path.lstrip("/"), auth_value, body_bytes,
        incoming_headers, method)
    model, stream, nmsg, _parsed = body_facts(body_bytes)
    keyfp = key_fingerprint(auth_value)
    mslot, mprefix = _model_prefix_hit(model)
    warnings = []
    # When model-name routing is off, the slot/reason already says where the
    # request goes; model_prefix_match stays in the JSON for diagnostics. Only
    # the opt-in mode warns, because a key/provider mismatch is then a 401 risk.
    if mslot and MODEL_ROUTING and slot == mslot:
        warnings.append(
            "model-name self-routing is ON and selected %r because the model "
            "starts with %r. A key for a different provider will 401 here."
            % (mslot, mprefix))
    if auth_value and not bearer_token(auth_value):
        warnings.append("Authorization header is present but not a bearer token")
    if slot is None:
        warnings.append("no route matches this path/method")
    return {
        "ok": slot is not None,
        "path": path,
        "method": method or "GET",
        "slot": slot,
        "upstream_suffix": suffix,
        "reason": reason,
        "model": model,
        "stream": stream,
        "messages": nmsg,
        "key_fp": keyfp,
        "model_routing": MODEL_ROUTING,
        "model_prefix_match": ({"slot": mslot, "prefix": mprefix}
                               if mslot else None),
        "warnings": warnings,
    }



@app.route("/models", methods=["GET"])
def root_models():
    # In case JanitorAI is pointed at the bare host instead of /v1.
    return proxy_passthrough("models")


def _client_ip():
    """Best client IP for this request.

    X-Forwarded-For is trusted ONLY when the direct peer is loopback — that is
    the tunnel agent forwarding for the whole internet. A direct LAN hit can
    forge XFF, so there remote_addr is the truth. Inside a trusted XFF the
    LAST entry is the edge-appended real client (forged earlier hops are
    irrelevant because the edge appends after them).
    """
    remote = flask_req.remote_addr or ""
    peer = remote[7:] if remote.startswith("::ffff:") else remote
    if peer in ("127.0.0.1", "::1", "localhost"):
        xff = flask_req.headers.get("X-Forwarded-For", "")
        if xff:
            last = xff.split(",")[-1].strip()
            if last:
                return last
    return remote


def _is_private_ip(ip):
    """True for any address that must never count as 'the owner's network'.

    Uses the ipaddress module rather than hand-rolled octets: the old version
    treated every ::ffff:* address as private (a public IPv4-mapped address
    got owner trust) and missed fd00::/8.
    """
    if not ip:
        return False
    v = ip.strip().strip("[]")
    if v.lower() == "localhost":
        return True
    try:
        addr = ipaddress.ip_address(v)
    except ValueError:
        return False
    if isinstance(addr, ipaddress.IPv6Address) and addr.ipv4_mapped:
        addr = addr.ipv4_mapped
    return bool(addr.is_private or addr.is_loopback or addr.is_link_local
                or addr.is_reserved or addr.is_multicast or addr.is_unspecified)


# ---------------------------------------------------------------------------
# Owner-key pinning (trust on first use).
#
# Binding an IP as an owner device is what hands out the upload token, so it
# must not accept just any key: any visitor with their OWN valid upstream key
# could otherwise POST one chat through the tunnel, get bound, and collect
# the token. The first successful authenticated chat pins sha256(bearer);
# every later bind must match it. OWNER_KEY_SHA256 overrides the pin.
# ---------------------------------------------------------------------------
OWNER_KEY_SHA256 = os.environ.get("OWNER_KEY_SHA256", "").strip().lower()
_owner_hash_cache = None
_owner_hash_lock = threading.Lock()


def _owner_hash_file():
    return ZEN_CONFIG_DIR / "owner-key.sha256"


def _key_fingerprint(bearer):
    return hashlib.sha256((bearer or "").encode("utf-8")).hexdigest()


def _owner_hashes():
    """Every accepted owner-key hash: the OWNER_KEY_SHA256 list union the
    TOFU-pinned file. Multiple keys are a first-class case: forward mode puts
    the third-party API's key in JanitorAI, so it must be enterable as an
    owner too, and switching providers must not invalidate the old one.
    """
    global _owner_hash_cache
    if _owner_hash_cache is None:
        with _owner_hash_lock:
            if _owner_hash_cache is None:
                s = set()
                if OWNER_KEY_SHA256:
                    s.update(p for p in
                             (x.strip().lower() for x in OWNER_KEY_SHA256.split(",")) if p)
                try:
                    pinned = _owner_hash_file().read_text().strip().lower()
                    if pinned:
                        s.add(pinned)
                except OSError:
                    pass
                _owner_hash_cache = s
    return _owner_hash_cache


def key_is_owner(bearer):
    """True when this key is an owner's (pinning it on the very first success)."""
    global _owner_hash_cache
    if not bearer:
        return False
    fp = _key_fingerprint(bearer)
    known = _owner_hashes()
    if known:
        return any(hmac.compare_digest(fp, h) for h in known)
    with _owner_hash_lock:
        known = _owner_hashes()
        if known:
            return any(hmac.compare_digest(fp, h) for h in known)
        try:
            ZEN_CONFIG_DIR.mkdir(parents=True, exist_ok=True)
            f = _owner_hash_file()
            f.write_text(fp + "\n")
            try:
                f.chmod(0o600)
            except OSError:
                pass
            log.warning("[imghost] owner key pinned (first successful chat) "
                        "fp=%s… — later device binds must use the same key", fp[:12])
        except OSError as e:
            log.warning("[imghost] owner-key pin failed (%s) — binding disabled", e)
            return False
        _owner_hash_cache = {fp}
        return True


# IPs that have recently sent an authenticated chat request (the owner's
# devices, wherever they are). Bootstrapping the upload token is allowed
# only for these.
_seen_auth_ips = OrderedDict()  # ip -> last-seen ts
_auth_ip_lock = threading.Lock()
IP_BIND_TTL = 12 * 3600.0


def remember_auth_ip(bearer=""):
    """Bind this IP as an owner device — only for the owner's own key."""
    ip = _client_ip()
    if not ip:
        return
    if not key_is_owner(bearer):
        log.info("[imghost] successful chat from %s not bound (key is not the "
                 "pinned owner key)", ip)
        return
    with _auth_ip_lock:
        _seen_auth_ips[ip] = time.time()
        _seen_auth_ips.move_to_end(ip)
        while len(_seen_auth_ips) > 256:
            _seen_auth_ips.popitem(last=False)
        stale = [k for k, t in _seen_auth_ips.items() if time.time() - t > IP_BIND_TTL]
        for k in stale:
            _seen_auth_ips.pop(k, None)


def client_is_bound():
    """True for direct private-network clients or IPs seen chatting recently."""
    ip = _client_ip()
    if not ip:
        return False
    if _is_private_ip(ip) and not flask_req.headers.get("X-Forwarded-For"):
        return True  # direct hit from inside the LAN
    with _auth_ip_lock:
        t = _seen_auth_ips.get(ip)
    return bool(t and (time.time() - t) < IP_BIND_TTL)


@app.route("/img/token", methods=["GET"])
def img_token():
    """Zero-setup bootstrap: hand the upload token to the user's own network.

    Accepted proofs, cheapest first:
      1. already-bound IP or a direct LAN/loopback hit;
      2. Authorization carries the pinned OWNER key: binds the caller and
         returns the token immediately. Nothing is forwarded upstream, so no
         chat message is sent and no model call is spent (this replaces the
         old "send one chat message to bind" dance). Trust-on-first-use stays
         exclusive to successful chats, so an unknown key cannot bootstrap
         itself through this door.
    Anyone else (public internet) gets 403. Never CORS-open: a browser page
    must not be able to read this response.
    """
    if not IMAGE_UPLOAD_TOKEN:
        return json_resp({"ok": True, "token": "", "auth": "disabled"}, cors=False)
    if client_is_bound():
        return json_resp({"ok": True, "token": IMAGE_UPLOAD_TOKEN}, cors=False)
    bearer = bearer_token(flask_req.headers.get("Authorization", ""))
    if bearer and _owner_hashes() and key_is_owner(bearer):
        remember_auth_ip(bearer)
        log.info("[imghost] token bootstrap by owner key from %s (no chat needed)",
                 _client_ip())
        return json_resp({"ok": True, "token": IMAGE_UPLOAD_TOKEN}, cors=False)
    log.info("[imghost] token bootstrap refused for non-private client %s (xff=%s)",
             flask_req.remote_addr,
             (flask_req.headers.get("X-Forwarded-For") or "").split(",")[-1][:20])
    return json_resp({"error": {"message": "Not on the owner's network",
                                "type": "auth_error"}}, 403, cors=False)


def _enforce_image_quota():
    """Oldest-first eviction once the store exceeds IMAGE_DIR_MAX_BYTES.

    This is the abuse story for an open store: random uploads cannot grow the
    disk past the cap, and nobody needs a token to keep sharing images.
    """
    if IMAGE_DIR_MAX_BYTES <= 0:
        return
    try:
        entries = []
        total = 0
        with os.scandir(IMAGE_DIR) as it:
            for e in it:
                if not e.is_file():
                    continue
                st = e.stat()
                entries.append((st.st_mtime, st.st_size, e.name))
                total += st.st_size
        if total <= IMAGE_DIR_MAX_BYTES:
            return
        entries.sort()  # oldest first
        for _mtime, size, name in entries:
            if total <= IMAGE_DIR_MAX_BYTES:
                break
            try:
                (IMAGE_DIR / name).unlink(missing_ok=True)
                total -= size
                log.info("[imghost] quota evicted %s (%.1f KB), store now %.1f MB / %.1f MB",
                         name, size / 1024.0, total / 1e6, IMAGE_DIR_MAX_BYTES / 1e6)
            except OSError:
                pass
    except OSError as e:
        log.warning("[imghost] quota check failed: %s", e)


def _persist_image_bytes(raw_chunks, orig_name):
    """Write image bytes to the store. Returns (name, total)."""
    orig = orig_name or "image.png"
    ext = pathlib.Path(orig).suffix.lower()
    mime_map = _store_mime_map()
    if ext not in mime_map:
        if not IMAGE_INTAKE:
            raise RuntimeError("unsupported file type for this store")
        ext = ".png"
    name = f"{int(time.time())}-{uuid.uuid4().hex[:10]}{ext}"

    IMAGE_DIR.mkdir(parents=True, exist_ok=True)
    dest = IMAGE_DIR / name
    total = 0
    try:
        with dest.open("wb") as out:
            for chunk in raw_chunks:
                if not chunk:
                    continue
                total += len(chunk)
                if total > IMAGE_INTAKE_MAX_BYTES:
                    raise RuntimeError(
                        f"image exceeds {IMAGE_INTAKE_MAX_BYTES} byte cap")
                out.write(chunk)
    except Exception:
        dest.unlink(missing_ok=True)
        raise

    mime = mime_map.get(ext, "application/octet-stream")
    meta = {"mime": mime, "orig": pathlib.Path(orig).name,  # basename only:
            "size": total,  # a full path here leaked the owner's disk layout
            "at": datetime.now(timezone.utc).isoformat()}
    (IMAGE_DIR / (name + ".json")).write_text(json.dumps(meta))
    _enforce_image_quota()
    return name, mime, total


def _store_open():
    """True when uploads need no token (env unset/off/open/none)."""
    mode = os.environ.get("IMAGE_UPLOAD_TOKEN", "").strip().lower()
    return mode in ("", "off", "0", "false", "no", "none", "open")


def _img_upload_response(name, total):
    path = "/img/" + name
    url = (IMAGE_PUBLIC_HOST if IMAGE_PUBLIC_HOST else "") + path
    log.info("[imghost] stored %s (%.1f KB) -> %s", name, total / 1024.0, url)
    return json_resp({"ok": True, "path": path, "url": url,
                      "id": name, "size": total}, cors=False)


@app.route("/img/upload", methods=["POST"])
def img_upload():
    """Self-hosted image store: persistent, no moderation, no 4-link cap.

    Two upload shapes:
      - multipart form with a `file` part (curl / desktop tooling)
      - JSON {"name": "file.png", "data": "<base64>"} — what the userscript
        sends, immune to FormData quirks inside userscript sandboxes.
    Intake later fetches stored images back via localhost (see _localize_url),
    so vision attachment never depends on the public tunnel."""
    tok = flask_req.headers.get("X-Upload-Token", "")
    if IMAGE_UPLOAD_TOKEN and not hmac.compare_digest(tok, IMAGE_UPLOAD_TOKEN):
        log.warning("[imghost] upload rejected (bad/missing token) from %s",
                    flask_req.remote_addr)
        return json_resp({"error": {"message": "Invalid or missing X-Upload-Token",
                                    "type": "auth_error"}}, 401, cors=False)

    if flask_req.is_json:
        payload = flask_req.get_json(silent=True) or {}
        b64 = str(payload.get("data") or "")
        if not b64:
            return json_resp({"error": {"message": "No 'data' (base64) in JSON upload",
                                        "type": "invalid_request_error"}}, 400, cors=False)
        # Cap BEFORE decoding: b64 inflates 4/3, and decoding a huge string
        # first is exactly how a memory spike happens.
        if len(b64) > int(IMAGE_INTAKE_MAX_BYTES * 4 / 3) + 4096:
            return json_resp({"error": {"message": "Image too large",
                                        "type": "invalid_request_error"}}, 413, cors=False)
        try:
            raw = base64.b64decode(b64)
        except Exception as e:
            return json_resp({"error": {"message": "Invalid base64 data: %s" % e,
                                        "type": "invalid_request_error"}}, 400, cors=False)
        try:
            name, _mime, total = _persist_image_bytes([raw],
                                                      str(payload.get("name") or "image.png"))
        except Exception as e:
            log.warning("[imghost] upload failed: %s", e)
            return json_resp({"error": {"message": str(e),
                                        "type": "invalid_request_error"}}, 400, cors=False)
        return _img_upload_response(name, total)

    f = flask_req.files.get("file")
    if f is None and flask_req.files:
        f = next(iter(flask_req.files.values()))
    if f is None or not f.filename:
        return json_resp({"error": {"message": "No file part in upload",
                                    "type": "invalid_request_error"}}, 400, cors=False)

    def _chunks():
        while True:
            chunk = f.stream.read(65536)
            if not chunk:
                break
            yield chunk

    try:
        name, _mime, total = _persist_image_bytes(_chunks(), f.filename)
    except Exception as e:
        log.warning("[imghost] upload failed: %s", e)
        return json_resp({"error": {"message": str(e),
                                    "type": "invalid_request_error"}}, 400, cors=False)
    return _img_upload_response(name, total)


_IMG_MIME_BY_EXT = {".png": "image/png", ".jpg": "image/jpeg",
                    ".jpeg": "image/jpeg", ".webp": "image/webp",
                    ".gif": "image/gif"}


# Only files THIS bridge created may be served: <epoch>-<10 hex>.<ext>.
# pathlib.Path(name).name blocks traversal but NOT dotfiles, which is exactly
# how /img/.upload-token was publicly readable.
_SAFE_IMAGE_NAME_RE = _safe_store_name_re()


def _static_headers():
    """Headers for public static files — deliberately NO CORS.

    /v1/* is CORS-open because JanitorAI calls it cross-origin. /img/* is a
    plain image host: a wildcard ACAO there let any website read the token
    endpoint's response out of the owner's browser.
    """
    return {"Cache-Control": "public, max-age=31536000, immutable"}


@app.route("/img/<name>", methods=["GET"])
def img_get(name):
    """Serve a stored image. Public read — but only files we created."""
    if not _SAFE_IMAGE_NAME_RE.match(name or ""):
        return json_resp({"error": {"message": "Not found",
                                    "type": "invalid_request_error"}}, 404, cors=False)
    safe = pathlib.Path(name).name  # belt and braces
    p = IMAGE_DIR / safe
    if not p.is_file():
        return json_resp({"error": {"message": "Not found",
                                    "type": "invalid_request_error"}}, 404, cors=False)
    mime = None
    try:
        meta = json.loads((IMAGE_DIR / (safe + ".json")).read_text())
        mime = meta.get("mime")
    except (OSError, ValueError):
        pass
    if not mime:
        mime = _ALL_STORE_MIME.get(p.suffix.lower(), "application/octet-stream")
    headers = _static_headers()
    headers["X-Content-Type-Options"] = "nosniff"
    return Response(p.read_bytes(), status=200, content_type=mime,
                    headers=headers)



# ---------------------------------------------------------------------------
# 2.10 route preview + capabilities (public, cheap, no forwarding)
# ---------------------------------------------------------------------------
def _public_slots():
    """Slot names/labels/path aliases for the route harness (no bases/keys)."""
    return [{
        "name": name,
        "label": cfg.get("label") or name,
        "paths": list(cfg.get("paths", ())),
        "model_prefixes": list(cfg.get("model_prefixes", ())),
        "compat": cfg.get("compat"),
    } for name, cfg in UPSTREAMS.items()]


@app.route("/capabilities", methods=["GET"])
def capabilities():
    """Feature advertisement for the companion userscript / control panel."""
    return json_resp({
        "ok": True,
        "v": VERSION,
        "features": {
            "images": IMAGE_INTAKE,
            "audio": MEDIA_AUDIO,
            "files": MEDIA_FILES,
            "video": False,
            "model_routing": MODEL_ROUTING,
            "error_enrich": ERROR_ENRICH,
            "diagnostics": True,
            "route_preview": True,
        },
        "slots": _public_slots(),
        "limits": {
            "max_images": IMAGE_INTAKE_MAX_IMAGES,
            "max_dim": IMAGE_INTAKE_MAX_DIM,
            "max_image_bytes": IMAGE_INTAKE_MAX_BYTES,
            "max_audio": MEDIA_MAX_AUDIO,
            "max_files": MEDIA_MAX_FILES,
            "last_n": IMAGE_INTAKE_LAST_N,
        },
        "store": {"open": _store_open()},
    })


def _preview_from_request():
    payload = flask_req.get_json(silent=True) or {}
    path = str(payload.get("path") or "/v1/chat/completions")
    method = str(payload.get("method") or "POST").upper()
    model = str(payload.get("model") or "")
    hdrs = payload.get("headers") or {}
    auth = (hdrs.get("Authorization") or hdrs.get("authorization")
            or payload.get("authorization") or "")
    raw_body = payload.get("body")
    if isinstance(raw_body, dict):
        body_bytes = json.dumps(raw_body).encode()
    elif isinstance(raw_body, str):
        body_bytes = raw_body.encode()
    else:
        msgs = payload.get("messages")
        if not isinstance(msgs, list) or not msgs:
            msgs = [{"role": "user", "content": "ping"}]
        body_bytes = json.dumps({"model": model, "messages": msgs,
                                 "stream": bool(payload.get("stream"))}
                                ).encode()
    return path, method, body_bytes, auth, hdrs


@app.route("/route/preview", methods=["POST", "GET"])
def route_preview_public():
    """Dry-run: which slot would this URL/model/key combination use, and why?

    Public on purpose: it forwards nothing, echoes no secret and is what the
    model-editor harness in the userscript calls while you edit a proxy config.
    """
    path, method, body_bytes, auth, hdrs = _preview_from_request()
    return json_resp(preview_route(path, method, body_bytes, auth, hdrs))


# ---------------------------------------------------------------------------
# 2.10 diagnostics (owner-only; loopback/private peer or X-Zen-Debug-Token)
# ---------------------------------------------------------------------------
@app.route("/debug/ping", methods=["GET"])
def debug_ping():
    if not _diag_owner_ok():
        return _diag_404()
    return json_resp({"ok": True, "v": VERSION,
                      "uptime_s": int(time.time() - _STARTED_AT)})


@app.route("/debug/last", methods=["GET"])
def debug_last():
    if not _diag_owner_ok():
        return _diag_404()
    try:
        n = max(1, min(100, int(flask_req.args.get("n", "20"))))
    except ValueError:
        n = 20
    errors_only = flask_req.args.get("errors") in ("1", "true", "yes")
    with _DIAG_LOCK:
        entries = list(_DIAG_RING)
    if errors_only:
        entries = [e for e in entries
                   if (e.get("upstream_status") or 0) >= 400
                   or (e.get("upstream_status") or 0) < 0]
    return json_resp({"ok": True, "count": len(entries),
                      "entries": entries[-n:]})


@app.route("/debug/requests/<req_id>", methods=["GET"])
def debug_request(req_id):
    if not _diag_owner_ok():
        return _diag_404()
    with _DIAG_LOCK:
        for e in _DIAG_RING:
            if e.get("req_id") == req_id:
                return json_resp({"ok": True, "entry": e})
    return json_resp({"ok": False, "error": "unknown req_id"}, 404)


@app.route("/debug/last401", methods=["GET"])
def debug_last401():
    if not _diag_owner_ok():
        return _diag_404()
    with _DIAG_LOCK:
        items = list(_LAST_401)
    return json_resp({"ok": True, "count": len(items), "items": items})


@app.route("/debug/config", methods=["GET"])
def debug_config():
    if not _diag_owner_ok():
        return _diag_404()
    warnings = []
    if MODEL_ROUTING:
        warnings.append("ZEN_MODEL_ROUTING is ON: model names can override the "
                        "URL path and send a key to another provider")
    if not IMAGE_PUBLIC_HOST:
        warnings.append("IMAGE_PUBLIC_HOST is unset: uploaded links are relative")
    if not DEBUG_TOKEN:
        warnings.append("ZEN_DEBUG_TOKEN is unset: /debug is loopback-only")
    if os.environ.get("IMAGE_UPLOAD_TOKEN"):
        mode = os.environ["IMAGE_UPLOAD_TOKEN"].lower()
        if mode not in ("off", "0", "false", "no"):
            warnings.append("token mode is enabled for uploads")
    return json_resp({
        "ok": True,
        "v": VERSION,
        "pid": os.getpid(),
        "uptime_s": int(time.time() - _STARTED_AT),
        "started_at": datetime.fromtimestamp(_STARTED_AT,
                                             timezone.utc).isoformat(),
        "flags": {
            "MODEL_ROUTING": MODEL_ROUTING,
            "ERROR_ENRICH": ERROR_ENRICH,
            "DEBUG_TOKEN_set": bool(DEBUG_TOKEN),
            "DEBUG_RING": DEBUG_RING,
            "IMAGE_INTAKE": IMAGE_INTAKE,
            "IMAGE_INTAKE_MAX_IMAGES": IMAGE_INTAKE_MAX_IMAGES,
            "IMAGE_INTAKE_MAX_DIM": IMAGE_INTAKE_MAX_DIM,
            "IMAGE_INTAKE_LAST_N": IMAGE_INTAKE_LAST_N,
            "IMAGE_INTAKE_CACHE": IMAGE_INTAKE_CACHE_SIZE,
        },
        "upstreams": {
            k: {
                "base": v["base"],
                "paths": list(v["paths"]),
                "key_prefix": v["key_prefix"],
                "model_prefixes": list(v.get("model_prefixes", ())),
                "session_header": v["session_header"],
            } for k, v in UPSTREAMS.items()
        },
        "default_provider": DEFAULT_PROVIDER,
        "store": {
            "dir": str(IMAGE_DIR),
            "public_host": IMAGE_PUBLIC_HOST,
            "quota_bytes": IMAGE_DIR_MAX_BYTES,
            "config_dir": str(ZEN_CONFIG_DIR),
        },
        "image": {
            "intake": IMAGE_INTAKE,
            "max_images": IMAGE_INTAKE_MAX_IMAGES,
            "max_dim": IMAGE_INTAKE_MAX_DIM,
            "max_bytes": IMAGE_INTAKE_MAX_BYTES,
            "cache_size": IMAGE_INTAKE_CACHE_SIZE,
        },
        "warnings": warnings,
    })


@app.route("/debug/route", methods=["POST", "GET"])
def debug_route():
    if not _diag_owner_ok():
        return _diag_404()
    path, method, body_bytes, auth, hdrs = _preview_from_request()
    return json_resp(preview_route(path, method, body_bytes, auth, hdrs))

@app.route("/<path:path>", methods=["GET", "POST", "PUT", "DELETE", "PATCH"])
def proxy_passthrough(path=""):
    t0 = time.time()
    req_id = new_request_id()
    incoming = flask_req.headers
    body = flask_req.get_data()
    model, wants_stream, nmsgs, _parsed = body_facts(body)
    keyfp = key_fingerprint(incoming.get("Authorization", ""))
    entry = diag_entry(req_id, flask_req.method, flask_req.path, {
        "model": model,
        "stream": wants_stream,
        "messages": nmsgs,
        "key_fp": keyfp,
        "request_bytes": len(body or b""),
    })

    # --- 1) Route FIRST. 2.10 moved the image intake below routing so an
    # unroutable path or a refused forward request can never make the bridge
    # perform outbound fetches on behalf of an unauthenticated caller.
    fwd_header = (incoming.get("X-Zen-Forward-Origin") or "").strip()
    fwd_origin, fwd_reason = _validated_forward_origin()
    neutral = False
    if fwd_header and not fwd_origin:
        log.warning("[forward] refused (%s) from %s req=%s", fwd_reason,
                    _client_ip(), req_id)
        return _diag_json({"error": {"message": "Forward refused: " + fwd_reason,
                                     "type": "proxy_error"}}, 403, entry)
    if fwd_origin:
        provider_key = DEFAULT_PROVIDER
        cfg = UPSTREAMS[provider_key]
        q = (flask_req.query_string.decode("utf-8", "replace")
             if flask_req.query_string else "")
        url = fwd_origin + flask_req.path + (("?" + q) if q else "")
        suffix = flask_req.path
        neutral = True
        slot_label = "forward"
        reason = "forward"
        entry["forward_origin"] = fwd_origin
        log.info("[forward] %s %s -> %s req=%s", flask_req.method,
                 flask_req.path, fwd_origin, req_id)
    else:
        provider_key, suffix, reason = resolve_route_ex(
            path, incoming.get("Authorization", ""), body, incoming,
            flask_req.method)
        if suffix is None:
            log.info("404 %s %s req=%s", flask_req.method, flask_req.path, req_id)
            entry["slot"] = None
            entry["route_reason"] = "no-route"
            return _diag_json(
                {"error": {"message": f"Not found: {flask_req.path}. Use /v1/... ",
                           "type": "invalid_request_error"}}, 404, entry)
        cfg = UPSTREAMS[provider_key]
        url = cfg["base"] + suffix
        slot_label = provider_key

    # --- 2) Media intake, now that the destination is known.
    body, n_images = maybe_transform_body(body, flask_req.path)
    if not neutral:
        body, compat_notes = adapt_body_for_slot(provider_key, body)
    else:
        compat_notes = []
    entry.update({
        "slot": slot_label,
        "route_reason": reason,
        "upstream_url": url,
        "upstream_suffix": suffix,
        "intake_images": n_images,
        "compat": compat_notes,
        "forward": bool(fwd_origin),
    })

    params = flask_req.args
    headers, session_id, session_source = build_upstream_headers(
        provider_key, neutral=neutral)

    # Stream if client asked for it or expects SSE.
    if "text/event-stream" in incoming.get("Accept", ""):
        wants_stream = True
    entry["stream"] = wants_stream

    log.info("req=%s %s %s -> %s [%s, reason=%s, model=%s, keyfp=%s, "
             "session:%s... via %s] stream=%s %db",
             req_id, flask_req.method, flask_req.path, url, slot_label, reason,
             model or "-", keyfp, session_id[:8], session_source,
             wants_stream, len(body or b""))

    try:
        if wants_stream:
            up = requests.request(flask_req.method, url, headers=headers,
                                  data=body, params=params, stream=True,
                                  timeout=(10, 300))
            # Self-heal: if we somehow still missed the session, retry once.
            # OpenCode-only — no other provider has this requirement (and
            # forwarded requests are someone else's API: no session header).
            if not neutral and up.status_code == 400 and cfg["session_header"]:
                try:
                    err = up.json()
                    if "MissingSessionID" in json.dumps(err):
                        headers["x-opencode-session"] = DEFAULT_SESSION
                        up = requests.request(flask_req.method, url,
                                              headers=headers, data=body,
                                              params=params, stream=True,
                                              timeout=(10, 300))
                except ValueError:
                    pass
            if up.status_code < 400:
                remember_auth_ip(bearer_token(incoming.get("Authorization", "")))
                note_success(slot_label, keyfp, model)

            up_ct = up.headers.get("content-type", "text/event-stream")
            h = cors_headers()
            h.pop("Access-Control-Max-Age", None)
            for k, v in up.headers.items():
                if k.lower() not in ("transfer-encoding", "content-encoding",
                                     "content-length", "connection"):
                    h[k] = v
            h.update(_zen_headers(req_id, slot_label, reason, keyfp,
                                  up.status_code))
            h["Content-Type"] = up_ct
            h["X-Zen-Intake"] = str(n_images)
            if compat_notes:
                h["X-Zen-Compat"] = ", ".join(compat_notes)

            # 2.12: real chat traffic streams. An upstream 4xx error on a
            # streaming request is small JSON, so buffer it and enrich it —
            # otherwise the in-chat 401 loses the routing explanation (the
            # exact gap the 2026-12-02 incident exposed).
            if up.status_code >= 400:
                try:
                    err_raw = b""
                    for chunk in up.iter_content(65536):
                        if chunk:
                            err_raw += chunk
                            if len(err_raw) >= 65536:
                                break
                except Exception:
                    err_raw = b""
                out = err_raw
                if ERROR_ENRICH:
                    looks_json = ("json" in up_ct.lower()
                                  or err_raw.lstrip()[:1] == b"{")
                    if looks_json:
                        try:
                            parsed_err = json.loads(err_raw)
                            parsed_err = enrich_error_object(
                                parsed_err, slot_label, reason, model, keyfp,
                                up.status_code, req_id, url, suffix)
                            out = json.dumps(parsed_err).encode()
                            h["Content-Type"] = "application/json"
                        except (json.JSONDecodeError, UnicodeDecodeError):
                            pass
                entry.update({
                    "duration_ms": int((time.time() - t0) * 1000),
                    "upstream_status": up.status_code,
                    "upstream_content_type": up_ct,
                    "upstream_body": redact_text(out),
                })
                entry["hints"] = error_hints(slot_label, reason, model, keyfp,
                                             up.status_code, suffix)
                log.warning("req=%s <- %d %s (stream error buffered, %.1fs) "
                            "hints=%s", req_id, up.status_code, url,
                            time.time() - t0, "; ".join(entry["hints"]) or "-")
                _maybe_record_last_401(entry)
                diag_record(entry)
                return Response(out, status=up.status_code, headers=h)

            def generate():
                captured = bytearray()
                try:
                    for chunk in up.iter_content(chunk_size=None):
                        if chunk:
                            if len(captured) < 4096:
                                captured.extend(chunk[:4096 - len(captured)])
                            yield chunk
                except (ConnectionError, BrokenPipeError):
                    pass
                finally:
                    status = up.status_code
                    entry["duration_ms"] = int((time.time() - t0) * 1000)
                    entry["upstream_status"] = status
                    entry["upstream_content_type"] = up_ct
                    if status >= 400:
                        entry["upstream_body"] = redact_text(bytes(captured))
                        entry["hints"] = error_hints(
                            slot_label, reason, model, keyfp, status, suffix)
                        log.warning("req=%s <- %d %s (stream, %.1fs) hints=%s",
                                    req_id, status, url, time.time() - t0,
                                    "; ".join(entry["hints"]) or "-")
                        _maybe_record_last_401(entry)
                    diag_record(entry)

            log.info("<- req=%s %d %s (stream, %.1fs)", req_id, up.status_code,
                     url, time.time() - t0)
            return Response(generate(), status=up.status_code,
                            content_type=up_ct, headers=h)

        up = requests.request(flask_req.method, url, headers=headers,
                              data=body, params=params, timeout=(10, 120))
        if not neutral and up.status_code == 400 and cfg["session_header"]:
            try:
                if "MissingSessionID" in up.text:
                    log.warning("req=%s upstream still reports MissingSessionID, "
                                "retrying with default session", req_id)
                    headers["x-opencode-session"] = DEFAULT_SESSION
                    up = requests.request(flask_req.method, url,
                                          headers=headers, data=body,
                                          params=params, timeout=(10, 120))
            except requests.RequestException:
                pass
        if up.status_code < 400:
            remember_auth_ip(bearer_token(incoming.get("Authorization", "")))
            note_success(slot_label, keyfp, model)

        h = cors_headers()
        h.pop("Access-Control-Max-Age", None)
        ct = up.headers.get("content-type", "")
        out = up.content
        entry.update({
            "duration_ms": int((time.time() - t0) * 1000),
            "upstream_status": up.status_code,
            "upstream_content_type": ct,
            "upstream_headers": {
                k: v for k, v in up.headers.items()
                if k.lower() in ("content-type", "www-authenticate",
                                 "retry-after", "x-request-id", "cf-ray",
                                 "x-opencode-endpoint-id")
            },
        })
        if up.status_code >= 400:
            entry["hints"] = error_hints(slot_label, reason, model, keyfp,
                                         up.status_code, suffix)
            entry["upstream_body"] = redact_text(out)
            # 2.10: surface the routing context in the message JanitorAI
            # displays, so a wrong-slot 401 explains itself in the chat.
            if ERROR_ENRICH:
                if "application/json" in ct.lower() or out.lstrip()[:1] == b"{":
                    try:
                        parsed_err = json.loads(out)
                        parsed_err = enrich_error_object(
                            parsed_err, slot_label, reason, model, keyfp,
                            up.status_code, req_id, url, suffix)
                        out = json.dumps(parsed_err).encode()
                        ct = "application/json"
                    except (json.JSONDecodeError, UnicodeDecodeError):
                        pass
                elif "text/html" in ct.lower():
                    # Old behaviour relabelled this "invalid API path"; keep the
                    # useful hint but say what actually happened.
                    out = json.dumps({"error": {
                        "message": (
                            "Upstream returned an HTML page (status %d) for the "
                            "%s slot — usually a WAF/portal page or a wrong API "
                            "path. req %s. [zen: routed to %s because %s]"
                            % (up.status_code, slot_label, req_id,
                               slot_label, reason)),
                        "type": "proxy_error",
                        "code": up.status_code}}).encode()
                    ct = "application/json"
        if ct:
            h["Content-Type"] = ct
        h.update(_zen_headers(req_id, slot_label, reason, keyfp,
                              up.status_code))
        h["X-Zen-Intake"] = str(n_images)
        if compat_notes:
            h["X-Zen-Compat"] = ", ".join(compat_notes)
        if up.status_code >= 400:
            log.warning("req=%s <- %d %s (%db, %.1fs) hints=%s", req_id,
                        up.status_code, url, len(out), time.time() - t0,
                        "; ".join(entry["hints"]) or "-")
            _maybe_record_last_401(entry)
        else:
            log.info("<- req=%s %d %s (%db, %.1fs)", req_id, up.status_code,
                     url, len(out), time.time() - t0)
        diag_record(entry)
        return Response(out, status=up.status_code, headers=h)

    except requests.exceptions.ConnectionError as e:
        log.error("req=%s upstream connection failed: %s", req_id, e)
        entry.update({"duration_ms": int((time.time() - t0) * 1000),
                      "upstream_status": -1,
                      "hints": ["connection to upstream failed; check network/"
                                "tunnel/provider host"],
                      "upstream_body": redact_text(str(e), 512)})
        diag_record(entry)
        return _diag_json({"error": {
            "message": f"Connection to upstream failed: {e} [{req_id}]",
            "type": "proxy_error"}}, 502, entry)
    except requests.exceptions.Timeout:
        log.error("req=%s upstream timeout: %s", req_id, url)
        entry.update({"duration_ms": int((time.time() - t0) * 1000),
                      "upstream_status": -2,
                      "hints": ["upstream timed out; large image payloads or a "
                                "slow provider can cause this"]})
        diag_record(entry)
        return _diag_json({"error": {"message": "Upstream request timed out "
                                               f"[{req_id}]",
                                     "type": "proxy_error"}}, 504, entry)
    except requests.exceptions.RequestException as e:
        log.error("req=%s upstream error: %s", req_id, e)
        entry.update({"duration_ms": int((time.time() - t0) * 1000),
                      "upstream_status": -3,
                      "upstream_body": redact_text(str(e), 512)})
        diag_record(entry)
        return _diag_json({"error": {"message": f"{e} [{req_id}]",
                                     "type": "proxy_error"}}, 502, entry)

if __name__ == "__main__":
    print(f"JanitorAI CORS bridge v{VERSION} + image intake on http://0.0.0.0:{PORT}", flush=True)
    for _k, _v in UPSTREAMS.items():
        print(f"  {_k}: {_v['base']}", flush=True)
    print(f"  image store: {IMAGE_DIR} (public host: {IMAGE_PUBLIC_HOST or 'unset — uploads return relative paths'})", flush=True)
    print("Point JanitorAI at http://SERVER:%d/v1" % PORT, flush=True)
    # NOTE: debug=False + use_reloader=False — debug reloader spawns a duplicate
    # process (that was the double `zen-cors-proxy.py` in ps output).
    app.run(host="0.0.0.0", port=PORT, debug=False, use_reloader=False,
            threaded=True)
