// JanitorAI landmark registry + React-safe DOM adapters.
// Every site selector lives in this file. Landmarks degrade with health reporting,
// never throw, and are cached for the duration of one scheduler tick.

import { logDiag } from './settings.js';

export type Health = 'ok' | 'degraded' | 'missing';
export interface Resolution { el: Element | null; strategy: string; health: Health }

const PFX = {
  chatRoot: ['[class*="_chatLayoutWrapper_"]'],
  header: ['div[data-chat-header]'],
  messagesWrap: ['[class*="_messagesWrapper_"]'],
  messagesMain: ['[class*="_messagesMain_"]'],
  scroller: ['[class*="_scroller_"]'],
  messageRow: ['li[class*="_messageDisplayWrapper_"]', '[data-index]'],
  messageBody: ['[class*="_messageBody_"]'],
  messageControls: ['[class*="_messageControls_"]'],
  composer: ['div[data-chat-composer]'],
  composerInner: ['[class*="_chatInputInner_"]'],
  controlsRow: ['[class*="_controlsRow_"]'],
  controlsLeft: ['[class*="_controlsLeft_"]'],
  controlsRight: ['[class*="_controlsRight_"]'],
  sendButton: ['button[class*="_sendButton_"]', 'button[class*="_stopButton_"]', 'button[aria-label*="send" i]'],
  editor: [
    'textarea[class*="_chatTextarea_"]',
    'textarea[class*="_textarea_p0zr0_"]',
    'textarea[placeholder]',
    '.ql-editor',
    '[contenteditable="true"]',
  ],
  botChoices: ['[class*="_botChoicesContainer_"]'],
  menuList: ['[class*="_menuList_"]'],
  scrollBottom: ['[class*="_scrollToBottomButton_"]'],
  proxyForm: ['[class*="_editForm_"]'],
  proxyUrl: ['#proxy-url'],
  proxyModel: ['#proxy-model'],
  proxyKey: ['#proxy-key'],
  proxyName: ['#proxy-name'],
  proxyPrompt: ['#proxy-prompt'],
};

export const LANDMARKS = Object.keys(PFX) as (keyof typeof PFX)[];

function first(selectors: string[], root: ParentNode = document): { el: Element | null; sel: string } {
  for (const sel of selectors) {
    try {
      const el = root.querySelector(sel);
      if (el) return { el, sel };
    } catch { /* invalid selector never expected */ }
  }
  return { el: null, sel: '' };
}

export function resolve(id: keyof typeof PFX, root?: ParentNode): Resolution {
  const { el, sel } = first(PFX[id], root);
  if (!el) return { el: null, strategy: '', health: 'missing' };
  const primary = sel === PFX[id][0];
  return { el, strategy: sel, health: primary ? 'ok' : 'degraded' };
}

export const $ = <T extends Element = Element>(sel: string, root: ParentNode = document): T | null => {
  try { return root.querySelector(sel) as T | null; } catch { return null; }
};
export const $$ = <T extends Element = Element>(sel: string, root: ParentNode = document): T[] => {
  try { return Array.from(root.querySelectorAll(sel)) as T[]; } catch { return []; }
};
export const isChatPage = (): boolean =>
  /^\/chats?\/\d+/i.test(location.pathname) ||
  (/^(127\.0\.0\.1|localhost)$/.test(location.hostname) && location.port === '4173');
export const isVisible = (el: Element | null): boolean => {
  if (!el) return false;
  const h = el as HTMLElement;
  if (!h.isConnected || h.hidden) return false;
  const cs = getComputedStyle(h);
  return cs.display !== 'none' && cs.visibility !== 'hidden' && h.offsetParent !== null;
};

// ---- composer -------------------------------------------------------------
export interface ComposerInfo {
  root: HTMLElement | null;
  inner: HTMLElement | null;
  editor: HTMLElement | null;
  row: HTMLElement | null;
  left: HTMLElement | null;
  right: HTMLElement | null;
  send: HTMLElement | null;
}

export function composer(): ComposerInfo {
  const root = resolve('composer').el as HTMLElement | null;
  let inner = root
    ? ((root.matches('[class*="_chatInputInner_"]') ? root : root.querySelector('[class*="_chatInputInner_"]')) as HTMLElement | null)
    : null;
  let editor: HTMLElement | null = null;
  if (root) {
    editor = first(PFX.editor, root).el as HTMLElement | null;
  }
  if (!root) {
    // fallback: climb from the textarea to a plausible composer ancestor
    const ed = first(PFX.editor).el as HTMLElement | null;
    if (ed) {
      let p: HTMLElement | null = ed.parentElement;
      for (let i = 0; p && i < 6; i++, p = p.parentElement) {
        if (p.querySelector('button[class*="_sendButton_"], button[aria-label*="send" i]')) {
          editor = ed; inner = p; break;
        }
      }
    }
  }
  const row = inner ? (inner.querySelector('[class*="_controlsRow_"]') as HTMLElement | null) : null;
  return {
    root,
    inner,
    editor,
    row,
    left: row ? (row.querySelector('[class*="_controlsLeft_"]') as HTMLElement | null) : null,
    right: row ? (row.querySelector('[class*="_controlsRight_"]') as HTMLElement | null) : null,
    send: row ? (first(PFX.sendButton, row).el as HTMLElement | null) : null,
  };
}

