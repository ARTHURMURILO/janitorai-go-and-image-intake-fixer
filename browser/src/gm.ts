// Thin GM_* adapter with page-fetch fallback (for dev/mock pages).

export const hasGM = typeof GM_xmlhttpRequest === 'function';

export interface XhrResult {
  status: number;
  ok: boolean;
  text: string;
  headers: Record<string, string>;
  bytes?: ArrayBuffer;
}

function parseHeaders(raw: string | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of String(raw || '').split(/\r?\n/)) {
    const i = line.indexOf(':');
    if (i > 0) out[line.slice(0, i).trim().toLowerCase()] = line.slice(i + 1).trim();
  }
  return out;
}

export function gmXhr(method: string, url: string, opts: {
  headers?: Record<string, string>;
  data?: string;
  timeout?: number;
  responseType?: 'text' | 'arraybuffer';
} = {}): Promise<XhrResult> {
  const headers = Object.assign({ 'ngrok-skip-browser-warning': '1' }, opts.headers || {});
  const timeout = opts.timeout ?? 45000;
  if (hasGM) {
    return new Promise((resolve, reject) => {
      GM_xmlhttpRequest({
        method, url, headers, data: opts.data, timeout,
        responseType: opts.responseType || 'text',
        onload: (r: any) => resolve({
          status: r.status,
          ok: r.status >= 200 && r.status < 400,
          text: opts.responseType === 'arraybuffer' ? '' : (r.responseText || ''),
          headers: parseHeaders(r.responseHeaders),
          bytes: opts.responseType === 'arraybuffer' ? r.response : undefined,
        }),
        onerror: () => reject(new Error('NetworkError')),
        ontimeout: () => reject(new Error('Timeout')),
      });
    });
  }
  return fetch(url, { method, headers, body: opts.data, mode: 'cors' }).then(async (r) => {
    const text = await r.text();
    const headers: Record<string, string> = {};
    r.headers.forEach((v, k) => { headers[k.toLowerCase()] = v; });
    return { status: r.status, ok: r.ok, text, headers };
  });
}

export function gmBytes(url: string, timeout = 30000): Promise<XhrResult> {
  if (hasGM) return gmXhr('GET', url, { timeout, responseType: 'arraybuffer', headers: { 'ngrok-skip-browser-warning': '1' } });
  return fetch(url, { mode: 'cors' }).then(async (r) => ({
    status: r.status, ok: r.ok, text: '', headers: {},
    bytes: await r.arrayBuffer(),
  }));
}

export function gmInfoVersion(): string {
  try { return GM_info?.script?.version || 'dev'; } catch { return 'dev'; }
}

export function gmValue<T>(key: string, def: T): T {
  try {
    const raw = typeof GM_getValue === 'function' ? GM_getValue(key, null) : localStorage.getItem(key);
    if (raw == null) return def;
    return typeof raw === 'string' ? (JSON.parse(raw) as T) : (raw as T);
  } catch { return def; }
}

export function gmStore(key: string, value: any): void {
  try {
    if (typeof GM_setValue === 'function') GM_setValue(key, value);
    else localStorage.setItem(key, JSON.stringify(value));
  } catch { /* ignore */ }
}
