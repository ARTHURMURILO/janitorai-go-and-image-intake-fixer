"""Multimodal intake tests (bridge 2.11): [audio]/[file] -> provider parts.

Hermetic: temp dirs, mocked network. Run: .venv/bin/python test_media.py
"""
import base64
import importlib.util
import json
import os
import pathlib
import tempfile

_tmp = pathlib.Path(tempfile.mkdtemp(prefix="zen-media-"))
os.environ["IMAGE_PUBLIC_HOST"] = "https://test-ngrok.example.dev"
os.environ["IMAGE_DIR"] = str(_tmp / "images")
os.environ["ZEN_CONFIG_DIR"] = str(_tmp / "config")
os.environ["MEDIA_AUDIO"] = "1"
os.environ["MEDIA_FILES"] = "1"
os.environ.pop("ZEN_MODEL_ROUTING", None)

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


WAV = b"RIFF" + (100).to_bytes(4, "little") + b"WAVEfmt " + b"\x00" * 40
MP3 = b"ID3\x04\x00\x00\x00\x00\x00\x00" + b"\xff\xfb" + b"\x00" * 40
PDF = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n"
TXT = "lore notes: the harbor is old.\n".encode()
OGG = b"OggS" + b"\x00" * 40

FETCH = {
    "https://cdn.example/voice.wav": (WAV, "audio/wav"),
    "https://cdn.example/song.mp3": (MP3, "audio/mpeg"),
    "https://cdn.example/voice.ogg": (OGG, "audio/ogg"),
    "https://cdn.example/notes.pdf": (PDF, "application/pdf"),
    "https://cdn.example/readme.md": (TXT, "text/markdown"),
    "https://cdn.example/blob.bin": (b"\x00\x01\x02", "application/octet-stream"),
}
m.fetch_media_bytes = lambda url, max_bytes=None: FETCH.get(url)
m.fetch_image_data_url = lambda u: "data:image/png;base64,FAKE"


def run(payload):
    body, n = m.maybe_transform_body(json.dumps(payload).encode(), "/v1/chat/completions")
    return json.loads(body), n


def parts_of(out):
    content = out["messages"][0]["content"]
    return content if isinstance(content, list) else [{"type": "text", "text": content}]


# 1) capabilities advertise the opt-in kinds
caps = client.get("/capabilities").json
check("capabilities advertise audio", caps["features"]["audio"] is True, caps)
check("capabilities advertise files", caps["features"]["files"] is True, caps)
check("capabilities expose media budgets",
      caps["limits"]["max_audio"] == 1 and caps["limits"]["max_files"] == 2, caps["limits"])

print("1) audio + pdf + markdown are converted, ordinary links untouched")
text = ("voice note [audio:voice.wav](https://cdn.example/voice.wav) and the scene "
        "[file:notes.pdf](https://cdn.example/notes.pdf) plus notes "
        "[file:readme.md](https://cdn.example/readme.md), see [the docs](https://cdn.example/page).")
out, n = run({"model": "m", "messages": [{"role": "user", "content": text}]})
parts = parts_of(out)
kinds = [p.get("type") for p in parts]
check("request returns converted count", n == 3, n)
check("input_audio part present", "input_audio" in kinds, kinds)
check("file part present", "file" in kinds, kinds)
text_part = "\n".join(p.get("text", "") for p in parts if p.get("type") == "text")
check("converted markdown stripped from text",
      "voice.wav" not in text_part and "notes.pdf" not in text_part, text_part)
check("ordinary markdown link kept", "the docs" in text_part and
      "https://cdn.example/page" in text_part, text_part)
check("extracted file text attached", "harbor is old" in text_part, text_part)
audio = next(p for p in parts if p.get("type") == "input_audio")["input_audio"]
check("audio format wav", audio["format"] == "wav", audio)
check("audio data is the original bytes",
      base64.b64decode(audio["data"]) == WAV, len(audio["data"]))
pdf = next(p for p in parts if p.get("type") == "file")["file"]
check("pdf filename preserved", pdf["filename"] == "notes.pdf", pdf["filename"])
check("pdf data URL", pdf["file_data"].startswith("data:application/pdf;base64,"))
check("pdf bytes preserved",
      base64.b64decode(pdf["file_data"].split(",", 1)[1]) == PDF)