function nativeSet(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const desc = Object.getOwnPropertyDescriptor(proto, 'value');
  if (desc?.set) desc.set.call(el, value); else el.value = value;
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

export function editorText(): string {
  const c = composer();
  const el: any = c.editor;
  if (!el) return '';
  if ('value' in el) return String(el.value ?? '');
  return String(el.innerText ?? el.textContent ?? '');
}

export function setInputValue(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  nativeSet(el, value);
}

export function setEditorText(text: string): boolean {
  const c = composer();
  const el: any = c.editor;
  if (!el) return false;
  if ('value' in el) { nativeSet(el, text); el.focus?.(); return true; }
  el.focus?.();
  el.textContent = text;
  el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text }));
  return true;
}

function messageEditor(): HTMLElement | null {
  // The in-place message editor (when editing an older message) takes priority.
  const el = document.querySelector('textarea[class*="_textarea_p0zr0_"], [class*="_messageDisplayWrapper_"] textarea') as HTMLElement | null;
  if (!el) return null;
  // JanitorAI unmounts the editor when closed, but never treat a hidden
  // ancestor (collapsed panel, closed modal) as the active editor.
  let node: HTMLElement | null = el;
  while (node && node !== document.body) {
    const st = getComputedStyle(node);
    if (st.display === 'none' || st.visibility === 'hidden') return null;
    node = node.parentElement;
  }
  return el;
}

export function insertAtCaret(text: string): boolean {
  const msgEd: any = messageEditor();
  if (msgEd && 'value' in msgEd) {
    const start = typeof msgEd.selectionStart === 'number' ? msgEd.selectionStart : String(msgEd.value).length;
    const end = typeof msgEd.selectionEnd === 'number' ? msgEd.selectionEnd : start;
    const value = String(msgEd.value ?? '');
    nativeSet(msgEd, value.slice(0, start) + text + value.slice(end));
    try { msgEd.selectionStart = msgEd.selectionEnd = start + text.length; } catch { /* ignore */ }
    msgEd.focus?.();
    return true;
  }
  const c = composer();
  const el: any = c.editor;
  if (!el) return false;
  if ('value' in el) {
    const start = typeof el.selectionStart === 'number' ? el.selectionStart : String(el.value).length;
    const end = typeof el.selectionEnd === 'number' ? el.selectionEnd : start;
    const value = String(el.value ?? '');
    const next = value.slice(0, start) + text + value.slice(end);
    nativeSet(el, next);
    try { el.selectionStart = el.selectionEnd = start + text.length; } catch { /* detached */ }
    el.focus?.();
    return true;
  }
  // contenteditable / message editor
  const sel = window.getSelection();
  if (sel && sel.rangeCount && el.contains(sel.anchorNode)) {
    const range = sel.getRangeAt(0);
    range.deleteContents();
    const node = document.createTextNode(text);
    range.insertNode(node);
    range.setStartAfter(node); range.collapse(true);
    sel.removeAllRanges(); sel.addRange(range);
    el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text }));
    return true;
  }
  el.append(document.createTextNode(text));
  el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text }));
  return true;
}

// Replace an exact markdown token in the composer (chip removal).
export function replaceInEditor(find: string, replace = ''): boolean {
  const text = editorText();
  const idx = text.indexOf(find);
  if (idx < 0) return false;
  return setEditorText(text.slice(0, idx) + replace + text.slice(idx + find.length));
}

// ---- message rows ---------------------------------------------------------
export function messageRows(): HTMLElement[] {
  let rows = $$<HTMLElement>('li[class*="_messageDisplayWrapper_"]');
  if (!rows.length) rows = $$<HTMLElement>('[data-index]');
  return rows;
}

export function onRouteChange(cb: () => void): () => void {
  const handler = () => cb();
  window.addEventListener('zk:route', handler as EventListener);
  window.addEventListener('popstate', handler);
  let last = location.pathname;
  const timer = window.setInterval(() => {
    if (location.pathname !== last) { last = location.pathname; cb(); }
  }, 1200);
  return () => {
    window.removeEventListener('zk:route', handler as EventListener);
    window.removeEventListener('popstate', handler);
    clearInterval(timer);
  };
}

// low-frequency task scheduler: one full pass per 300 ms max
let queued = false;
let pending: (() => void) | null = null;
export function schedule(fn: () => void, ms = 300): void {
  pending = fn;
  if (queued) return;
  queued = true;
  window.setTimeout(() => {
    queued = false;
    const f = pending; pending = null;
    try { f?.(); } catch (e) { logDiag('dom', 'error', 'scheduled task failed', String(e)); }
  }, ms);
}

export function themeProbe(): Record<string, string> {
  const c = composer();
  const probe = c.root || c.editor || document.body;
  const cs = getComputedStyle(probe as Element);
  const out: Record<string, string> = {};
  for (const k of ['font-family', 'font-size', 'color', 'background-color', 'border-radius']) {
    out[k] = cs.getPropertyValue(k);
  }
  return out;
}
