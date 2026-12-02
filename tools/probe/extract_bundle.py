#!/usr/bin/env python3
"""Extract JanitorAI DOM/API metadata from the public frontend bundle.

No authentication, no chat content: fetches the public homepage with a browser UA,
follows the hashed chunk graph on the public asset CDN, and writes derived maps
(class families, stable hooks, locale strings, API hosts).

Usage: .venv/bin/python tools/probe/extract_bundle.py --out docs/jai/generated
"""
import argparse
import json
import re
import pathlib
import sys
import urllib.request
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor

UA = "Mozilla/5.0 (X11; Linux x86_64; rv:161.0) Gecko/20100101 Firefox/161.0"
BASE = "https://frontend-production-assets.b-cdn.net/"


def fetch(url, timeout=30):
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "*/*"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read()


def chunks_from_html(html):
    urls = set(re.findall(r'https://frontend-production-assets\.b-cdn\.net/[^"\'\s<>]+', html))
    return {u for u in urls if u.endswith((".js", ".css", ".json"))}


def crawl(seed_urls, max_files=900):
    """Follow the Vite chunk graph (absolute CDN URLs are listed in __vite__mapDeps)."""
    pat = re.compile(r'https://frontend-production-assets\.b-cdn\.net/[A-Za-z0-9@._%/-]+\.(?:js|css|json)')
    rel = re.compile(r'"\.?/?([A-Za-z0-9@._-]+\.(?:js|css))"')
    seen, queue, tried = {}, list(seed_urls), set()
    while queue and len(seen) < max_files:
        batch = []
        while queue and len(batch) < 16 and len(seen) + len(batch) < max_files:
            u = queue.pop(0).split("?")[0]
            if u in seen or u in tried:
                continue
            tried.add(u)
            batch.append(u)
        if not batch:
            continue
        with ThreadPoolExecutor(max_workers=12) as pool:
            results = list(zip(batch, pool.map(lambda u: _safe_fetch(u), batch)))
        for url, body in results:
            if not body:
                continue
            seen[url] = body
            text = body.decode("utf-8", "ignore") if url.endswith((".js", ".css", ".json")) else ""
            for m in pat.finditer(text):
                u = m.group(0)
                if u not in seen and u not in tried:
                    queue.append(u)
            if url.endswith(".js"):
                for m in rel.finditer(text):
                    u = BASE + m.group(1)
                    if u not in seen and u not in tried:
                        queue.append(u)
        print(f"  fetched {len(seen)} files…", flush=True)
    return seen


def _safe_fetch(url):
    try:
        return fetch(url, timeout=15)
    except Exception as e:
        print("skip", url.rsplit("/", 1)[-1], e, file=sys.stderr, flush=True)
        return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="docs/jai/generated")
    ap.add_argument("--html", help="use a saved homepage HTML instead of fetching")
    ap.add_argument("--max-files", type=int, default=700)
    args = ap.parse_args()
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    html = pathlib.Path(args.html).read_text(errors="ignore") if args.html else fetch("https://janitorai.com/").decode("utf-8", "ignore")
    seeds = chunks_from_html(html)
    print(f"seeds: {len(seeds)}")
    files = crawl(seeds, args.max_files)
    print(f"downloaded: {len(files)} files, {sum(len(b) for b in files.values())/1e6:.1f} MB")

    families = defaultdict(set)
    selectors = {}
    for url, body in files.items():
        if not url.endswith(".css"):
            continue
        text = body.decode("utf-8", "ignore")
        for m in re.finditer(r'\.(_([A-Za-z0-9]+)_([a-z0-9]{4,6})(?:_([0-9]+))?)', text):
            families[m.group(3)].add(m.group(1))
    js_text = "\n".join(b.decode("utf-8", "ignore") for u, b in files.items() if u.endswith(".js"))
    for name, pat in {
        "chat_composer": r'data-chat-composer',
        "chat_header": r'data-chat-header',
        "chat_textarea": r'_chatTextarea_',
        "proxy_url_input": r'proxy-url',
        "proxy_model_input": r'proxy-model',
        "proxy_key_input": r'proxy-key',
    }.items():
        selectors[name] = bool(re.search(pat, js_text))
    locale = {}
    for url, body in files.items():
        if ("/locales/" in url or "locales_" in url) and url.endswith("_bundle.json"):
            try:
                data = json.loads(body)
            except Exception:
                continue
            def walk(o, path=""):
                if isinstance(o, dict):
                    for k, v in o.items():
                        yield from walk(v, path + "." + k if path else k)
                else:
                    yield path, o
            for k, v in walk(data):
                if isinstance(v, str) and re.search(r"proxy|composer|thinking|placeholder", k, re.I):
                    locale[k] = v
    hosts = sorted(set(re.findall(r'https://(?:janitorai\.com/[a-z0-9_-]+|[a-z0-9.-]*jani[a-z0-9.-]*|[a-z0-9.-]*supabase\.co)', js_text)))[:40]
    (out / "class-families.json").write_text(json.dumps({k: sorted(v) for k, v in sorted(families.items())}, indent=1))
    (out / "selectors-detected.json").write_text(json.dumps(selectors, indent=2))
    (out / "ui-strings-extracted.json").write_text(json.dumps(locale, indent=2, ensure_ascii=False))
    (out / "api-hosts.json").write_text(json.dumps(hosts, indent=2))
    meta = {
        "generated_at": __import__("datetime").datetime.now(__import__("datetime").timezone.utc).isoformat(),
        "files": len(files),
        "seed_count": len(seeds),
        "namespace": "https://frontend-production-assets.b-cdn.net",
        "note": "derived from public assets; no authentication, no content, no credentials",
    }
    (out / "extract-meta.json").write_text(json.dumps(meta, indent=2))
    print("wrote", out)


if __name__ == "__main__":
    main()