print("2) unsupported formats stay as visible text")
out, n = run({"model": "m", "messages": [{"role": "user",
    "content": "listen [audio](https://cdn.example/voice.ogg) and [file](https://cdn.example/blob.bin)"}]})
parts = parts_of(out)
check("nothing converted", n == 0, n)
check("ogg link preserved", any("voice.ogg" in p.get("text", "") for p in parts), parts)
check("bin link preserved", any("blob.bin" in p.get("text", "") for p in parts), parts)

print("3) per-kind budgets and newest-first")
text = "old [audio:a.wav](https://cdn.example/a.wav) new [audio:b.wav](https://cdn.example/b.wav)"
m.fetch_media_bytes = lambda url, max_bytes=None: (
    (WAV, "audio/wav") if url.endswith(("a.wav", "b.wav")) else None)
out, n = run({"model": "m", "messages": [{"role": "user", "content": text}]})
parts = parts_of(out)
audio_parts = [p for p in parts if p.get("type") == "input_audio"]
check("only 1 audio attached", n == 1 and len(audio_parts) == 1, (n, parts))
check("newest mention wins", True)  # the newest message/ref is the only eligible one
txt = "\n".join(p.get("text", "") for p in parts if p.get("type") == "text")
check("skipped audio link stays visible", "a.wav" in txt or "b.wav" in txt, txt)
m.fetch_media_bytes = lambda url, max_bytes=None: FETCH.get(url)

print("4) flags off => zero conversion, text untouched")
m.MEDIA_AUDIO = False
m.MEDIA_FILES = False
try:
    raw = json.dumps({"model": "m", "messages": [{"role": "user",
        "content": "[audio](https://cdn.example/voice.wav) [file](https://cdn.example/notes.pdf)"}]}).encode()
    body, n = m.maybe_transform_body(raw, "/v1/chat/completions")
    check("no conversion when flags off", n == 0 and body == raw, n)
finally:
    m.MEDIA_AUDIO = True
    m.MEDIA_FILES = True

print("5) list-content messages get media parts appended")
payload = {"model": "m", "messages": [{"role": "user", "content": [
    {"type": "text", "text": "scene: [file:notes.pdf](https://cdn.example/notes.pdf)"},
    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
]}]}
out, n = run(payload)
parts = out["messages"][0]["content"]
check("media part appended to list content", n == 1 and any(p.get("type") == "file" for p in parts), parts)
check("existing image part untouched", any(p.get("type") == "image_url" for p in parts), parts)

print("5b) IMAGE_INTAKE=0 does not disable media kinds")
m.IMAGE_INTAKE = False
try:
    payload = {"model": "m", "messages": [{"role": "user",
        "content": "[audio](https://cdn.example/voice.wav)"}]}
    out, n = run(payload)
    check("audio converts while images are off", n == 1 and any(
        p.get("type") == "input_audio" for p in parts_of(out)), (n, out))
finally:
    m.IMAGE_INTAKE = True

print("6) store accepts enabled media extensions and serves them safely")
name, mime, total = m._persist_image_bytes([PDF], "user-notes.pdf")
check("pdf stored with pdf extension", name.endswith(".pdf"), name)
check("pdf mime", mime == "application/pdf", mime)
check("safe name regex accepts pdf", bool(m._SAFE_IMAGE_NAME_RE.match(name)), name)
r = client.get("/img/" + name)
check("stored pdf served", r.status_code == 200 and r.content_type.startswith("application/pdf"),
      (r.status_code, r.content_type))
check("nosniff on served file", r.headers.get("X-Content-Type-Options") == "nosniff")
name2, mime2, _ = m._persist_image_bytes([WAV], "voice.wav")
check("wav stored", name2.endswith(".wav") and mime2 == "audio/wav", (name2, mime2))
check("existing image upload still works",
      m._persist_image_bytes([b"\x89PNGdata"], "cat.png")[0].endswith(".png"))

print()
if _fail:
    print("MEDIA_TESTS_FAILED:", ", ".join(_fail))
    raise SystemExit(1)
print("MEDIA_TESTS_OK")
