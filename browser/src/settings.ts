// Settings v2: versioned schema, v1 migration, GM-backed, secrets never in DOM.

export type Kind = 'image' | 'audio' | 'file';

export interface DiagEvent {
  t: number;
  mod: string;
  level: 'info' | 'warn' | 'error';
  msg: string;
  data?: any;
}

export interface ZenSettings {
  schema: 2;
  debug: boolean;
  bridge: {
    base: string;
    manual: boolean;
    pinned: boolean;
    learnedAt?: number;
    source?: 'sniff' | 'localStorage' | 'manual';
    version?: string;
  };
  auth: { token: string; storeOpen: boolean };
  assistant: { slotPath: string; model: string; key: string };
  ui: { placement: 'auto' | 'composer' | 'floating'; previews: boolean };
  kinds: Record<Kind, boolean>;
  caps: any | null;
  diag: DiagEvent[];
}

const DEFAULTS: ZenSettings = {
  schema: 2,
  debug: false,
  bridge: { base: '', manual: false, pinned: false },
  auth: { token: '', storeOpen: false },
  assistant: { slotPath: '/v1', model: '', key: '' },
  ui: { placement: 'auto', previews: true },
  kinds: { image: true, audio: false, file: false },
  caps: null,
  diag: [],
};

const MAX_DIAG = 200;
const KEY = 'zen.settings.v2';
const LEGACY_KEY = 'settings';
let current: ZenSettings = clone(DEFAULTS);
const listeners = new Set<(s: ZenSettings) => void>();

function clone<T>(v: T): T { return JSON.parse(JSON.stringify(v)); }

function gmGet(k: string, d: string): string {
  try {
    const v = typeof GM_getValue === 'function' ? GM_getValue(k, d) : (localStorage.getItem(k) ?? d);
    return typeof v === 'string' ? v : d;
  } catch { return d; }
}
function gmSet(k: string, v: string): void {
  try { if (typeof GM_setValue === 'function') GM_setValue(k, v); else localStorage.setItem(k, v); }
  catch { /* storage disabled */ }
}

function sanitize(raw: any): ZenSettings {
  const s = clone(DEFAULTS);
  if (!raw || typeof raw !== 'object') return s;
  s.debug = !!raw.debug;
  const b = raw.bridge || {};
  s.bridge.base = typeof b.base === 'string' ? b.base.trim().replace(/\/+$/, '') : '';
  s.bridge.manual = !!b.manual;
  s.bridge.pinned = !!b.pinned;
  if (b.learnedAt) s.bridge.learnedAt = +b.learnedAt;
  if (b.source) s.bridge.source = b.source;
  if (b.version) s.bridge.version = b.version;
  const as = raw.assistant || {};
  s.assistant = {
    slotPath: typeof as.slotPath === 'string' && as.slotPath.trim() ? as.slotPath.trim() : '/v1',
    model: typeof as.model === 'string' ? as.model : '',
    key: typeof as.key === 'string' ? as.key : '',
  };
  const a = raw.auth || {};
  s.auth.token = typeof a.token === 'string' ? a.token : '';
  s.auth.storeOpen = !!a.storeOpen;
  const ui = raw.ui || {};
  s.ui.placement = ui.placement === 'floating' || ui.placement === 'composer' ? ui.placement : 'auto';
  s.ui.previews = ui.previews !== false;
  const k = raw.kinds || {};
  s.kinds = { image: k.image !== false, audio: !!k.audio, file: !!k.file };
  s.caps = raw.caps || null;
  if (Array.isArray(raw.diag)) s.diag = raw.diag.slice(-MAX_DIAG);
  return s;
}

function migrateLegacy(): ZenSettings | null {
  try {
    const old = JSON.parse(gmGet(LEGACY_KEY, '{}') || '{}');
    if (!old || typeof old !== 'object' || !Object.keys(old).length) return null;
    const s = clone(DEFAULTS);
    s.debug = !!old.debugLog;
    s.bridge.base = (old.bridgeBase || '').trim().replace(/\/+$/, '');
    s.bridge.manual = !!old.bridgeManual;
    s.bridge.pinned = !!old.bridgePinned;
    s.bridge.source = s.bridge.manual ? 'manual' : 'sniff';
    s.auth.token = old.uploadToken || '';
    s.auth.storeOpen = !!old.storeOpen;
    return s;
  } catch { return null; }
}

export function load(): ZenSettings {
  try {
    const raw = gmGet(KEY, '');
    if (raw) { current = sanitize(JSON.parse(raw)); }
    else {
      const legacy = migrateLegacy();
      current = legacy || clone(DEFAULTS);
      if (legacy) save();
    }
  } catch { current = clone(DEFAULTS); }
  return current;
}

export function get(): ZenSettings { return current; }

export function save(): void {
  gmSet(KEY, JSON.stringify(current));
  for (const cb of listeners) { try { cb(current); } catch { /* listener failed */ } }
}

export function patch(fn: (s: ZenSettings) => void): ZenSettings {
  fn(current);
  save();
  return current;
}

export function subscribe(cb: (s: ZenSettings) => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function logDiag(mod: string, level: DiagEvent['level'], msg: string, data?: any): void {
  const ev: DiagEvent = { t: Date.now(), mod, level, msg, data };
  current.diag.push(ev);
  if (current.diag.length > MAX_DIAG) current.diag.splice(0, current.diag.length - MAX_DIAG);
  if (current.debug) console.log('[zen]', mod, level, msg, data ?? '');
  if (level !== 'info') save();
}

export function redactedDiagnostics(): any {
  const s = current;
  return {
    version: (typeof GM_info !== 'undefined' && GM_info?.script?.version) || 'dev',
    url: location.href,
    bridge: { ...s.bridge, base: s.bridge.base ? s.bridge.base.replace(/\/\/[^/]+/, '//<host>') : '' },
    auth: { token: s.auth.token ? '<set>' : '<none>', storeOpen: s.auth.storeOpen },
    ui: s.ui,
    kinds: s.kinds,
    caps: s.caps,
    events: s.diag.slice(-80).map((e) => ({ ...e, data: redact(e.data) })),
  };
}

function redact(v: any): any {
  if (v == null) return v;
  if (typeof v === 'string') {
    if (/^bearer\s/i.test(v) || /^[A-Za-z0-9._~+/=-]{24,}$/.test(v)) return '<redacted>';
    return v.length > 300 ? v.slice(0, 300) + '…' : v;
  }
  if (Array.isArray(v)) return v.map(redact);
  if (typeof v === 'object') {
    const out: any = {};
    for (const k of Object.keys(v)) out[k] = /token|key|auth|secret/i.test(k) ? '<redacted>' : redact(v[k]);
    return out;
  }
  return v;
}
