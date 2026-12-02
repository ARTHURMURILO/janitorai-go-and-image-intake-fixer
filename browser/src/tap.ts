// MAIN-world transport tap. Observes the page's own fetch/XHR/route changes and
// emits nonce-signed CustomEvents. Read-only: never rewrites requests, never
// returns a different response, never stores credentials.

import { logDiag } from './settings.js';

let generation = 0;
let nonce = '';

export function tapNonce(): string { return nonce; }

export function installTap(bridgeBase: string): void {
  if (!document.documentElement) return;
  generation += 1;
  nonce = randomHex(16);
  const src = document.createElement('script');
  src.textContent = `(${pageTap.toString()})(${JSON.stringify(nonce)}, ${generation}, ${JSON.stringify(bridgeBase || '')});`;
  (document.head || document.documentElement).appendChild(src);
  src.remove();
  logDiag('tap', 'info', 'installed generation ' + generation);
}

function randomHex(n: number): string {
  try {
    const a = new Uint8Array(n);
    crypto.getRandomValues(a);
    return Array.from(a, (b) => b.toString(16).padStart(2, '0')).join('');
  } catch { return String(Date.now()) + Math.random().toString(16).slice(2); }
}

// --- everything below runs in the PAGE world -------------------------------
function pageTap(NONCE: string, GEN: number, BRIDGE: string): void {
  const w = window as any;
  if (w.__zenGen === GEN) return;
  w.__zenGen = GEN;
  if (w.__zenTapVersion === 2 && typeof w.fetch === 'function') return;
  w.__zenTapVersion = 2;
  const EVT = 'zk:bridge-url';
  const AUTH = 'zk:auth';
  const ROUTE = 'zk:route';
  const FAIL = 'zk:proxy-fail';
  const NET = 'zk:net';
  const PROXY_RE = /\/(v1(?:\/|$)|chat\/completions|hemmingway|zen)/i;
  const emit = (name: string, detail: any) => {
    try { window.dispatchEvent(new CustomEvent(name, { detail: Object.assign({ nonce: NONCE }, detail) })); } catch { /* page blocked */ }
  };
  const pageish = (url: URL): boolean => {
    try {
      if (url.origin === location.origin) return true;
      if (/(^|\.)janitorai\.com$/.test(url.hostname)) return true;
      if (/(^|\.)supabase\.co$/.test(url.hostname)) return true;
      if (/(^|\.)jani\.com$/.test(url.hostname)) return true;
      if (url.hostname === 'frontend-production-assets.b-cdn.net') return true;
      if (url.hostname.endsWith('janitorai.com')) return true;
    } catch { return true; }
    return false;
  };
  const consider = (raw: string, method: string) => {
    try {
      const u = new URL(raw, location.href);
      if (pageish(u)) return;
      if (String(method || '').toUpperCase() === 'GET') return;
      if (!PROXY_RE.test(u.pathname)) return;
      emit(EVT, { url: u.origin });
    } catch { /* not a URL */ }
  };
  const emitAuth = (value: string) => { if (value) emit(AUTH, { key: String(value) }); };
  const grabAuth = (headers: any) => {
    try {
      if (!headers) return;
      if (typeof Headers !== 'undefined' && headers instanceof Headers) {
        const v = headers.get('authorization'); if (v) emitAuth(v);
      } else if (Array.isArray(headers)) {
        for (const p of headers) if (p && String(p[0]).toLowerCase() === 'authorization') emitAuth(String(p[1]));
      } else if (typeof headers === 'object') {
        for (const k of Object.keys(headers)) if (k.toLowerCase() === 'authorization') emitAuth(String(headers[k]));
      }
    } catch { /* unreadable headers */ }
  };
  const net = (url: string, method: string, status: number, headers: any, ms: number) => {
    try {
      const u = new URL(url, location.href);
      if (pageish(u) || !PROXY_RE.test(u.pathname)) return;
      const get = (k: string) => {
        try {
          if (headers && typeof headers.get === 'function') return headers.get(k) || '';
          if (headers && typeof headers[k] === 'string') return headers[k];
          for (const key of Object.keys(headers || {})) if (key.toLowerCase() === k) return String(headers[key]);
        } catch { /* ignore */ }
        return '';
      };
      emit(NET, {
        url: u.origin + u.pathname, method, status, ms: Math.round(ms),
        slot: get('x-zen-slot'), reason: get('x-zen-route-reason'), upstream: get('x-zen-upstream-status'),
      });
    } catch { /* ignore */ }
  };
  const fail = (url: string, method: string, status: number, headers: any, err?: string) => {
    try {
      const u = new URL(url, location.href);
      if (pageish(u) || !PROXY_RE.test(u.pathname)) return;
      const get = (k: string) => {
        try {
          if (headers && typeof headers.get === 'function') return headers.get(k) || '';
          if (headers && typeof headers[k] === 'string') return headers[k];
          for (const key of Object.keys(headers || {})) if (key.toLowerCase() === k) return String(headers[key]);
        } catch { /* ignore */ }
        return '';
      };
      emit(FAIL, {
        url: u.href, method, status, error: err || '',
        reqId: get('x-zen-request-id'), slot: get('x-zen-slot'),
        reason: get('x-zen-route-reason'), upstream: get('x-zen-upstream-status'),
      });
    } catch { /* ignore */ }
  };

  const origFetch = window.fetch;
  window.fetch = async function (this: any, ...args: any[]) {
    if (w.__zenGen !== GEN) return origFetch.apply(this, args as any);
    const resource = args[0];
    const init = args[1] || {};
    const url = typeof resource === 'string' ? resource : (resource && (resource as any).url) || '';
    const method = init.method || (resource && (resource as any).method) || 'GET';
    try { grabAuth(init.headers || (resource && (resource as any).headers)); } catch { /* ignore */ }
    try { consider(url, method); } catch { /* ignore */ }
    const started = Date.now();
    try {
      const res = await origFetch.apply(this, args as any);
      net(res.url || url, method, res.status, res.headers, Date.now() - started);
      if (!res.ok) fail(res.url || url, method, res.status, res.headers);
      return res;
    } catch (e: any) {
      net(url, method, 0, null, Date.now() - started);
      fail(url, method, 0, null, e && e.message ? e.message : 'network error');
      throw e;
    }
  } as any;

  const XHR = XMLHttpRequest.prototype as any;
  const origOpen = XHR.open;
  const origSend = XHR.send;
  const origSet = XHR.setRequestHeader;
  XHR.setRequestHeader = function (name: string, value: string) {
    try { if (String(name).toLowerCase() === 'authorization') emitAuth(value); } catch { /* ignore */ }
    return origSet.apply(this, arguments);
  };
  XHR.open = function (method: string, url: string) {
    try { (this as any).__zen = { method, url }; consider(String(url), method); } catch { /* ignore */ }
    return origOpen.apply(this, arguments);
  };
  XHR.send = function () {
    try {
      (this as any).__zen = (this as any).__zen || {};
      (this as any).__zen.started = Date.now();
      this.addEventListener('loadend', () => {
        const meta = (this as any).__zen || {};
        net(String(meta.url || ''), String(meta.method || 'POST'), this.status, null, Date.now() - (meta.started || Date.now()));
        if (this.status >= 400) fail(String(meta.url || ''), String(meta.method || 'POST'), this.status, null);
      }, { once: true } as any);
    } catch { /* ignore */ }
    return origSend.apply(this, arguments);
  };

  // SPA route events (the guard avoids double-emitting for our own fallback timer)
  for (const fn of ['pushState', 'replaceState'] as const) {
    const orig = history[fn];
    history[fn] = function (this: any, ...args: any[]) {
      const ret = (orig as any).apply(this, args);
      try { emit(ROUTE, { path: location.pathname }); } catch { /* ignore */ }
      return ret;
    } as any;
  }
  window.addEventListener('popstate', () => { try { emit(ROUTE, { path: location.pathname }); } catch { /* ignore */ } });
}
