// Zen bridge client: discovery, health, capabilities, token, upload, route preview/test.

import { gmXhr, hasGM } from './gm.js';
import { get, patch, logDiag } from './settings.js';

export interface UploadResult { url: string; id: string; size: number; dedup?: boolean }
export interface RoutePreview {
  ok: boolean; slot: string | null; reason: string | null; upstream_suffix?: string | null;
  model?: string; key_fp?: string; warnings?: string[]; model_prefix_match?: any;
}

const HEALTH_TIMEOUT = 12000;

export function bridgeBase(): string { return get().bridge.base; }

export function setBridge(base: string, opts: { manual?: boolean; pinned?: boolean; source?: any } = {}): void {
  base = (base || '').trim().replace(/\/+$/, '');
  patch((s) => {
    s.bridge.base = base;
    s.bridge.manual = opts.manual ?? s.bridge.manual;
    s.bridge.pinned = opts.pinned ?? s.bridge.pinned;
    s.bridge.source = opts.source ?? s.bridge.source;
    if (base) s.bridge.learnedAt = Date.now();
  });
}

export function forgetBridge(): void {
  patch((s) => { s.bridge = { base: '', manual: false, pinned: false }; s.auth.token = ''; s.auth.storeOpen = false; s.caps = null; });
}

function parseJson(text: string): any { try { return JSON.parse(text); } catch { return null; } }

export async function health(base = bridgeBase()): Promise<{ ok: boolean; v: string; raw?: any }> {
  if (!base) return { ok: false, v: '' };
  try {
    const r = await gmXhr('GET', base + '/healthz', { timeout: HEALTH_TIMEOUT });
    const d = parseJson(r.text);
    return { ok: !!(r.ok && d && d.ok), v: (d && d.v) || '', raw: d };
  } catch (e) {
    logDiag('bridge', 'warn', 'health failed', String(e));
    return { ok: false, v: '' };
  }
}

export async function verifyAndLearn(base: string, source: 'sniff' | 'localStorage' | 'manual'): Promise<boolean> {
  const h = await health(base);
  if (!h.ok || !h.v) return false;
  setBridge(base, { manual: source === 'manual', pinned: true, source });
  patch((s) => { s.bridge.version = h.v; });
  logDiag('bridge', 'info', 'learned bridge ' + base + ' v' + h.v + ' via ' + source);
  await refreshCapabilities();
  await ensureToken();
  return true;
}

export async function refreshCapabilities(): Promise<any | null> {
  const base = bridgeBase();
  if (!base) return null;
  try {
    const r = await gmXhr('GET', base + '/capabilities', { timeout: HEALTH_TIMEOUT });
    const d = parseJson(r.text);
    if (!d || !d.ok) return null;
    patch((s) => {
      s.caps = d;
      const f = d.features || {};
      s.kinds = { image: f.images !== false, audio: !!f.audio, file: !!f.files };
    });
    return d;
  } catch { return null; }
}

export async function ensureToken(): Promise<boolean> {
  const s = get();
  if (s.auth.token || s.auth.storeOpen) return true;
  const base = bridgeBase();
  if (!base) return false;
  try {
    const r = await gmXhr('GET', base + '/img/token', { timeout: HEALTH_TIMEOUT });
    const d = parseJson(r.text);
    if (r.ok && d && d.auth === 'disabled') {
      patch((x) => { x.auth.token = ''; x.auth.storeOpen = true; });
      return true;
    }
    if (r.ok && d && d.token) {
      patch((x) => { x.auth.token = d.token; x.auth.storeOpen = false; });
      return true;
    }
    return false;
  } catch { return false; }
}

export async function autoBind(bearer: string): Promise<boolean> {
  if (!bearer || get().auth.token) return false;
  const base = bridgeBase();
  if (!base) return false;
  try {
    const r = await gmXhr('GET', base + '/img/token', {
      timeout: HEALTH_TIMEOUT,
      headers: { Authorization: /^bearer\s/i.test(bearer) ? bearer : 'Bearer ' + bearer },
    });
    const d = parseJson(r.text);
    if (r.ok && d && d.token) {
      patch((x) => { x.auth.token = d.token; x.auth.storeOpen = false; });
      return true;
    }
    if (r.ok && d && d.auth === 'disabled') {
      patch((x) => { x.auth.token = ''; x.auth.storeOpen = true; });
      return true;
    }
  } catch { /* bridge offline */ }
  return false;
}

function kindFor(mime: string, name: string): 'image' | 'audio' | 'file' {
  if (/^image\//i.test(mime)) return 'image';
  if (/^audio\//i.test(mime)) return 'audio';
  if (/\.(png|jpe?g|webp|gif)$/i.test(name)) return 'image';
  if (/\.(mp3|wav|ogg|opus|m4a|flac)$/i.test(name)) return 'audio';
  return 'file';
}

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(String(fr.result).split(',')[1] || '');
    fr.onerror = () => reject(new Error('file read failed'));
    fr.readAsDataURL(file);
  });
}

