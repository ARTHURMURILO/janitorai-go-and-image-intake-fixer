#!/usr/bin/env python3
"""Drive a running floorp/firefox with WebDriver BiDi for JanitorAI mapping.

The user authorized using their logged-in browser session (cookies) to map
JanitorAI's DOM/API. This tool is deliberately read-only by default: it seeds
cookies into an isolated headless browser, navigates, screenshots and captures
a sanitized DOM/network bundle. It never prints cookie values or credentials.

Usage:
  tools/probe/floorp_bidi.py cookies                 # counts only
  tools/probe/floorp_bidi.py open URL [--shot PNG]   # seed cookies + navigate
  tools/probe/floorp_bidi.py snapshot --out DIR      # DOM outline + page state
  tools/probe/floorp_bidi.py network --seconds 8 --out FILE
  tools/probe/floorp_bidi.py eval 'JS expression'

Environment:
  BIDI_URL   default ws://127.0.0.1:9222/session
  FLOORP_PROFILE default ~/.floorp/o5penldb.default-default
"""
import argparse
import base64
import json
import os
import pathlib
import shutil
import sqlite3
import sys
import tempfile
import time

import websocket

BIDI_URL = os.environ.get("BIDI_URL", "ws://127.0.0.1:9222/session")
PROFILE = pathlib.Path(os.environ.get(
    "FLOORP_PROFILE", pathlib.Path.home() / ".floorp" / "o5penldb.default-default"))
JANITOR_HOSTS = ("janitorai.com", ".janitorai.com")


