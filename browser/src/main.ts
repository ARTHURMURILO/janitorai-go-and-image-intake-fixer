// JanitorKit entry point: boot the framework, wire discovery + features.

import { get, load, patch, logDiag, subscribe } from './settings.js';
import { gmInfoVersion } from './gm.js';
import { installTap, tapNonce } from './tap.js';
import { bridgeBase, verifyAndLearn, refreshCapabilities, ensureToken, autoBind, health, probeLocalStorage } from './bridge.js';
import { isChatPage, schedule, onRouteChange } from './dom.js';
import { injectStyles, toast } from './ui.js';
import { ensureComposerUi, scanMessages, bindDragDrop, bindPaste, ensureRouteHarness, ensureAssistantEditor, resetAssistant, noteAuthKey, openZenSheet, noteProxyFailure, noteNet, rescanAll, attachFiles, attachmentsSnapshot, setBridgeDot, capturePageMap, downloadCapture, resetAttachments } from './features.js';

const VERSION = gmInfoVersion();
let lastKey = '';
let keyProbeTimer = 0;
let booted = false;

function boot(): void {
  if (booted) return;
  const devMock = /^(127\.0\.0\.1|localhost)$/.test(location.hostname);
  if (!/(^|\.)janitorai\.com$/.test(location.hostname) && !devMock) return;
  booted = true;
  load();
  injectStyles();
  installTap(bridgeBase());
  logDiag('boot', 'info', 'JanitorKit ' + VERSION + ' booting on ' + location.pathname);

  bindDiscovery();
  bindPaste();
  bindDragDrop();
  wireObservers();
  onRouteChange(() => { resetAttachments(); resetAssistant(); rescanAll(); });
  subscribe(() => { /* settings changed: cheap rescan */ schedule(() => { ensureComposerUi(); ensureRouteHarness(); ensureAssistantEditor(); }); });

  schedule(() => { ensureComposerUi(); scanMessages(); ensureRouteHarness(); ensureAssistantEditor(); }, 300);
  window.setInterval(() => { ensureComposerUi(); scanMessages(); ensureRouteHarness(); ensureAssistantEditor(); }, 2500);

  healLearnedBridge();
  window.setTimeout(() => { if (!get().bridge.base) probeLocalStorage().catch(() => { /* no bridge */ }); }, 2500);

  const api = {
    version: VERSION,
    attachFiles,
    rescan: rescanAll,
    openSettings: openZenSheet,
    capture: capturePageMap,
    downloadCapture,
    state: () => ({
      bridge: get().bridge.base,
      bridgePinned: get().bridge.pinned,
      storeOpen: get().auth.storeOpen,
      kinds: get().kinds,
      attachments: attachmentsSnapshot(),
      chatPage: isChatPage(),
    }),
  };
  (window as any).JanitorZen = api;
  console.log('[zen] JanitorKit ' + VERSION + ' loaded');
}

function bindDiscovery(): void {
  window.addEventListener('zk:bridge-url', (async (e: Event) => {
    const d = (e as CustomEvent).detail || {};
    if (!d.nonce || d.nonce !== tapNonce()) return;
    if (typeof d.url !== 'string' || !/^https?:\/\//i.test(d.url)) return;
    const s = get();
    if (s.bridge.base && (s.bridge.pinned || s.bridge.manual)) return;
    const origin = d.url.replace(/\/+$/, '');
    const ok = await verifyAndLearn(origin, 'sniff');
    if (ok) {
      setBridgeDot('ok');
      toast('Zen bridge discovered and verified', 'info');
    }
  }) as EventListener);

  window.addEventListener('zk:auth', ((e: Event) => {
    const d = (e as CustomEvent).detail || {};
    if (!d.nonce || d.nonce !== tapNonce() || typeof d.key !== 'string') return;
    lastKey = d.key;
    noteAuthKey(d.key);
    window.clearTimeout(keyProbeTimer);
    keyProbeTimer = window.setTimeout(async () => {
      if (!lastKey || !bridgeBase()) return;
      if (get().auth.token || get().auth.storeOpen) return;
      const ok = await autoBind(lastKey);
      lastKey = '';
      if (ok) toast('Device bound to the bridge automatically', 'info');
    }, 800);
  }) as EventListener);

  window.addEventListener('zk:proxy-fail', ((e: Event) => {
    const d = (e as CustomEvent).detail || {};
    if (!d.nonce || d.nonce !== tapNonce()) return;
    noteProxyFailure(d);
  }) as EventListener);

  window.addEventListener('zk:net', ((e: Event) => {
    const d = (e as CustomEvent).detail || {};
    if (!d.nonce || d.nonce !== tapNonce()) return;
    noteNet(d);
  }) as EventListener);

  window.addEventListener('zk:route', () => rescanAll());
}

function wireObservers(): void {
  const mo = new MutationObserver(() => {
    schedule(() => { ensureComposerUi(); scanMessages(); ensureRouteHarness(); }, 350);
  });
  const start = () => {
    if (document.body) mo.observe(document.body, { childList: true, subtree: true });
  };
  if (document.body) start(); else document.addEventListener('DOMContentLoaded', start, { once: true });
}

async function healLearnedBridge(): Promise<void> {
  const s = get();
  if (!s.bridge.base) return;
  const h = await health(s.bridge.base);
  if (h.ok && h.v) {
    patch((x) => { x.bridge.version = h.v; });
    setBridgeDot('ok');
    await refreshCapabilities();
    await ensureToken();
    return;
  }
  setBridgeDot('warn');
  // A bridge-shaped 200 with a different body means "this is not our bridge";
  // a network error is treated as temporary so a tunnel restart is survivable.
  try {
    const r = await fetch(s.bridge.base + '/healthz', { mode: 'cors' });
    if (r.ok) {
      logDiag('bridge', 'warn', 'learned bridge answered unexpectedly; forgetting it');
      patch((x) => { x.bridge.base = ''; x.bridge.pinned = false; x.bridge.manual = false; });
      toast('The learned bridge answered like something else; Zen will learn again on the next chat.', 'warn', 6000);
    }
  } catch { /* unreachable: keep it, retry on next boot */ }
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot, { once: true });
else boot();