export async function upload(file: File): Promise<UploadResult> {
  const base = bridgeBase();
  if (!base) throw new Error('NO_BRIDGE');
  await ensureToken();
  const maxBytes = get().caps?.limits?.max_image_bytes || 12 * 1024 * 1024;
  if (file.size > maxBytes) throw new Error('TOO_BIG');
  const kind = kindFor(file.type, file.name);
  const b64 = await fileToBase64(file);
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  const token = get().auth.token;
  if (token) headers['X-Upload-Token'] = token;
  const r = await gmXhr('POST', base + '/img/upload', {
    timeout: 60000,
    headers,
    data: JSON.stringify({ name: file.name || (kind + '.bin'), data: b64, kind }),
  });
  const d = parseJson(r.text);
  if (r.status === 401) throw new Error('BAD_TOKEN');
  if (!r.ok || !d) throw new Error('HTTP ' + r.status);
  let url = d.url || d.path || '';
  if (!url) throw new Error('NO_URL');
  if (url.startsWith('/')) url = base + url;
  logDiag('bridge', 'info', 'uploaded ' + file.name + ' (' + file.size + 'B, ' + kind + ')');
  return { url, id: d.id || url.split('/').pop() || '', size: d.size ?? file.size, dedup: !!d.dedup };
}

export async function routePreview(opts: { path: string; model?: string; authorization?: string; method?: string; body?: any }): Promise<RoutePreview | null> {
  const base = bridgeBase();
  if (!base) return null;
  try {
    const r = await gmXhr('POST', base + '/route/preview', {
      timeout: 15000,
      headers: { 'Content-Type': 'application/json' },
      data: JSON.stringify({
        path: opts.path || '/v1/chat/completions',
        method: opts.method || 'POST',
        model: opts.model || '',
        authorization: opts.authorization || '',
        body: opts.body,
      }),
    });
    const d = parseJson(r.text);
    if (!r.ok || !d) return null;
    return d as RoutePreview;
  } catch (e) {
    logDiag('bridge', 'warn', 'route preview failed', String(e));
    return null;
  }
}

export async function testChat(opts: { path: string; key: string; model: string }): Promise<{ status: number; ok: boolean; text: string; headers: Record<string, string> } | null> {
  const base = bridgeBase();
  if (!base) return null;
  const path = String(opts.path || '/v1').trim();
  const url = base.replace(/\/+$/, '') + (path.startsWith('/') ? path : '/' + path);
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  if (opts.key) headers['Authorization'] = /^bearer\s/i.test(opts.key) ? opts.key : 'Bearer ' + opts.key;
  const body = JSON.stringify({
    model: opts.model || '',
    messages: [{ role: 'user', content: 'zen route check' }],
    stream: false,
    max_tokens: 1,
  });
  try {
    const r = await gmXhr('POST', url, { timeout: 45000, headers, data: body });
    logDiag('bridge', 'info', 'route test status ' + r.status, { slot: r.headers['x-zen-slot'], reason: r.headers['x-zen-route-reason'] });
    return { status: r.status, ok: r.ok, text: r.text, headers: r.headers };
  } catch (e) {
    logDiag('bridge', 'warn', 'route test failed', String(e));
    return null;
  }
}

export async function assistantChat(opts: { path: string; model: string; key: string; messages: any[] }): Promise<string | null> {
  const base = bridgeBase();
  if (!base) return null;
  let path = String(opts.path || '/v1').trim();
  if (!path.startsWith('/')) path = '/' + path;
  path = path.replace(/\/+$/, '');
  if (!/\/chat\/completions$/.test(path)) path += '/chat/completions';
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  if (opts.key) headers['Authorization'] = /^bearer\s/i.test(opts.key) ? opts.key : 'Bearer ' + opts.key;
  const body = JSON.stringify({ model: opts.model || '', messages: opts.messages, stream: false });
  try {
    const r = await gmXhr('POST', base.replace(/\/+$/, '') + path, { timeout: 120000, headers, data: body });
    const d = parseJson(r.text);
    const content = d?.choices?.[0]?.message?.content;
    let text = '';
    if (typeof content === 'string') text = content;
    else if (Array.isArray(content)) text = content.map((part: any) => typeof part?.text === 'string' ? part.text : '').join('');
    if (!r.ok || !text.trim()) {
      logDiag('bridge', 'warn', 'assistant call failed', { status: r.status, slot: r.headers['x-zen-slot'] });
      return null;
    }
    return text;
  } catch (e) {
    logDiag('bridge', 'warn', 'assistant call failed', String(e));
    return null;
  }
}

export async function probeLocalStorage(): Promise<boolean> {
  if (get().bridge.base || get().bridge.pinned) return false;
  const re = /https?:\/\/[^\s"'<>]+/g;
  const seen = new Set<string>();
  for (let i = 0; i < localStorage.length && seen.size < 24; i++) {
    const k = localStorage.key(i) || '';
    if (!/bridge|proxy|zen|api|url|endpoint/i.test(k)) continue;
    const v = localStorage.getItem(k) || '';
    for (const m of v.match(re) || []) {
      const origin = m.split('/').slice(0, 3).join('/');
      if (seen.has(origin)) continue;
      seen.add(origin);
      if (/(^|\.)janitorai\.com$/.test(new URL(origin).hostname)) continue;
      if (await verifyAndLearn(origin, 'localStorage')) return true;
    }
  }
  return false;
}

export { hasGM };
