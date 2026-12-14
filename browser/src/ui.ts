// UI primitives: icons, injected CSS (site-token driven), toast, modal/sheet, overlay root.

export const ICONS: Record<string, string> = {
  paperclip: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21.4 11.6 12.6 20.4a6 6 0 0 1-8.5-8.5l8.8-8.8a4 4 0 0 1 5.7 5.7l-8.8 8.8a2 2 0 0 1-2.8-2.8l8.1-8.1"/></svg>',
  image: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-4.6-4.6a2 2 0 0 0-2.8 0L4 20"/></svg>',
  audio: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>',
  file: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/><path d="M8 13h8M8 17h5"/></svg>',
  gear: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3h.1a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9v.1a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/></svg>',
  x: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg>',
  retry: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg>',
  check: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>',
  route: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="19" r="3"/><circle cx="18" cy="5" r="3"/><path d="M6 16V9a4 4 0 0 1 4-4h2M18 8v7a4 4 0 0 1-4 4h-2"/></svg>',
  external: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>',
  copy: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
  warn: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4M12 17h.01"/></svg>',
  chevron: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>',
  sparkle: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/></svg>',
  play: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M8 5v14l11-7z"/></svg>',
  pause: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M6 5h4v14H6zM14 5h4v14h-4z"/></svg>',
};

export function svgIcon(name: string, size = 20): string {
  const raw = ICONS[name] || ICONS.sparkle;
  return `<span class="zk-icon" aria-hidden="true" style="width:${size}px;height:${size}px">${raw}</span>`;
}

let rootEl: HTMLElement | null = null;
export function root(): HTMLElement {
  if (rootEl && rootEl.isConnected) return rootEl;
  rootEl = document.createElement('div');
  rootEl.className = 'zk-root';
  rootEl.setAttribute('data-zen', 'root');
  document.body.appendChild(rootEl);
  return rootEl;
}

export function injectStyles(): void {
  if (document.getElementById('zk-styles')) return;
  const st = document.createElement('style');
  st.id = 'zk-styles';
  st.textContent = CSS;
  (document.head || document.documentElement).appendChild(st);
}

export function toast(msg: string, kind: 'info' | 'warn' | 'error' = 'info', ms = 3400): void {
  const host = root();
  const t = document.createElement('div');
  t.className = `zk-toast zk-toast-${kind}`;
  t.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  t.textContent = msg;
  host.appendChild(t);
  requestAnimationFrame(() => t.classList.add('zk-in'));
  window.setTimeout(() => {
    t.classList.remove('zk-in');
    window.setTimeout(() => t.remove(), 260);
  }, ms);
}

export interface ModalHandle { close(): void; el: HTMLElement }

export function modal(opts: { title: string; body: HTMLElement; width?: number; onClose?: () => void }): ModalHandle {
  const host = root();
  const backdrop = document.createElement('div');
  backdrop.className = 'zk-backdrop';
  const panel = document.createElement('div');
  panel.className = 'zk-panel';
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-modal', 'true');
  panel.setAttribute('aria-label', opts.title);
  if (opts.width) panel.style.width = `min(${opts.width}px, calc(100vw - 24px))`;
  const head = document.createElement('div');
  head.className = 'zk-panel-head';
  const h = document.createElement('h2');
  h.className = 'zk-panel-title';
  h.textContent = opts.title;
  const close = document.createElement('button');
  close.type = 'button';
  close.className = 'zk-btn zk-ghost';
  close.setAttribute('aria-label', 'Close');
  close.innerHTML = svgIcon('x', 18);
  head.append(h, close);
  const body = document.createElement('div');
  body.className = 'zk-panel-body';
  body.appendChild(opts.body);
  panel.append(head, body);
  backdrop.appendChild(panel);
  host.appendChild(backdrop);
  const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') closeFn(); };
  const closeModal = () => {
    document.removeEventListener('keydown', onKey, true);
    backdrop.remove();
    opts.onClose?.();
  };
  close.addEventListener('click', closeModal);
  backdrop.addEventListener('click', (e) => { if (e.target === backdrop) closeModal(); });
  const previouslyFocused = document.activeElement as HTMLElement | null;
  const focusables = () => Array.from(panel.querySelectorAll<HTMLElement>(
    'button,[href],input,textarea,select,[tabindex]:not([tabindex="-1"])'))
    .filter((n) => !n.hasAttribute('disabled') && n.offsetParent !== null);
  const onTab = (e: KeyboardEvent) => {
    if (e.key !== 'Tab') return;
    const list = focusables();
    if (!list.length) return;
    const first = list[0], last = list[list.length - 1];
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  };
  panel.addEventListener('keydown', onTab, true);
  let closeFn: () => void = closeModal;
  document.addEventListener('keydown', onKey, true);
  requestAnimationFrame(() => { backdrop.classList.add('zk-open'); focusables()[0]?.focus(); });
  const originalClose = closeModal;
  const wrappedClose = () => { panel.removeEventListener('keydown', onTab, true); previouslyFocused?.focus?.(); originalClose(); };
  closeFn = wrappedClose;
  close.removeEventListener('click', closeModal);
  close.addEventListener('click', wrappedClose);
  backdrop.removeEventListener('click', closeModal as any);
  backdrop.addEventListener('click', (e) => { if (e.target === backdrop) wrappedClose(); });
  return { close: wrappedClose, el: panel };
}

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = '', text = ''): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text) n.textContent = text;
  return n;
}