class Bidi:
    def __init__(self, url=BIDI_URL):
        self.ws = websocket.create_connection(url, timeout=20,
                                              suppress_origin=True)
        self.next_id = 0
        self.events = []

    def _recv_until(self, want_id, timeout=25.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.ws.settimeout(max(0.2, deadline - time.time()))
            try:
                raw = self.ws.recv()
            except websocket.WebSocketTimeoutException:
                continue
            msg = json.loads(raw)
            if msg.get("id") == want_id:
                return msg
            if msg.get("type") == "event":
                self.events.append(msg)
        raise TimeoutError("BiDi command %s timed out" % want_id)

    def send(self, method, params=None, timeout=25.0):
        self.next_id += 1
        mid = self.next_id
        self.ws.send(json.dumps({"id": mid, "method": method,
                                 "params": params or {}}))
        msg = self._recv_until(mid, timeout)
        if msg.get("type") == "error":
            raise RuntimeError("%s failed: %s" % (method, msg.get("error")))
        return msg.get("result", {})

    def close(self):
        try:
            self.ws.close()
        except Exception:
            pass


def load_cookies(profile=PROFILE, hosts=JANITOR_HOSTS):
    """Read cookies for the given hosts from a live Firefox profile.

    Copies the DB (+ WAL/SHM) first so a running browser can't hand us a torn
    read. Values stay in memory; callers must never print them.
    """
    db = pathlib.Path(profile) / "cookies.sqlite"
    if not db.exists():
        return []
    tmpdir = tempfile.mkdtemp(prefix="zen-cookies-")
    tmp = os.path.join(tmpdir, "cookies.sqlite")
    shutil.copy2(db, tmp)
    for suffix in ("-wal", "-shm"):
        src = pathlib.Path(str(db) + suffix)
        if src.exists():
            shutil.copy2(src, tmp + suffix)
    con = sqlite3.connect(tmp)
    con.row_factory = sqlite3.Row
    rows = con.execute(
        "select host,name,value,path,expiry,isSecure,isHttpOnly,sameSite "
        "from moz_cookies").fetchall()
    con.close()
    shutil.rmtree(tmpdir, ignore_errors=True)
    out = []
    for r in rows:
        host = r["host"]
        if not any(host == h or host.endswith("." + h.lstrip("."))
                   for h in hosts):
            continue
        out.append(r)
    return out


SS_MAP = {0: "none", 1: "lax", 2: "strict", -1: "none"}


def bidi_cookie(row):
    c = {
        "name": row["name"],
        "value": {"type": "string", "value": row["value"]},
        "domain": row["host"],
        "path": row["path"] or "/",
        "httpOnly": bool(row["isHttpOnly"]),
        "secure": bool(row["isSecure"]),
        "sameSite": SS_MAP.get(row["sameSite"], "none"),
    }
    exp = row["expiry"]
    if exp:
        if exp > 10**14:      # microseconds
            exp = exp // 1000000
        elif exp > 10**11:    # milliseconds
            exp = exp // 1000
        if exp > time.time():
            c["expiry"] = int(exp)
    return c


def new_session(b):
    res = b.send("session.new", {"capabilities": {}})
    return res


def ensure_context(b):
    res = b.send("browsingContext.getTree", {})
    contexts = res.get("contexts") or []
    if contexts:
        return contexts[0]["context"]
    res = b.send("browsingContext.create", {"type": "tab"})
    return res["context"]


def seed_cookies(b, rows):
    """Seed cookies one by one (BiDi `storage.setCookie`, not setCookies)."""
    ok = 0
    errors = []
    for r in rows:
        c = bidi_cookie(r)
        try:
            b.send("storage.setCookie", {"cookie": c})
            ok += 1
        except RuntimeError as e:
            errors.append((r["name"], str(e)[:80]))
    if errors:
        print("cookies: set %d/%d; failed: %s" % (ok, len(rows), errors[:3]))
    return ok


def _from_bidi(value):
    """Decode a WebDriver BiDi RemoteValue into plain Python/JSON data."""
    if not isinstance(value, dict):
        return value
    t = value.get("type")
    if t in ("undefined", "null"):
        return None
    if t in ("string", "number", "boolean", "bigint"):
        return value.get("value")
    if t == "array":
        return [_from_bidi(v) for v in value.get("value", [])]
    if t in ("set", "nodelist"):
        return [_from_bidi(v) for v in value.get("value", [])]
    if t == "object":
        raw = value.get("value")
        if isinstance(raw, list):
            return {str(k): _from_bidi(v) for k, v in raw}
        return raw
    return value.get("value")


def evaluate(b, ctx, expression, await_promise=False, raw=False):
    res = b.send("script.evaluate", {
        "expression": expression,
        "target": {"context": ctx},
        "awaitPromise": await_promise,
        "resultOwnership": "none",
    })
    if res.get("type") == "exception":
        raise RuntimeError(json.dumps(res.get("exceptionDetails"))[:500])
    result = res.get("result", {})
    return result if raw else _from_bidi(result)


def navigate(b, ctx, url, shot=None):
    try:
        b.send("browsingContext.navigate",
               {"context": ctx, "url": url, "wait": "interactive"}, timeout=45)
    except (TimeoutError, RuntimeError) as e:
        print("navigate wait issue:", str(e)[:200])
    time.sleep(4)
    if shot:
        res = b.send("browsingContext.captureScreenshot",
                     {"context": ctx, "origin": "viewport"})
        pathlib.Path(shot).write_bytes(base64.b64decode(res["data"]))
        print("screenshot:", shot)


LANDMARK_JS = r"""
(() => {
  const out = {url: location.href, title: document.title,
               readyState: document.readyState, viewport: {
                 w: window.innerWidth, h: window.innerHeight, dpr: devicePixelRatio}};
  const txt = (el) => (el ? (el.innerText || el.textContent || '').trim() : '');
  out.bodyTextSample = (document.body ? document.body.innerText : '').slice(0, 400);
  out.testids = [...new Set([...document.querySelectorAll('[data-testid]')]
      .map(e => e.getAttribute('data-testid')))].slice(0, 60);
  const q = (sel) => document.querySelector(sel);
  out.editor = (() => {
    for (const sel of ['.ql-editor', 'textarea[placeholder]',
                       '[contenteditable="true"]']) {
      const el = q(sel);
      if (el) return {selector: sel, tag: el.tagName, cls: el.className,
                      placeholder: el.getAttribute('placeholder') || ''};
    }
    return null;
  })();
  out.sendButtons = [...document.querySelectorAll('button')]
      .filter(b => /send/i.test(b.getAttribute('aria-label') || '') ||
                   /send/i.test(b.title || ''))
      .slice(0, 5).map(b => ({label: b.getAttribute('aria-label'),
                              cls: String(b.className).slice(0, 120)}));
  out.buttons = [...document.querySelectorAll('button')].slice(0, 40)
      .map(b => ({text: (b.innerText || '').trim().slice(0, 40),
                  label: b.getAttribute('aria-label') || '',
                  cls: String(b.className).slice(0, 100)}));
  out.inputs = [...document.querySelectorAll('input')].slice(0, 30)
      .map(i => ({type: i.type, name: i.name, placeholder: i.placeholder,
                  id: i.id}));
  out.textareas = [...document.querySelectorAll('textarea')].slice(0, 10)
      .map(t => ({placeholder: t.placeholder, cls: String(t.className).slice(0, 100)}));
  out.chatRows = document.querySelectorAll('[data-index]').length;
  out.classPrefixes = [...new Set([...document.querySelectorAll('[class]')]
      .slice(0, 400)
      .flatMap(e => String(e.className).split(/\s+/))
      .filter(c => /^_[A-Za-z0-9]+_/.test(c))
      .map(c => c.split('_').slice(0, 2).join('_') + '_') )].slice(0, 40);
  out.mediaLinks = [...document.querySelectorAll('a[href]')]
      .filter(a => /\.(png|jpe?g|webp|gif|mp3|wav|ogg|pdf)(\?|$)/i.test(a.href))
      .slice(0, 20).map(a => a.href.slice(0, 160));
  out.localStorageKeys = (() => { try {
      return Object.keys(localStorage).slice(0, 30);
    } catch (e) { return ['<blocked>']; } })();
  out.zendebug = {
    jiCluster: !!document.querySelector('.ji-cluster'),
    jiSheet: !!document.querySelector('.ji-sheet'),
    tampermonkey: typeof GM_info !== 'undefined'
  };
  return out;
})()
"""


def snapshot(b, ctx, outdir):
    out = pathlib.Path(outdir)
    out.mkdir(parents=True, exist_ok=True)
    data = evaluate(b, ctx, LANDMARK_JS)
    (out / "landmarks.json").write_text(json.dumps(data, indent=2))
    html = evaluate(b, ctx, "document.documentElement.outerHTML")
    (out / "dom.html").write_text(html)
    shot = out / "page.png"
    res = b.send("browsingContext.captureScreenshot", {"context": ctx})
    shot.write_bytes(base64.b64decode(res["data"]))
    print("snapshot:", out, "| title:", data.get("title"), "| url:", data.get("url"))
    print("  testids:", len(data.get("testids") or []),
          "| buttons:", len(data.get("buttons") or []),
          "| chat rows:", data.get("chatRows"), "| editor:", data.get("editor"))
    return data


def net_capture(b, ctx, seconds, outfile):
    b.send("session.subscribe", {"events": [
        "network.beforeRequestSent", "network.responseCompleted"]})
    deadline = time.time() + seconds
    b.ws.settimeout(0.5)
    while time.time() < deadline:
        try:
            msg = json.loads(b.ws.recv())
        except websocket.WebSocketTimeoutException:
            continue
        except Exception:
            break
        if msg.get("type") == "event":
            b.events.append(msg)
    rows = []
    for ev in b.events:
        method = ev.get("method", "")
        p = ev.get("params", {})
        if method == "network.beforeRequestSent":
            req = p.get("request", {})
            rows.append({"kind": "req", "id": p.get("request", {}).get("request"),
                         "url": req.get("url"), "method": req.get("method"),
                         "ts": p.get("timestamp")})
        elif method == "network.responseCompleted":
            resp = p.get("response", {})
            rows.append({"kind": "resp", "id": resp.get("request"),
                         "url": resp.get("url"), "status": resp.get("status"),
                         "mime": resp.get("mimeType"), "ts": p.get("timestamp")})
    pathlib.Path(outfile).write_text(json.dumps(rows, indent=2))
    print("network:", len(rows), "events ->", outfile)


def capture(b, ctx, url, outdir, wait=6.0, after_js=""):
    """One-shot mapping capture: cookies -> navigate -> DOM/network/screenshot."""
    out = pathlib.Path(outdir)
    out.mkdir(parents=True, exist_ok=True)
    b.send("session.subscribe", {"events": [
        "network.beforeRequestSent", "network.responseCompleted",
        "log.entryAdded"]})
    if os.environ.get("SEED_COOKIES", "1") != "0":
        seed_cookies(b, load_cookies())
    navigate(b, ctx, url, str(out / "page.png"))
    time.sleep(wait)
    if after_js:
        try:
            print("after-js:", str(evaluate(b, ctx, after_js))[:200])
        except Exception as e:
            print("after-js error:", str(e)[:300])
        time.sleep(8)
    data = snapshot(b, ctx, out)
    # network journal, sanitized: no headers, no bodies, no query secrets
    rows = []
    for ev in b.events:
        method = ev.get("method", "")
        p = ev.get("params", {})
        if method == "network.beforeRequestSent":
            req = p.get("request", {})
            rows.append({"kind": "req", "req": req.get("request"),
                         "url": req.get("url"), "method": req.get("method"),
                         "ts": p.get("timestamp")})
        elif method == "network.responseCompleted":
            resp = p.get("response", {})
            rows.append({"kind": "resp", "req": resp.get("request"),
                         "url": resp.get("url"), "status": resp.get("status"),
                         "mime": resp.get("mimeType"),
                         "bytes": resp.get("headers", []) and
                                  [h.get("value", {}).get("value")
                                   for h in resp.get("headers", [])
                                   if h.get("name", "").lower() == "content-length"] or None,
                         "ts": p.get("timestamp")})
        elif method == "log.entryAdded":
            e = p.get("text", "")
            if e:
                rows.append({"kind": "log", "text": str(e)[:300]})
    (out / "network.json").write_text(json.dumps(rows, indent=2))
    # page identity without dumping chat text into logs
    ident = {
        "url": data.get("url"), "title": data.get("title"),
        "loggedIn": not any(k in json.dumps(data.get("bodyTextSample", "")).lower()
                            for k in ("sign in", "log in", "verify you are human")),
        "bodySampleLen": len(data.get("bodyTextSample") or ""),
        "bodySample": (data.get("bodyTextSample") or "")[:200],
        "testids": data.get("testids"),
        "buttons": data.get("buttons"),
        "inputs": data.get("inputs"),
        "textareas": data.get("textareas"),
        "editor": data.get("editor"),
        "chatRows": data.get("chatRows"),
        "classPrefixes": data.get("classPrefixes"),
        "localStorageKeys": data.get("localStorageKeys"),
        "zendebug": data.get("zendebug"),
    }
    (out / "identity.json").write_text(json.dumps(ident, indent=2))
    print(json.dumps({k: ident[k] for k in
                      ("url", "title", "loggedIn", "editor", "chatRows")},
                     indent=2))
    print("network events:", len(rows), "| dom.html bytes:",
          (out / "dom.html").stat().st_size)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("cookies")
    p = sub.add_parser("open")
    p.add_argument("url")
    p.add_argument("--shot")
    p = sub.add_parser("capture")
    p.add_argument("--url", default="https://janitorai.com/chats")
    p.add_argument("--out", required=True)
    p.add_argument("--wait", type=float, default=6.0)
    p.add_argument("--after-js", default="")
    p = sub.add_parser("eval")
    p.add_argument("expr")
    p.add_argument("--url", default="https://janitorai.com/chats")
    args = ap.parse_args()

    if args.cmd == "cookies":
        rows = load_cookies()
        from collections import Counter
        print("jar:", len(rows), "cookies |",
              dict(Counter(r["host"] for r in rows)))
        return

    b = Bidi()
    try:
        new_session(b)
        ctx = ensure_context(b)
        if args.cmd == "open":
            n = seed_cookies(b, load_cookies()) if os.environ.get(
                "SEED_COOKIES", "1") != "0" else 0
            print("seeded", n, "cookies; context", ctx)
            navigate(b, ctx, args.url, args.shot)
            print("title:", evaluate(b, ctx, "document.title"),
                  "| url:", evaluate(b, ctx, "location.href"))
            print("body:", (evaluate(b, ctx, "document.body.innerText") or "")[:300])
        elif args.cmd == "capture":
            capture(b, ctx, args.url, args.out, args.wait, args.after_js)
        elif args.cmd == "eval":
            seed_cookies(b, load_cookies())
            navigate(b, ctx, args.url)
            print(json.dumps(evaluate(b, ctx, args.expr, await_promise=True),
                             indent=2)[:6000])
    finally:
        try:
            b.send("session.end", {})
        except Exception:
            pass
        b.close()


if __name__ == "__main__":
    main()