export function button(label: string, opts: { icon?: string; kind?: 'primary' | 'ghost' | 'danger'; title?: string; onClick?: () => void } = {}): HTMLButtonElement {
  const b = el('button', 'zk-btn' + (opts.kind ? ' zk-' + opts.kind : '')) as HTMLButtonElement;
  b.type = 'button';
  if (opts.title) { b.title = opts.title; b.setAttribute('aria-label', opts.title); }
  if (opts.icon) b.innerHTML = svgIcon(opts.icon, 18);
  if (label) {
    const span = el('span', 'zk-btn-label', label);
    b.appendChild(span);
  }
  if (opts.onClick) b.addEventListener('click', opts.onClick);
  return b;
}

const CSS = `
.zk-root{position:fixed;inset:0;z-index:2147482000;pointer-events:none;font-family:var(--font-family,var(--font-sans,ui-sans-serif,system-ui,sans-serif));color:var(--colour-text,var(--color-text,#ececec));}
.zk-root>*{pointer-events:auto}
.zk-icon{display:inline-flex;align-items:center;justify-content:center}
.zk-icon svg{width:100%;height:100%}
/* composer integration */
.zk-composer-actions{display:flex;align-items:center;gap:.25rem;flex:0 0 auto}
.zk-btn{display:inline-flex;align-items:center;justify-content:center;gap:.4rem;min-width:var(--composer-button-size,2.25rem);height:var(--composer-button-size,2.25rem);padding:0 .45rem;border-radius:8px;border:1px solid transparent;background:transparent;color:inherit;font:inherit;font-size:12px;line-height:1;cursor:pointer;opacity:.82;transition:background-color .15s ease,opacity .15s ease,border-color .15s ease}
.zk-btn:hover{background:var(--colour-composer-menu-hover,rgba(255,255,255,.08));opacity:1}
.zk-btn:active{transform:translateY(1px)}
.zk-btn:focus-visible{outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:2px;opacity:1}
.zk-btn:disabled{opacity:.4;cursor:default}
.zk-btn-label{white-space:nowrap}
.zk-ghost{border-color:color-mix(in srgb,var(--colour-text,#ececec) 18%,transparent);background:transparent}
.zk-primary{background:var(--colour-purple-600,#7c3aed);border-color:var(--colour-purple-600,#7c3aed);color:#fff;opacity:1}
.zk-danger{color:var(--colour-stop-text,#ff7878);border-color:color-mix(in srgb,var(--colour-stop-text,#ff7878) 40%,transparent)}
.zk-attach{position:relative}
.zk-attach .zk-dot{position:absolute;right:3px;bottom:3px;width:6px;height:6px;border-radius:50%;background:var(--colour-stop-text,#ff7878);box-shadow:0 0 0 2px var(--bg-primary,#1a1a1a)}
.zk-attach .zk-dot.ok{background:#4ade80}
.zk-attach .zk-dot.warn{background:#fbbf24}
/* attachment strip (inside composer) */
.zk-chips{display:none;gap:6px;padding:.45rem .6rem 0;overflow-x:auto;scrollbar-width:thin;max-height:72px}
.zk-chips.zk-has{display:flex}
.zk-chip{display:flex;align-items:center;gap:.45rem;flex:0 0 auto;max-width:230px;padding:4px 6px;border-radius:8px;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 12%,transparent);background:var(--colour-surface-elevated-secondary,#212121);font-size:11px;color:inherit;position:relative;overflow:hidden}
.zk-chip img,.zk-chip .zk-chip-icon{width:30px;height:30px;border-radius:6px;object-fit:cover;background:rgba(0,0,0,.25);display:flex;align-items:center;justify-content:center;flex:0 0 30px}
.zk-chip .zk-chip-icon{color:var(--colour-thinking-purple,#ad7bf9)}
.zk-chip .zk-chip-meta{display:flex;flex-direction:column;min-width:0;gap:1px}
.zk-chip .zk-chip-name{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.zk-chip .zk-chip-state{opacity:.65;font-size:10px}
.zk-chip .zk-chip-x,.zk-chip .zk-chip-retry{background:transparent;border:0;color:inherit;opacity:.6;cursor:pointer;padding:0;border-radius:4px;display:flex;align-items:center;justify-content:center;min-width:28px;min-height:28px}
.zk-chip .zk-chip-x:hover,.zk-chip .zk-chip-retry:hover{opacity:1;background:rgba(255,255,255,.08)}
.zk-chip.zk-uploading{border-style:dashed}
.zk-chip.zk-uploading::after{content:"";position:absolute;left:0;bottom:0;height:2px;width:40%;background:var(--colour-purple-500,#8b5cf6);animation:zk-slide 1.1s ease-in-out infinite}
.zk-chip.zk-failed{border-color:color-mix(in srgb,var(--colour-stop-text,#ff7878) 55%,transparent)}
.zk-chip.zk-failed .zk-chip-state{color:var(--colour-stop-text,#ff7878);opacity:1}
@keyframes zk-slide{0%{transform:translateX(-100%)}100%{transform:translateX(260%)}}
/* toast */
.zk-toast{position:absolute;left:50%;top:calc(14px + env(safe-area-inset-top));transform:translate(-50%,-8px);max-width:min(88vw,440px);padding:.55rem .85rem;border-radius:10px;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 14%,transparent);background:var(--colour-surface-elevated-secondary,#212121);color:inherit;font-size:12px;line-height:1.35;opacity:0;transition:opacity .2s ease,transform .2s ease;box-shadow:0 10px 30px rgba(0,0,0,.4);text-align:center}
.zk-toast.zk-in{opacity:1;transform:translate(-50%,0)}
.zk-toast-warn{border-color:color-mix(in srgb,#fbbf24 45%,transparent)}
.zk-toast-error{border-color:color-mix(in srgb,var(--colour-stop-text,#ff7878) 55%,transparent)}
/* modal */
.zk-backdrop{position:fixed;inset:0;display:flex;align-items:flex-end;justify-content:center;background:rgba(0,0,0,.45);backdrop-filter:blur(3px);opacity:0;transition:opacity .18s ease;padding:0}
.zk-backdrop.zk-open{opacity:1}
@media(min-width:640px){.zk-backdrop{align-items:center;padding:24px}}
.zk-panel{width:min(440px,calc(100vw - 24px));max-height:min(78dvh,720px);display:flex;flex-direction:column;background:var(--colour-thinking-surface,var(--colour-surface-elevated-secondary,#1d1d22));border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 14%,transparent);border-radius:12px 1rem 0 0;box-shadow:0 24px 60px rgba(0,0,0,.5);transform:translateY(14px);transition:transform .18s ease}
.zk-backdrop.zk-open .zk-panel{transform:none}
@media(min-width:640px){.zk-panel{border-radius:12px}}
.zk-panel-head{display:flex;align-items:center;justify-content:space-between;padding:.8rem .9rem .5rem}
.zk-panel-title{font-size:13px;font-weight:600}
.zk-panel-body{padding:.2rem .9rem 1rem;overflow:auto}
.zk-row{display:flex;align-items:center;justify-content:space-between;gap:.75rem;padding:.55rem 0;border-bottom:1px solid color-mix(in srgb,var(--colour-text,#ececec) 8%,transparent);font-size:12px}
.zk-row:last-child{border-bottom:0}
.zk-row .zk-row-main{display:flex;flex-direction:column;gap:.15rem;min-width:0}
.zk-muted{opacity:.65}
.zk-small{font-size:11px}
.zk-mono{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:11px}
.zk-tag{display:inline-flex;align-items:center;gap:.3rem;padding:.12rem .45rem;border-radius:999px;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 16%,transparent);font-size:10px;opacity:.9}
.zk-tag.ok{border-color:color-mix(in srgb,#4ade80 55%,transparent);color:#86efac}
.zk-tag.warn{border-color:color-mix(in srgb,#fbbf24 55%,transparent);color:#fcd34d}
.zk-tag.err{border-color:color-mix(in srgb,var(--colour-stop-text,#ff7878) 55%,transparent);color:var(--colour-stop-text,#ff7878)}
.zk-actions{display:flex;flex-wrap:wrap;gap:.5rem;margin-top:.8rem}
.zk-field{display:flex;flex-direction:column;gap:.3rem;margin:.6rem 0}
.zk-input{width:100%;box-sizing:border-box;background:rgba(0,0,0,.22);border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 16%,transparent);border-radius:8px;color:inherit;font:inherit;font-size:12px;padding:.5rem .6rem}
.zk-input:focus-visible{outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:1px}
/* route harness (inside the JanitorAI proxy editor) */
.zk-harness{margin:.5rem 0 0;border:1px solid color-mix(in srgb,var(--colour-purple-600,#7c3aed) 45%,transparent);border-radius:10px;background:color-mix(in srgb,var(--colour-purple-600,#7c3aed) 8%,transparent);padding:.6rem .7rem;font-size:12px;display:flex;flex-direction:column;gap:.45rem}
.zk-harness-head{display:flex;align-items:center;gap:.4rem;font-weight:600;font-size:12px}
.zk-harness-head .zk-icon{color:var(--colour-thinking-purple,#ad7bf9)}
.zk-harness-route{display:flex;align-items:baseline;gap:.4rem;flex-wrap:wrap}
.zk-harness-slot{font-weight:700;font-size:13px;color:var(--colour-thinking-purple,#ad7bf9)}
.zk-harness-why{opacity:.72;font-size:11px}
.zk-harness-warn{display:flex;gap:.35rem;align-items:flex-start;color:inherit;font-size:11px;line-height:1.35;background:color-mix(in srgb,#f59e0b 12%,transparent);border-radius:6px;padding:.35rem .45rem}.zk-harness-warn .zk-icon{color:#b45309;flex:0 0 auto;margin-top:1px}.zk-harness-warn span{min-width:0;word-break:break-word}
.zk-harness-editor{display:flex;flex-direction:column;gap:.3rem}
.zk-harness-field{display:flex;flex-direction:column;gap:.25rem;min-width:0}
.zk-harness-label{display:flex;align-items:baseline;justify-content:space-between;gap:.4rem;font-size:10px;opacity:.62;letter-spacing:.03em;text-transform:uppercase}
.zk-harness-reset{background:none;border:0;padding:0;margin:0;font:inherit;font-size:10px;letter-spacing:0;text-transform:none;color:var(--colour-thinking-purple,#ad7bf9);opacity:.95;cursor:pointer;text-decoration:underline;text-underline-offset:2px}
.zk-harness-reset[hidden]{display:none}
.zk-harness-path{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:11px;padding:.42rem .5rem}
.zk-harness-path:focus-visible{outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:1px}
.zk-harness-presets{display:flex;flex-wrap:wrap;gap:.3rem}
.zk-harness-preset{background:transparent;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 16%,transparent);border-radius:999px;color:inherit;font:inherit;font-size:10px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;line-height:1.2;padding:.2rem .45rem;min-height:24px;cursor:pointer;opacity:.72}
.zk-harness-preset:hover{opacity:1}
.zk-harness-preset:focus-visible{opacity:1;outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:1px}
.zk-harness-preset[data-active="1"]{opacity:1;border-color:var(--colour-purple-500,#8b5cf6);background:color-mix(in srgb,var(--colour-purple-600,#7c3aed) 16%,transparent)}
.zk-harness-recos{border-top:1px solid color-mix(in srgb,var(--colour-text,#ececec) 10%,transparent);padding-top:.35rem}
.zk-assistant-btn{margin-left:.35rem}
.zk-assistant-panel{margin:.5rem 0 0;border:1px solid color-mix(in srgb,var(--colour-purple-600,#7c3aed) 45%,transparent);border-radius:10px;background:color-mix(in srgb,var(--colour-purple-600,#7c3aed) 8%,transparent);padding:.6rem .7rem;font-size:12px;display:flex;flex-direction:column;gap:.45rem}
.zk-assistant-panel[hidden]{display:none}
.zk-assistant-head{display:flex;align-items:center;gap:.4rem;font-weight:600;font-size:12px}
.zk-assistant-head .zk-icon{color:var(--colour-thinking-purple,#ad7bf9)}
.zk-assistant-instr{font-size:12px}
.zk-assistant-chips{display:flex;flex-wrap:wrap;gap:.3rem}
.zk-assistant-chip{background:transparent;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 16%,transparent);border-radius:999px;color:inherit;font:inherit;font-size:10px;line-height:1.2;padding:.2rem .45rem;min-height:24px;cursor:pointer;opacity:.72}
.zk-assistant-chip:hover{opacity:1}
.zk-assistant-chip:focus-visible{opacity:1;outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:1px}
.zk-assistant-row{display:flex;gap:.35rem;flex-wrap:wrap;align-items:center}
.zk-assistant-slot{width:96px;flex:0 0 auto;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:11px}
.zk-assistant-model{flex:1 1 120px;min-width:90px;font-size:11px}
.zk-assistant-key{flex:1 1 110px;min-width:80px;font-size:11px}
.zk-assistant-status{line-height:1.4}
.zk-assistant-status.zk-assistant-err{color:var(--colour-stop-text,#ff7878);opacity:1}
.zk-assistant-out{margin:.2rem 0 0;padding:.5rem .6rem;border-radius:6px;background:rgba(0,0,0,.25);font-size:12px;line-height:1.45;white-space:pre-wrap;word-break:break-word;max-height:220px;overflow:auto}
.zk-harness-recos summary{cursor:pointer;font-size:10px;opacity:.62;list-style:none;user-select:none}
.zk-harness-recos summary::-webkit-details-marker{display:none}
.zk-harness-recos summary::before{content:"\\25B8 ";opacity:.8}
.zk-harness-recos[open] summary::before{content:"\\25BE "}
.zk-harness-reco-list{display:flex;flex-direction:column;gap:.3rem;margin-top:.35rem;max-height:190px;overflow:auto;overscroll-behavior:contain}
.zk-harness-reco{display:flex;flex-direction:column;gap:.15rem;padding:.3rem .4rem;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 12%,transparent);border-radius:6px;background:color-mix(in srgb,var(--colour-text,#ececec) 4%,transparent)}
.zk-harness-reco-head{display:flex;align-items:center;gap:.35rem;min-width:0}
.zk-harness-reco-label{font-size:10px;font-weight:600;flex:1 1 auto;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.zk-harness-reco-btn{background:transparent;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 18%,transparent);border-radius:5px;color:inherit;font:inherit;font-size:10px;line-height:1;padding:.2rem .35rem;min-height:24px;cursor:pointer;opacity:.8}
.zk-harness-reco-btn:hover{opacity:1;border-color:var(--colour-purple-500,#8b5cf6)}
.zk-harness-reco-btn:focus-visible{outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:1px}
.zk-harness-reco-copy{display:inline-flex;align-items:center;justify-content:center;padding:.2rem;min-width:24px}
.zk-harness-reco-url{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:9.5px;line-height:1.35;opacity:.78;word-break:break-all;white-space:normal}
.zk-harness-actions{display:flex;gap:.4rem;flex-wrap:wrap;align-items:center}
.zk-harness-out{margin-top:.2rem;padding:.4rem .5rem;border-radius:6px;background:rgba(0,0,0,.25);font-size:11px;white-space:pre-wrap;word-break:break-word;max-height:120px;overflow:auto}
/* floating fallback (only if composer cannot be found) */
.zk-fallback{position:fixed;right:12px;bottom:96px;display:flex;flex-direction:column;gap:6px;z-index:2147482100}
/* rendered message attachments */
.zk-media{display:inline-flex;vertical-align:middle;align-items:center;gap:.4rem;margin:.25rem .3rem .25rem 0;padding:.28rem .42rem;border-radius:8px;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 12%,transparent);background:color-mix(in srgb,var(--colour-text,#ececec) 7%,transparent);max-width:min(100%,360px);font-size:12px}
.zk-media .zk-media-icon{width:26px;height:26px;display:flex;align-items:center;justify-content:center;border-radius:6px;background:color-mix(in srgb,var(--colour-text,#ececec) 8%,transparent);color:var(--colour-thinking-purple,#ad7bf9);flex:0 0 26px}
.zk-media a{color:inherit;opacity:.8}
.zk-media .zk-media-meta{display:flex;flex-direction:column;gap:.1rem;min-width:0}
.zk-media .zk-media-name{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;max-width:150px}
.zk-media .zk-media-kind{font-size:10px;opacity:.5}
.zk-media .zk-media-audio{height:32px;max-width:220px}
.zk-media .zk-media-play{display:inline-flex;align-items:center;justify-content:center;width:24px;height:24px;border-radius:50%;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 22%,transparent);background:color-mix(in srgb,var(--colour-text,#ececec) 6%,transparent);color:inherit;cursor:pointer;flex:0 0 24px}
.zk-media .zk-media-play:hover{background:rgba(255,255,255,.12)}
.zk-media .zk-media-time{font-variant-numeric:tabular-nums;font-size:11px;opacity:.65;min-width:30px}
.zk-media .zk-media-open{display:inline-flex;align-items:center;justify-content:center;width:26px;height:26px;border-radius:6px;color:inherit;opacity:.6}
.zk-media .zk-media-open:hover{opacity:1;background:rgba(255,255,255,.08)}
.zk-inline-ref{display:inline-flex;align-items:center;gap:3px;width:auto;height:18px;padding:0 5px;border-radius:4px;background:color-mix(in srgb,var(--colour-text,#ececec) 10%,transparent);color:var(--colour-thinking-purple,#ad7bf9);vertical-align:-3px;text-decoration:none;margin:0 1px;font-size:12px;line-height:1}
.zk-inline-ref .zk-icon{flex:0 0 11px}
.zk-ref-label{max-width:180px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.zk-inline-ref:hover{background:rgba(255,255,255,.14)}
.zk-attachments{display:flex;flex-wrap:wrap;align-items:flex-start;gap:.4rem;margin:.4rem 0 .2rem}
.zk-media-row{display:block;margin:.35rem 0}
.zk-media-row .zk-media{display:inline-flex}
.zk-media-row .zk-fig{margin:0}
.zk-fig{display:block;margin:0;max-width:min(100%,460px)}
.zk-fig img{display:block;max-width:100%;max-height:min(52vh,420px);width:auto;height:auto;object-fit:contain;border-radius:10px;border:1px solid color-mix(in srgb,var(--colour-text,#ececec) 12%,transparent);cursor:zoom-in}
.zk-lightbox{position:fixed;inset:0;z-index:2147483000;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,.86);padding:24px;cursor:zoom-out}
.zk-lightbox-x{position:fixed;top:calc(14px + env(safe-area-inset-top));right:max(14px,env(safe-area-inset-right));width:40px;height:40px;border-radius:50%;border:1px solid rgba(255,255,255,.22);background:rgba(24,24,32,.92);color:#fff;display:flex;align-items:center;justify-content:center;cursor:pointer;z-index:2147483001}
.zk-lightbox-x:focus-visible{outline:2px solid var(--colour-purple-500,#8b5cf6);outline-offset:2px}
.zk-lightbox img{max-width:min(94vw,1400px);max-height:88vh;object-fit:contain;border-radius:12px}
@media (prefers-reduced-motion:reduce){.zk-root *{animation:none!important;transition:none!important}}
`;
