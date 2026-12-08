// JanitorKit features: composer attach, attachment chips, inline rendering,
// drag & drop, paste, Zen quick sheet, proxy-editor route harness, diagnostics.

import { get, patch, logDiag, redactedDiagnostics } from './settings.js';
import { bridgeBase, upload, ensureToken, verifyAndLearn, forgetBridge, health, routePreview, testChat, refreshCapabilities } from './bridge.js';
import { composer, editorText, insertAtCaret, replaceInEditor, messageRows, $, $$, schedule, isChatPage, setInputValue } from './dom.js';
import { button, el, modal, root, svgIcon, toast } from './ui.js';

export type Kind = 'image' | 'audio' | 'file' | 'doc';
type State = 'uploading' | 'ready' | 'failed';
interface Attachment {
  id: string; kind: Kind; name: string; mime: string; size: number;
  state: State; file?: File; remoteUrl?: string; markdown?: string; error?: string;
  previewUrl?: string;
}

const attachments = new Map<string, Attachment>();
const byMarkdown = new Map<string, string>(); // markdown -> attachment id
let lastFailure: any = null;
const netJournal: any[] = [];
let composerMounted = false;
let actionsWrap: HTMLElement | null = null;
let fallbackEl: HTMLElement | null = null;
let harness: HTMLElement | null = null;

const IMG_RE = /!\[([^\]]*)\]\((https?:\/\/[^)\s]+)\)/g;
const AUDIO_RE = /\[audio(?::([^\]]*))?\]\((https?:\/\/[^)\s]+)\)/g;
const FILE_RE = /\[file(?::([^\]]*))?\]\((https?:\/\/[^)\s]+)\)/g;
const IMG_EXT = /\.(png|jpe?g|webp|gif)(\?|$)/i;
const AUDIO_EXT = /\.(mp3|wav|ogg|opus|m4a|flac)(\?|$)/i;
const FILE_EXT = /\.(pdf|txt|md|docx?|csv|json|epub)(\?|$)/i;

// Readable text documents are read in the browser and injected as inline
// text (wrapped), so they need no bridge upload and survive on vanilla
// JanitorAI. Byte cap is generous; the character cap is the one that matters:
// ~4M chars of English is roughly 1M tokens (a 1M-token context), and bigger
// documents would just fail in providers with smaller contexts.
const TEXT_EXT = /\.(txt|text|md|markdown|mdx|csv|tsv|json|jsonl|ndjson|ya?ml|xml|html?|log|ini|toml|cfg|conf|env|py|ipynb|js|mjs|cjs|ts|tsx|jsx|rs|go|rb|php|java|kt|kts|c|h|cc|cpp|cxx|hpp|cs|swift|lua|sh|bash|zsh|fish|ps1|bat|sql|r|pl|pm|tex|srt|vtt|nfo)$/i;
const TEXT_ACCEPT = '.txt,.text,.md,.markdown,.mdx,.csv,.tsv,.json,.jsonl,.yaml,.yml,.xml,.html,.htm,.log,.ini,.toml,.cfg,.conf,.env,.py,.ipynb,.js,.mjs,.cjs,.ts,.tsx,.jsx,.rs,.go,.rb,.php,.java,.kt,.c,.h,.cc,.cpp,.cxx,.hpp,.cs,.swift,.lua,.sh,.bash,.zsh,.fish,.ps1,.bat,.sql,.r,.pl,.tex,.srt,.vtt';
const DOC_MAX_BYTES = 10 * 1024 * 1024;
const DOC_MAX_CHARS = 4_000_000;
const DOC_OPEN = '<<<BEGIN DOCUMENT>>>';
const DOC_CLOSE = '<<<END DOCUMENT>>>';
const DOC_RE = /\[\[Attached document: ([^\]\n]+)\]\]\n<<<BEGIN DOCUMENT>>>\n([\s\S]*?)\n<<<END DOCUMENT>>>/g;

function uid(): string {
  try { return crypto.randomUUID(); } catch { return 'a' + Date.now().toString(36) + Math.random().toString(36).slice(2, 7); }
}

function safeName(name: string): string {
  return (name || 'file').replace(/[\[\](){}<>]/g, '').slice(0, 60) || 'file';
}

function isTextDoc(file: File): boolean {
  const name = String(file.name || '');
  if (/^(dockerfile|makefile|readme|license|notice|changelog)(\.[a-z0-9]+)?$/i.test(name)) return true;
  if (/^(image|audio|video)\//i.test(file.type || '')) return false;
  if (/^text\//i.test(file.type || '')) return true;
  if (/^application\/(json|ld\+json|xml|x-yaml|yaml|x-ndjson)$/i.test(file.type || '')) return true;
  return TEXT_EXT.test(name);
}

function kindForFile(file: File): Kind {
  if (/^image\//i.test(file.type) || IMG_EXT.test(file.name)) return 'image';
  if (/^audio\//i.test(file.type) || AUDIO_EXT.test(file.name)) return 'audio';
  if (isTextDoc(file)) return 'doc';
  return 'file';
}

function kindEnabled(kind: Kind): boolean {
  if (kind === 'image' || kind === 'doc') return true;
  return !!get().kinds[kind];
}

function kindLabel(kind: Kind): string {
  return kind === 'image' ? 'image' : kind === 'audio' ? 'audio' : kind === 'doc' ? 'text file' : 'file';
}

// ---------------------------------------------------------------------------
// Composer UI: attach button, Zen settings button, chips strip
// ---------------------------------------------------------------------------
export function ensureComposerUi(): void {
  if (!isChatPage()) { removeComposerUi(); return; }
  const c = composer();
  if (!c.row || !c.inner) { maybeFallback(); return; }
  if (!actionsWrap || !actionsWrap.isConnected) {
    const wrap = el('div', 'zk-composer-actions');
    wrap.setAttribute('data-zen', 'composer-actions');
    const attach = button('', { icon: 'paperclip', title: 'Attach image, audio or file', kind: 'ghost' });
    attach.classList.add('zk-attach');
    attach.setAttribute('aria-label', 'Attach file');
    attach.addEventListener('click', () => pickFiles());
    const dot = el('span', 'zk-dot');
    attach.appendChild(dot);
    const zen = button('', { icon: 'sparkle', title: 'Zen settings and diagnostics', kind: 'ghost' });
    zen.addEventListener('click', openZenSheet);
    wrap.append(attach, zen);
    const leftHost = c.left || c.row;
    leftHost.insertBefore(wrap, leftHost.firstChild);
    actionsWrap = wrap;
    composerMounted = true;
    updateBridgeDot();
    removeFallback();
    logDiag('ui', 'info', 'composer actions mounted');
  } else {
    composerMounted = true;
  }
  const editorEl: any = c.editor;
  if (editorEl && !editorEl.__zkChipsBound) {
    editorEl.__zkChipsBound = true;
    editorEl.addEventListener('input', () => schedule(renderChips, 120));
  }
  ensureChipsHost(c.inner);
  renderChips();
}

function ensureChipsHost(inner: HTMLElement): HTMLElement {
  let host = inner.querySelector(':scope > .zk-chips') as HTMLElement | null;
  if (!host) {
    host = el('div', 'zk-chips');
    host.setAttribute('data-zen', 'chips');
    const editor = inner.querySelector('textarea,[contenteditable="true"],.ql-editor');
    if (editor) inner.insertBefore(host, editor); else inner.appendChild(host);
  }
  return host;
}

export function setBridgeDot(mode: 'ok' | 'warn' | 'off'): void {
  const dot = document.querySelector('.zk-attach .zk-dot');
  if (!dot) return;
  dot.classList.toggle('ok', mode === 'ok');
  dot.classList.toggle('warn', mode === 'warn');
}

function updateBridgeDot(): void {
  const s = get();
  setBridgeDot(!s.bridge.base ? 'off' : s.bridge.version ? 'ok' : 'warn');
}

function removeComposerUi(): void {
  actionsWrap?.remove();
  actionsWrap = null;
  $('[data-zen="chips"]')?.remove();
  composerMounted = false;
}

export function resetAttachments(): void {
  for (const rec of attachments.values()) {
    if (rec.previewUrl) { try { URL.revokeObjectURL(rec.previewUrl); } catch { /* ignore */ } }
  }
  attachments.clear();
  byMarkdown.clear();
  for (const url of imageBlob.values()) { try { URL.revokeObjectURL(url); } catch { /* ignore */ } }
  imageBlob.clear();
  blobBytes = 0;
  lastFailure = null;
}

function maybeFallback(): void {
  if (fallbackEl || !isChatPage()) return;
  window.setTimeout(() => {
    if (composerMounted || !isChatPage()) return;
    if (fallbackEl) return;
    fallbackEl = el('div', 'zk-fallback');
    const attach = button('Attach', { icon: 'paperclip', kind: 'primary', title: 'Attach file', onClick: pickFiles });
    const zen = button('Zen', { icon: 'sparkle', kind: 'ghost', title: 'Zen settings', onClick: openZenSheet });
    fallbackEl.append(attach, zen);
    root().appendChild(fallbackEl);
    logDiag('ui', 'warn', 'composer not found, using floating fallback');
  }, 4000);
}

function removeFallback(): void {
  fallbackEl?.remove();
  fallbackEl = null;
}

// ---------------------------------------------------------------------------
// File selection / attach flow
// ---------------------------------------------------------------------------
let fileInput: HTMLInputElement | null = null;
function pickFiles(): void {
  ensureToken().catch(() => { /* bridge may be offline; upload will explain */ });
  if (!fileInput) {
    fileInput = document.createElement('input');
    fileInput.type = 'file';
    fileInput.multiple = true;
    fileInput.style.display = 'none';
    document.body.appendChild(fileInput);
    fileInput.addEventListener('change', () => {
      const files = Array.from(fileInput?.files || []);
      if (fileInput) fileInput.value = '';
      if (files.length) attachFiles(files);
    });
  }
  const caps = get().caps?.features || {};
  const accepts: string[] = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'];
  if (caps.audio || get().kinds.audio) accepts.push('audio/wav', 'audio/x-wav', 'audio/mpeg');
  if (caps.files || get().kinds.file) accepts.push('application/pdf');
  // Readable text documents are a local, always-available intake path.
  accepts.push(TEXT_ACCEPT);
  fileInput.accept = accepts.join(',');
  fileInput.click();
}

export async function attachFiles(files: File[]): Promise<void> {
  const list = files.filter(Boolean);
  if (!list.length) return;
  const needsBridge = list.some((f) => kindForFile(f) !== 'doc');
  if (needsBridge && !bridgeBase()) {
    toast('Zen bridge not configured yet. Open a chat once (it learns the bridge), or set it in Zen settings.', 'warn');
    return;
  }
  for (const file of list) {
    const kind = kindForFile(file);
    if (!kindEnabled(kind)) {
      toast(`${kindLabel(kind)} attachments are not supported by this bridge yet.`, 'warn');
      continue;
    }
    if (kind === 'doc') { await attachDoc(file); continue; }
    const rec: Attachment = {
      id: uid(), kind, name: safeName(file.name), mime: file.type || '', size: file.size,
      state: 'uploading', file,
    };
    if (kind === 'image') { try { rec.previewUrl = URL.createObjectURL(file); } catch { /* ignore */ } }
    attachments.set(rec.id, rec);
    renderChips();
    doUpload(rec);
  }
}

function fileText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(String(fr.result ?? ''));
    fr.onerror = () => reject(new Error('FILE_READ'));
    fr.readAsText(file);
  });
}

function docBlock(name: string, text: string): string {
  const body = text.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').replace(/\s+$/, '');
  return `[[Attached document: ${name}]]\n${DOC_OPEN}\n${body}\n${DOC_CLOSE}`;
}

async function attachDoc(file: File): Promise<void> {
  const name = safeName(file.name || 'document.txt');
  try {
    if (file.size > DOC_MAX_BYTES) {
      toast(`"${name}" is too large for inline text (max 10 MB).`, 'error');
      return;
    }
    const raw = await fileText(file);
    if (raw.length > DOC_MAX_CHARS) {
      toast(`"${name}" has too much text (max ${(DOC_MAX_CHARS / 1_000_000).toFixed(0)}M characters ≈ 1M tokens).`, 'error');
      return;
    }
    if (!raw.trim()) { toast(`"${name}" is empty.`, 'warn'); return; }
    const markdown = docBlock(name, raw);
    if (!insertAtCaret(markdown + '\n')) {
      toast('Could not insert the document into the composer.', 'error');
      return;
    }
    const rec: Attachment = {
      id: uid(), kind: 'doc', name, mime: file.type || 'text/plain',
      size: file.size, state: 'ready', markdown,
    };
    attachments.set(rec.id, rec);
    byMarkdown.set(markdown, rec.id);
    renderChips();
    logDiag('attach', 'info', `attached ${name} as inline text`, { chars: raw.length });
  } catch (e: any) {
    const code = String(e && e.message || e);
    logDiag('attach', 'error', 'text document attach failed: ' + code, { name });
    toast(`Could not read "${name}" (${code}).`, 'error');
  }
}

async function doUpload(rec: Attachment): Promise<void> {
  rec.state = 'uploading';
  rec.error = undefined;
  renderChips();
  try {
    const file = rec.file;
    if (!file) throw new Error('NO_FILE');
    const res = await upload(file);
    if (!attachments.has(rec.id)) return; // removed while the upload was in flight
    rec.state = 'ready';
    rec.remoteUrl = res.url;
    rec.markdown = tokenFor(rec, res.url);
    byMarkdown.set(rec.markdown, rec.id);
    const ok = insertAtCaret(rec.markdown + (rec.kind === 'image' ? '\n' : ''));
    if (!ok) throw new Error('NO_EDITOR');
    logDiag('attach', 'info', `attached ${rec.name} -> ${res.url}`, { kind: rec.kind, size: rec.size });
  } catch (e: any) {
    rec.state = 'failed';
    const code = String(e && e.message || e);
    rec.error = code;
    logDiag('attach', 'error', 'upload failed: ' + code, { name: rec.name, kind: rec.kind });
    if (code === 'BAD_TOKEN') toast('The bridge rejected the upload token. Send one normal chat message to re-bind, then retry.', 'warn', 5200);
    else if (code === 'NO_BRIDGE') toast('Zen bridge is not learned yet. Send one chat message so it can be discovered.', 'warn');
    else if (code === 'TOO_BIG') toast(`"${rec.name}" is larger than the bridge upload limit.`, 'error');
    else if (code === 'Timeout') toast('Upload timed out. Check that the bridge/tunnel is reachable.', 'error');
    else toast(`Could not attach "${rec.name}" (${code}).`, 'error');
  }
  renderChips();
}

function tokenFor(rec: Attachment, url: string): string {
  if (rec.kind === 'image') return `![${rec.name}](${url})`;
  if (rec.kind === 'audio') return `[audio:${rec.name}](${url})`;
  if (rec.kind === 'doc') return ''; // documents are inserted as inline text, never uploaded
  return `[file:${rec.name}](${url})`;
}

// ---------------------------------------------------------------------------
// Chips: derived from markdown already in the editor (source of truth) plus
// pending/failed records that have no markdown yet.
// ---------------------------------------------------------------------------
interface RenderedToken { kind: Kind; name: string; url: string; markdown: string }

function scanTokens(text: string): RenderedToken[] {
  const out: RenderedToken[] = [];
  for (const re of [IMG_RE, AUDIO_RE, FILE_RE, DOC_RE]) re.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = IMG_RE.exec(text))) out.push({ kind: 'image', name: m[1] || 'image', url: m[2], markdown: m[0] });
  while ((m = AUDIO_RE.exec(text))) out.push({ kind: 'audio', name: m[1] || 'audio file', url: m[2], markdown: m[0] });
  while ((m = FILE_RE.exec(text))) out.push({ kind: 'file', name: m[1] || 'file', url: m[2], markdown: m[0] });
  while ((m = DOC_RE.exec(text))) out.push({ kind: 'doc', name: m[1] || 'document', url: '', markdown: m[0] });
  return out;
}

function adoptToken(t: RenderedToken): Attachment {
  for (const rec of attachments.values()) {
    if (t.kind === 'doc') {
      if (rec.kind === 'doc' && rec.markdown === t.markdown) return rec;
    } else if (rec.remoteUrl === t.url) return rec;
  }
  if (t.kind === 'doc') {
    // The user may have edited inside the block; keep the chip attached by
    // name and follow the current block so removal still cleans it up.
    for (const rec of attachments.values()) {
      if (rec.kind === 'doc' && rec.name === t.name) {
        rec.markdown = t.markdown;
        return rec;
      }
    }
  }
  const rec: Attachment = { id: uid(), kind: t.kind, name: t.name, mime: '', size: 0, state: 'ready', remoteUrl: t.url || undefined, markdown: t.markdown };
  attachments.set(rec.id, rec);
  byMarkdown.set(t.markdown, rec.id);
  return rec;
}

export function renderChips(): void {
  const c = composer();
  if (!c.inner) return;
  const host = ensureChipsHost(c.inner);
  if (!host.getAttribute('aria-live')) {
    host.setAttribute('aria-live', 'polite');
    host.setAttribute('role', 'list');
  }
  const text = editorText();
  const tokens = scanTokens(text);
  const urlsInText = new Set(tokens.filter((t) => t.url).map((t) => t.url));
  const docNamesInText = new Set(tokens.filter((t) => t.kind === 'doc').map((t) => t.name));
  const inMessage = (rec: Attachment): boolean => rec.kind === 'doc'
    ? docNamesInText.has(rec.name)
    : !!rec.remoteUrl && urlsInText.has(rec.remoteUrl);
  // prune stale ready records whose markdown was removed from the editor
  for (const rec of Array.from(attachments.values())) {
    if (rec.state === 'ready' && !inMessage(rec)) {
      attachments.delete(rec.id);
      if (rec.markdown) byMarkdown.delete(rec.markdown);
    }
  }
  const pending = Array.from(attachments.values()).filter((r) => !inMessage(r));
  const items: Attachment[] = [...tokens.map(adoptToken), ...pending];
  const sig = items.map((r) => [r.id, r.kind, r.name, r.state, r.remoteUrl || ''].join('|')).join(';');
  if (host.dataset.zkSig === sig) return;
  host.dataset.zkSig = sig;
  host.classList.toggle('zk-has', items.length > 0);
  host.textContent = '';
  for (const rec of items) {
    const chip = chipEl(rec);
    chip.setAttribute('role', 'listitem');
    host.appendChild(chip);
  }
}

function chipEl(rec: Attachment): HTMLElement {
  const chip = el('div', 'zk-chip zk-' + rec.state);
  chip.setAttribute('data-zen', 'chip');
  chip.dataset.id = rec.id;
  if (rec.kind === 'image' && (rec.previewUrl || rec.remoteUrl)) {
    chip.appendChild(chipImage(rec));
  } else chip.appendChild(iconBox(rec.kind));
  const meta = el('div', 'zk-chip-meta');
  meta.append(el('span', 'zk-chip-name', rec.name));
  const stateText = rec.kind === 'doc'
    ? 'Inline text'
    : rec.state === 'uploading' ? 'Uploading…' : rec.state === 'failed' ? 'Failed — retry' : 'Ready';
  meta.append(el('span', 'zk-chip-state', stateText));
  chip.appendChild(meta);
  if (rec.state === 'failed') {
    const retry = el('button', 'zk-chip-retry') as HTMLButtonElement;
    retry.type = 'button';
    retry.title = 'Retry upload';
    retry.setAttribute('aria-label', 'Retry upload');
    retry.innerHTML = svgIcon('retry', 14);
    retry.addEventListener('click', () => { if (rec.file) doUpload(rec); });
    chip.appendChild(retry);
  }
  const x = el('button', 'zk-chip-x') as HTMLButtonElement;
  x.type = 'button';
  x.title = 'Remove attachment';
  x.setAttribute('aria-label', 'Remove ' + rec.name);
  x.innerHTML = svgIcon('x', 14);
  x.addEventListener('click', () => removeAttachment(rec));
  chip.appendChild(x);
  return chip;
}

/**
 * Thumbnail for an image chip. A freshly uploaded file has a local
 * `previewUrl`; a chip re-adopted from pasted markdown (cut/paste) only has
 * the remote URL, so fetch it through the bridge (ngrok needs the GM header)
 * and cache it exactly like inline message images.
 */
function chipImage(rec: Attachment): HTMLElement {
  const img = document.createElement('img');
  img.alt = '';
  img.loading = 'lazy';
  const fallback = () => { img.replaceWith(iconBox(rec.kind)); };
  img.addEventListener('error', fallback, { once: true });
  if (rec.previewUrl) { img.src = rec.previewUrl; return img; }
  const url = rec.remoteUrl || '';
  if (!url) { fallback(); return img; }
  const cached = imageBlob.get(url);
  if (cached) { rec.previewUrl = cached; img.src = cached; return img; }
  const isBridge = !!bridgeBase() && url.startsWith(bridgeBase());
  if (!isBridge) { img.src = url; return img; }
  import('./gm.js').then(({ gmBytes }) => gmBytes(url).then((r) => {
    if (!r.bytes || r.status !== 200) throw new Error('fetch failed');
    const ct = r.headers['content-type'] || 'image/png';
    if (!/^image\//i.test(ct)) throw new Error('not an image');
    const blobUrl = URL.createObjectURL(new Blob([r.bytes], { type: ct }));
    rememberImageBlob(url, blobUrl, r.bytes.byteLength);
    rec.previewUrl = blobUrl;
    img.src = blobUrl;
  }).catch(() => fallback())).catch(() => fallback());
  return img;
}

function rememberImageBlob(url: string, blobUrl: string, bytes: number): void {
  imageBlob.set(url, blobUrl);
  blobBytes += bytes;
  while (imageBlob.size > 12 || blobBytes > MAX_BLOB_BYTES) {
    const first = imageBlob.keys().next().value as string;
    try { URL.revokeObjectURL(imageBlob.get(first) as string); } catch { /* ignore */ }
    imageBlob.delete(first);
    blobBytes = Math.max(0, blobBytes - 1);
  }
}

function iconBox(kind: Kind): HTMLElement {
  const box = el('span', 'zk-chip-icon');
  box.innerHTML = svgIcon(kind === 'audio' ? 'audio' : kind === 'file' ? 'file' : 'image', 16);
  return box;
}

function removeAttachment(rec: Attachment): void {
  let block = rec.markdown || '';
  if (rec.kind === 'doc') {
    // Re-scan so edits inside the document don't defeat removal.
    const text = editorText();
    DOC_RE.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = DOC_RE.exec(text))) {
      if ((m[1] || '') === rec.name) { block = m[0]; break; }
    }
  }
  if (block) replaceInEditor(block, '');
  if (rec.previewUrl) { try { URL.revokeObjectURL(rec.previewUrl); } catch { /* ignore */ } }
  attachments.delete(rec.id);
  if (rec.markdown) byMarkdown.delete(rec.markdown);
  renderChips();
}

// ---------------------------------------------------------------------------
// Paste / drag & drop
// ---------------------------------------------------------------------------
export function bindPaste(): void {
  document.addEventListener('paste', (e: ClipboardEvent) => {
    if (!isChatPage()) return;
    const c = composer();
    const target = e.target as Node | null;
    if (!c.editor || !target) return;
    if (!(target === c.editor || c.editor.contains(target))) return;
    const dt = e.clipboardData;
    if (!dt) return;
    const files = Array.from(dt.files || []).filter((f) => /^(image|audio)\//i.test(f.type || '') || isTextDoc(f));
    if (!files.length) return;
    e.preventDefault();
    attachFiles(files);
  }, true);
}

let dragDepth = 0;
export function bindDragDrop(): void {
  const styleId = 'zk-drop-style';
  if (!document.getElementById(styleId)) {
    const st = document.createElement('style');
    st.id = styleId;
    st.textContent = '.zk-drop-active{outline:2px dashed var(--colour-purple-500,#8b5cf6)!important;outline-offset:3px;border-radius:.6rem}.zk-drag-hint{position:fixed;left:50%;top:14px;transform:translateX(-50%);z-index:2147482500;padding:.5rem .9rem;border-radius:999px;background:var(--colour-surface-elevated-secondary,#212121);border:1px solid var(--colour-purple-500,#8b5cf6);font-size:.78rem;color:var(--colour-text,#ececec);pointer-events:none}';
    document.head.appendChild(st);
  }
  const isDroppable = (e: DragEvent) => {
    const types = e.dataTransfer ? Array.from(e.dataTransfer.types) : [];
    return types.includes('Files') || types.includes('text/uri-list');
  };
  const hint = (show: boolean) => {
    let h = document.getElementById('zk-drag-hint');
    if (show && !h) {
      h = el('div', 'zk-drag-hint', 'Drop to attach');
      h.id = 'zk-drag-hint';
      root().appendChild(h);
      composer().inner?.classList.add('zk-drop-active');
    }
    if (!show && h) {
      h.remove();
      composer().inner?.classList.remove('zk-drop-active');
    }
  };
  document.addEventListener('dragenter', (e) => {
    if (!isChatPage() || !isDroppable(e)) return;
    dragDepth++; hint(true);
  });
  document.addEventListener('dragover', (e) => {
    if (!isChatPage() || !isDroppable(e)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
  });
  document.addEventListener('dragleave', () => {
    if (dragDepth > 0) dragDepth--;
    if (dragDepth === 0) hint(false);
  });
  document.addEventListener('drop', (e) => {
    dragDepth = 0; hint(false);
    if (!isChatPage()) return;
    const dt = e.dataTransfer;
    if (!dt) return;
    const files = Array.from(dt.files || []).filter((f) => /^(image|audio|application\/pdf|text\/)/i.test(f.type || '') || FILE_EXT.test(f.name) || TEXT_EXT.test(f.name));
    let uri = '';
    try { uri = (dt.getData('text/uri-list') || dt.getData('text/plain') || '').trim().split(/\s+/)[0] || ''; } catch { /* ignore */ }
    if (!files.length && !/^https?:\/\//i.test(uri)) return;
    e.preventDefault();
    if (files.length) { attachFiles(files); return; }
    if (IMG_EXT.test(uri)) insertAtCaret(`![${safeName(decodeURIComponent(uri.split('/').pop() || 'image').split('?')[0])}](${uri})\n`);
    else toast('Only image links can be attached by drop.', 'warn');
  });
}

// ---------------------------------------------------------------------------
// Inline rendering of attachments in messages
// ---------------------------------------------------------------------------
const imageBlob = new Map<string, string>();
let blobBytes = 0;
const MAX_BLOB_BYTES = 24 * 1024 * 1024;
const MAX_ROWS = 12;

export function scanMessages(): void {
  if (!get().ui.previews) return;
  if (!isChatPage()) return;
  for (const row of messageRows()) {
    const body = row.querySelector('[class*="_messageBody_"]') || row;
    fillRow(body as HTMLElement);
  }
}

function fillRow(body: HTMLElement): void {
  const anchors = $$<HTMLAnchorElement>('a[href]', body);
  let count = body.querySelectorAll('.zk-fig,.zk-media').length;
  for (const a of anchors) {
    if (count >= MAX_ROWS) break;
    if (a.dataset.zkDone) continue;
    if (a.closest('.zk-fig,.zk-media,.zk-media-row')) continue;
    const href = a.href || a.getAttribute('href') || '';
    if (!/^https?:\/\//i.test(href)) continue;
    let node: HTMLElement | null = null;
    if (IMG_EXT.test(href) && href.length < 2000) {
      node = buildImage(a, href);
    } else if (AUDIO_EXT.test(href)) {
      node = buildCard(a, 'audio', href);
    } else if (FILE_EXT.test(href)) {
      node = buildCard(a, 'file', href);
    }
    if (!node) continue;
    a.dataset.zkDone = '1';
    // Keep a small inline reference where the link was, then put that link's
    // media directly below it. One shared tray used to collect every image at
    // the first link's position, which made long multi-image messages render
    // all pictures near the top.
    const kind = node.classList.contains('zk-fig') ? 'image' : (node.querySelector('.zk-media-play') ? 'audio' : 'file');
    const originalText = (a.textContent || '').trim();
    a.dataset.zkText = originalText;
    a.classList.add('zk-inline-ref');
    a.innerHTML = svgIcon(kind === 'image' ? 'image' : kind === 'audio' ? 'audio' : 'file', 11)
      + (originalText ? '<span class="zk-ref-label">' + escapeHtml(originalText) + '</span>' : '');
    a.title = (kind === 'image' ? 'image' : kind) + ' attachment' + (originalText ? ': ' + originalText : '');
    const row = el('div', 'zk-media-row');
    row.setAttribute('data-zen', 'media');
    row.appendChild(node);
    a.insertAdjacentElement('afterend', row);
    count += 1;
  }
}

function buildImage(anchor: HTMLAnchorElement, url: string): HTMLElement {
  const fig = el('figure', 'zk-fig');
  fig.dataset.zkUrl = url;
  const img = document.createElement('img');
  img.alt = anchor.textContent || 'image';
  img.loading = 'lazy';
  img.referrerPolicy = 'no-referrer';
  const fail = () => {
    const row = fig.parentElement;
    fig.remove();
    if (row && row.classList.contains('zk-media-row')) row.remove();
    anchor.style.display = '';
    anchor.classList.remove('zk-inline-ref');
    anchor.textContent = anchor.dataset.zkText || 'image';
    anchor.dataset.zkDone = '2';
  };
  img.addEventListener('error', fail, { once: true });
  img.addEventListener('click', () => openLightbox(img.src || url));
  fig.appendChild(img);
  const isBridge = bridgeBase() && url.startsWith(bridgeBase());
  if (isBridge) loadBridgeImage(url, img, fail); else img.src = url;
  return fig;
}

function loadBridgeImage(url: string, img: HTMLImageElement, onFail: () => void): void {
  const cached = imageBlob.get(url);
  if (cached) { img.src = cached; return; }
  import('./gm.js').then(({ gmBytes }) => gmBytes(url).then((r) => {
    if (!r.bytes || r.status !== 200) throw new Error('fetch failed');
    const ct = r.headers['content-type'] || 'image/png';
    if (!/^image\//i.test(ct)) throw new Error('not an image');
    const blobUrl = URL.createObjectURL(new Blob([r.bytes], { type: ct }));
    rememberImageBlob(url, blobUrl, r.bytes.byteLength);
    img.src = blobUrl;
  }).catch(() => onFail())).catch(() => onFail());
}

function buildCard(anchor: HTMLAnchorElement, kind: 'audio' | 'file', url: string): HTMLElement {
  const card = el('div', 'zk-media');
  card.dataset.zkUrl = url;
  const icon = el('span', 'zk-media-icon');
  icon.innerHTML = svgIcon(kind === 'audio' ? 'audio' : 'file', 16);
  const meta = el('div', 'zk-media-meta');
  const name = decodeURIComponent((url.split('/').pop() || kind).split('?')[0]);
  meta.append(el('span', 'zk-media-name', name));
  const ext = (url.split('?')[0].split('.').pop() || '').toLowerCase();
  if (kind === 'audio') meta.append(el('span', 'zk-media-kind', '.' + ext));
  if (kind === 'audio') {
    const play = el('button', 'zk-media-play') as HTMLButtonElement;
    play.type = 'button';
    play.title = 'Play attachment';
    play.setAttribute('aria-label', 'Play ' + name);
    play.innerHTML = svgIcon('play', 12);
    const time = el('span', 'zk-media-time', '0:00');
    const audio = document.createElement('audio');
    audio.preload = 'none';
    audio.src = url;
    const fmt = (n: number) => {
      if (!isFinite(n) || n < 0) return '0:00';
      const m = Math.floor(n / 60); const sec = Math.floor(n % 60);
      return m + ':' + String(sec).padStart(2, '0');
    };
    let loading = false;
    play.addEventListener('click', async () => {
      if (loading) return;
      loading = true;
      try {
        if (!audio.src || audio.error) audio.src = url;
        if (audio.paused) { await audio.play(); play.innerHTML = svgIcon('pause', 12); }
        else { audio.pause(); play.innerHTML = svgIcon('play', 12); }
      } catch {
        const isBridge = bridgeBase() && url.startsWith(bridgeBase());
        if (isBridge) {
          try {
            const { gmBytes } = await import('./gm.js');
            const r = await gmBytes(url);
            if (r.bytes) { audio.src = URL.createObjectURL(new Blob([r.bytes], { type: r.headers['content-type'] || 'audio/mpeg' })); await audio.play(); play.innerHTML = svgIcon('pause', 12); return; }
          } catch { /* fall through */ }
        }
        toast('Could not play this audio attachment', 'warn');
      } finally { loading = false; }
    });
    audio.addEventListener('pause', () => { play.innerHTML = svgIcon('play', 12); });
    audio.addEventListener('ended', () => { play.innerHTML = svgIcon('play', 12); audio.currentTime = 0; });
    audio.addEventListener('loadedmetadata', () => { time.textContent = fmt(audio.duration); });
    card.append(icon, meta, play, time);
  } else {
    const open = el('a', 'zk-media-open') as HTMLAnchorElement;
    open.href = url; open.target = '_blank'; open.rel = 'noopener noreferrer nofollow';
    open.title = 'Open attachment';
    open.setAttribute('aria-label', 'Open ' + name);
    open.innerHTML = svgIcon('external', 15);
    open.addEventListener('click', (e) => e.stopPropagation());
    card.append(icon, meta, open);
  }
  return card;
}

function openLightbox(src: string): void {
  const previous = document.activeElement as HTMLElement | null;
  const lb = el('div', 'zk-lightbox');
  lb.setAttribute('role', 'dialog');
  lb.setAttribute('aria-modal', 'true');
  lb.setAttribute('aria-label', 'Image preview');
  const img = document.createElement('img');
  img.src = src; img.alt = 'Attachment preview';
  const closeBtn = el('button', 'zk-lightbox-x') as HTMLButtonElement;
  closeBtn.type = 'button';
  closeBtn.setAttribute('aria-label', 'Close image preview');
  closeBtn.innerHTML = svgIcon('x', 18);
  const close = () => {
    lb.remove();
    document.removeEventListener('keydown', onKey, true);
    previous?.focus?.();
  };
  const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') close(); };
  lb.addEventListener('click', (e) => { if (e.target === lb || e.target === img || e.target === closeBtn) close(); });
  document.addEventListener('keydown', onKey, true);
  lb.append(img, closeBtn);
  root().appendChild(lb);
  closeBtn.focus();
}

// ---------------------------------------------------------------------------
// Zen quick sheet
// ---------------------------------------------------------------------------
let sheetClose: (() => void) | null = null;
let modalClose: (() => void) | null = null;

export function openZenSheet(): void {
  const s = get();
  const body = el('div', 'zk-sheet');
  const status = el('div', 'zk-row');
  const statusMain = el('div', 'zk-row-main');
  const dot = el('span', 'zk-tag');
  const label = el('span', 'zk-small zk-muted', s.bridge.base ? s.bridge.base.replace(/^https?:\/\//, '') : 'No bridge learned yet');
  const mainText = el('div', '', 'Bridge connection');
  statusMain.append(mainText, label);
  dot.innerHTML = s.bridge.base ? 'configured' : 'not learned';
  status.append(statusMain, dot);
  body.appendChild(status);

  // Manual bridge entry / recovery. Auto-learn is the happy path, but the
  // device must always be recoverable if the page tap is blocked by CSP or a
  // learned URL goes bad.
  const setup = el('div', 'zk-field');
  setup.append(el('label', 'zk-small zk-muted',
    s.bridge.base ? 'Bridge URL (manual override)' : 'Bridge URL — set this up once on this device'));
  const baseInput = el('input', 'zk-input') as HTMLInputElement;
  baseInput.type = 'url';
  baseInput.value = s.bridge.base || '';
  baseInput.placeholder = 'https://your-tunnel.ngrok-free.dev';
  baseInput.autocomplete = 'off';
  baseInput.spellcheck = false;
  baseInput.setAttribute('aria-label', 'Zen bridge URL');
  const saveBtn = button('Save & verify', { kind: 'primary', onClick: async () => {
    const v = (baseInput.value || '').trim();
    if (!v) { toast('Enter the bridge URL (the same tunnel origin JanitorAI uses).', 'warn'); return; }
    if (!/^https?:\/\//i.test(v)) { toast('The bridge URL must start with http:// or https://', 'warn'); return; }
    saveBtn.disabled = true;
    const ok = await verifyAndLearn(v.replace(/\/+$/, ''), 'manual');
    saveBtn.disabled = false;
    if (ok) {
      setBridgeDot('ok');
      toast('Bridge saved and verified', 'info');
      sheetClose?.();
      openZenSheet();
    } else {
      toast('That URL did not answer like the Zen bridge (/healthz). Check the tunnel.', 'error', 6000);
    }
  } });
  const setupActions = el('div', 'zk-actions');
  setupActions.append(saveBtn, button('Forget bridge', { icon: 'x', kind: 'ghost', onClick: () => {
    forgetBridge(); toast('Bridge forgotten. Send one chat message, or enter the URL above.', 'info', 5000); sheetClose?.();
  } }));
  setup.append(baseInput, setupActions);
  body.appendChild(setup);

  const mkRow = (title: string, value: string, cls = '') => {
    const r = el('div', 'zk-row');
    const m = el('div', 'zk-row-main');
    m.append(el('span', '', title), el('span', 'zk-small zk-muted', value));
    r.append(m);
    if (cls) { const t = el('span', 'zk-tag ' + cls, cls); r.append(t); }
    body.appendChild(r);
    return r;
  };
  mkRow('Bridge version', s.bridge.version || 'unknown');
  mkRow('Upload store', s.auth.storeOpen ? 'open store (no token needed)' : s.auth.token ? 'token mode (bound)' : 'not bound yet');
  mkRow('Attachment kinds', [s.kinds.image ? 'images' : '', s.kinds.audio ? 'audio' : '', s.kinds.file ? 'files' : '', 'text docs (local)'].filter(Boolean).join(' · '));
  if (s.caps?.limits?.max_images) mkRow('Image cap per message', String(s.caps.limits.max_images));
  if (lastFailure) {
    const f = el('div', 'zk-row');
    const m = el('div', 'zk-row-main');
    m.append(el('span', '', 'Last failed chat request'), el('span', 'zk-small zk-muted', [lastFailure.status, lastFailure.slot, lastFailure.reqId].filter(Boolean).join(' · ')));
    f.append(m);
    body.appendChild(f);
  }
  const actions = el('div', 'zk-actions');
  actions.append(
    button('Test connection', { icon: 'check', kind: 'ghost', onClick: async () => {
      if (!get().bridge.base) { toast('No bridge configured yet — enter the URL above.', 'warn'); return; }
      const h = await health();
      toast(h.ok ? 'Bridge ok · v' + h.v : 'Bridge unreachable', h.ok ? 'info' : 'error');
    } }),
    button('Re-learn', { icon: 'retry', kind: 'ghost', onClick: () => {
      forgetBridge(); toast('Bridge forgotten. Send one chat message so Zen can learn it again.', 'info', 5000);
      modalClose?.();
    } }),
    button('Refresh capabilities', { icon: 'sparkle', kind: 'ghost', onClick: async () => {
      const d = await refreshCapabilities();
      toast(d ? 'Capabilities refreshed' : 'Could not refresh capabilities', d ? 'info' : 'warn');
    } }),
    button('Copy diagnostics', { icon: 'copy', kind: 'ghost', onClick: copyDiagnostics }),
    button('Capture page map', { icon: 'route', kind: 'ghost', onClick: downloadCapture }),
  );
  body.appendChild(actions);
  const manage = el('div', 'zk-field');
  const isRust = typeof s.caps?.v === 'string' && s.caps.v.startsWith('3.');
  manage.append(el('span', 'zk-small zk-muted zk-mono', isRust
    ? 'Control panel: bridge host :8082/control (loopback or SSH tunnel only)'
    : 'Control panel requires the Rust companion · Python rollback active (no panel)'));
  body.appendChild(manage);
  const footer = el('div', 'zk-small zk-muted', 'JanitorKit ' + ((typeof GM_info !== 'undefined' && GM_info?.script?.version) || 'dev') + ' · composer-first multimodal for JanitorAI');
  footer.style.marginTop = '.7rem';
  body.appendChild(footer);
  const m = modal({ title: 'Zen', body });
  modalClose = m.close;
  sheetClose = m.close;
}

export function copyDiagnostics(): void {
  const text = JSON.stringify(redactedDiagnostics(), null, 2);
  const done = () => toast('Diagnostics copied (no tokens or message text)', 'info');
  try {
    if (navigator.clipboard?.writeText) navigator.clipboard.writeText(text).then(done).catch(() => fallbackCopy(text, done));
    else fallbackCopy(text, done);
  } catch { fallbackCopy(text, done); }
}
function fallbackCopy(text: string, done: () => void): void {
  const ta = document.createElement('textarea');
  ta.value = text; ta.style.position = 'fixed'; ta.style.opacity = '0';
  document.body.appendChild(ta); ta.select();
  try { document.execCommand('copy'); done(); } catch { toast('Could not copy diagnostics', 'error'); }
  ta.remove();
}

// ---------------------------------------------------------------------------
// Route harness inside the JanitorAI proxy-config editor
// ---------------------------------------------------------------------------
export function ensureRouteHarness(): void {
  const input = $('#proxy-url') as HTMLInputElement | null;
  if (!input) { harness = null; return; }
  if (harness && harness.isConnected && (harness.closest('[class*="_editForm_"]') || harness.parentElement)) {
    if (document.contains(harness)) return;
  }
  const group = input.closest('[class*="_formGroup_"]') || input.parentElement;
  if (!group) return;
  harness?.remove();
  harness = buildHarness(input);
  group.insertAdjacentElement('afterend', harness);
  logDiag('route', 'info', 'route harness mounted in proxy editor');
}

function buildHarness(urlInput: HTMLInputElement): HTMLElement {
  const box = el('div', 'zk-harness');
  box.setAttribute('data-zen', 'route-harness');
  const head = el('div', 'zk-harness-head');
  head.innerHTML = svgIcon('route', 15) + '<span>Zen route</span>';
  const routeLine = el('div', 'zk-harness-route');
  const slot = el('span', 'zk-harness-slot', '—');
  const why = el('span', 'zk-harness-why', 'waiting for bridge');
  routeLine.append(slot, why);
  const warn = el('div', 'zk-harness-warn');
  warn.style.display = 'none';

  // Editable proxy URL path + presets straight from the bridge routing table
  // (README: /v1, /deepseek/v1, /xiaomi/v1, /custom1/v1, ...). Nothing here
  // changes the saved proxy config.
  const editor = el('div', 'zk-harness-editor');
  const field = el('label', 'zk-harness-field');
  const labelRow = el('span', 'zk-harness-label');
  labelRow.append(el('span', '', 'Proxy URL path'));
  const reset = document.createElement('button') as HTMLButtonElement;
  reset.type = 'button';
  reset.className = 'zk-harness-reset';
  reset.textContent = 'reset';
  reset.title = 'Use the path from the Proxy URL field above';
  reset.hidden = true;
  labelRow.append(reset);
  const pathInput = document.createElement('input') as HTMLInputElement;
  pathInput.type = 'text';
  pathInput.className = 'zk-input zk-harness-path';
  pathInput.spellcheck = false;
  pathInput.setAttribute('autocomplete', 'off');
  pathInput.setAttribute('aria-label', 'Proxy URL path to preview');
  pathInput.title = 'Type any path or pick a route preset. Preview-only: it does not edit your saved proxy.';
  const listId = 'zk-harness-paths-' + uid();
  const datalist = document.createElement('datalist');
  datalist.id = listId;
  pathInput.setAttribute('list', listId);
  field.append(labelRow, pathInput, datalist);
  const presetsRow = el('div', 'zk-harness-presets');
  const recos = document.createElement('details') as HTMLDetailsElement;
  recos.className = 'zk-harness-recos';
  const recosSummary = document.createElement('summary');
  recosSummary.textContent = 'Recommended proxy URLs (click to copy)';
  const recosList = el('div', 'zk-harness-reco-list');
  recos.append(recosSummary, recosList);
  editor.append(field, presetsRow, recos);

  const actions = el('div', 'zk-harness-actions');
  const refresh = button('Check route', { icon: 'retry', kind: 'ghost', onClick: () => previewNow() });
  const test = button('Test through bridge', { icon: 'check', kind: 'ghost', onClick: () => runTest() });
  test.title = 'Sends one tiny chat request through the bridge (costs a few tokens)';
  const out = el('div', 'zk-harness-out');
  out.style.display = 'none';
  actions.append(refresh, test);
  const note = el('div', 'zk-small zk-muted', 'Preset chips rewrite the Proxy URL above — click Save in JanitorAI to keep it. The path field is preview-only. Test sends one tiny real request through the bridge (costs a few tokens).');
  box.append(head, routeLine, warn, editor, actions, note, out);

  const modelInput = () => $('#proxy-model') as HTMLInputElement | null;
  const keyInput = () => $('#proxy-key') as HTMLInputElement | null;
  let dirty = false;
  let timer = 0;

  const livePath = (): string => {
    const raw = (urlInput.value || '').trim();
    if (!raw) return '/';
    try { return new URL(raw, location.href).pathname || '/'; } catch { return '/'; }
  };
  const normPath = (raw: string): string => {
    let p = String(raw || '').trim();
    if (!p) return '/';
    if (/^https?:\/\//i.test(p)) { try { p = new URL(p).pathname || '/'; } catch { /* keep text */ } }
    if (!p.startsWith('/')) p = '/' + p;
    return p;
  };
  const effectivePath = (): string => normPath(pathInput.value);
  const markDirty = (): void => {
    dirty = pathInput.value.trim() !== livePath();
    reset.hidden = !dirty;
  };
  const proxyOrigin = (): string => {
    const raw = (urlInput.value || '').trim();
    try { return new URL(raw, location.href).origin; } catch { /* fall through */ }
    const base = bridgeBase();
    try { return base ? new URL(base).origin : location.origin; } catch { return location.origin; }
  };
  const fullUrlFor = (path: string): string => {
    const p = String(path || '/v1').replace(/\/+$/, '');
    return proxyOrigin() + p + (p.endsWith('/chat/completions') ? '' : '/chat/completions');
  };
  interface HarnessPreset { path: string; label: string; slot: string }
  const buildPresets = (): HarnessPreset[] => {
    const presets: HarnessPreset[] = [{ path: '/v1', label: 'OpenCode Go (default)', slot: 'opencode' }];
    const slots = get().caps?.slots;
    if (Array.isArray(slots) && slots.length) {
      for (const s of slots) {
        const primary = Array.isArray(s?.paths) ? String(s.paths[0] || '') : '';
        if (!primary) continue;
        presets.push({
          path: primary.replace(/\/+$/, '') + '/v1',
          label: String(s?.label || s?.name || 'provider'),
          slot: String(s?.name || ''),
        });
      }
    } else {
      // Older bridge without the slots table: the built-in routing table.
      presets.push(
        { path: '/zen/go/v1', label: 'OpenCode Go', slot: 'opencode' },
        { path: '/hemmingway/v1', label: 'Hemmingway', slot: 'hemmingway' },
        { path: '/deepseek/v1', label: 'DeepSeek', slot: 'deepseek' },
        { path: '/xiaomi/v1', label: 'Xiaomi MiMo', slot: 'xiaomi' },
      );
    }
    return presets;
  };

  const applyPreset = (p: HarnessPreset): void => {
    const url = fullUrlFor(p.path);
    setInputValue(urlInput, url);
    pathInput.value = new URL(url).pathname;
    dirty = false;
    reset.hidden = true;
    updatePresetActive();
    previewNow();
    toast('Proxy URL set to ' + p.path + ' — click Save in JanitorAI to keep it.', 'info', 5200);
  };

  const copyText = (text: string): void => {
    const done = () => toast('Copied ' + text, 'info', 2400);
    try {
      if (navigator.clipboard?.writeText) navigator.clipboard.writeText(text).then(done).catch(() => fallbackCopy(text, done));
      else fallbackCopy(text, done);
    } catch { fallbackCopy(text, done); }
  };

  const buildRecos = (presets: HarnessPreset[]): void => {
    recosList.textContent = '';
    const seen = new Set<string>();
    for (const p of presets) {
      if (seen.has(p.path)) continue;
      seen.add(p.path);
      const url = fullUrlFor(p.path);
      const row = el('div', 'zk-harness-reco');
      const head = el('div', 'zk-harness-reco-head');
      head.append(el('span', 'zk-harness-reco-label', p.label));
      const use = document.createElement('button') as HTMLButtonElement;
      use.type = 'button';
      use.className = 'zk-harness-reco-btn';
      use.textContent = 'Use';
      use.title = 'Write this URL into the Proxy URL field above';
      use.addEventListener('click', () => applyPreset(p));
      const copy = document.createElement('button') as HTMLButtonElement;
      copy.type = 'button';
      copy.className = 'zk-harness-reco-btn zk-harness-reco-copy';
      copy.title = 'Copy this URL';
      copy.setAttribute('aria-label', 'Copy proxy URL for ' + p.label);
      copy.innerHTML = svgIcon('copy', 12);
      copy.addEventListener('click', () => copyText(url));
      head.append(use, copy);
      const code = el('code', 'zk-harness-reco-url', url);
      code.title = url;
      row.append(head, code);
      recosList.appendChild(row);
    }
  };

  const syncPresets = (): void => {
    const presets = buildPresets();
    const seen = new Set<string>();
    datalist.textContent = '';
    presetsRow.textContent = '';
    for (const p of presets) {
      if (seen.has(p.path)) continue;
      seen.add(p.path);
      const opt = document.createElement('option');
      opt.value = p.path;
      opt.label = p.label + ' · ' + p.slot;
      opt.textContent = p.label;
      datalist.appendChild(opt);

      const chip = document.createElement('button') as HTMLButtonElement;
      chip.type = 'button';
      chip.className = 'zk-harness-preset';
      chip.textContent = p.path;
      chip.title = p.label + ' — write this endpoint into the Proxy URL field';
      chip.setAttribute('aria-label', 'Use proxy path ' + p.path + ' (' + p.label + ')');
      chip.dataset.path = p.path;
      chip.addEventListener('click', () => applyPreset(p));
      presetsRow.appendChild(chip);
    }
    buildRecos(presets);
    updatePresetActive();
  };
  const updatePresetActive = (): void => {
    const live = livePath();
    for (const chip of Array.from(presetsRow.querySelectorAll('.zk-harness-preset')) as HTMLButtonElement[]) {
      const p = String(chip.dataset.path || '');
      chip.dataset.active = p && (live === p || live.startsWith(p + '/')) ? '1' : '0';
    }
  };

  const schedulePreview = () => { window.clearTimeout(timer); timer = window.setTimeout(previewNow, 420); };
  pathInput.addEventListener('input', () => { markDirty(); updatePresetActive(); schedulePreview(); });
  pathInput.addEventListener('focus', syncPresets);
  recos.addEventListener('toggle', () => { if (recos.open) syncPresets(); });
  reset.addEventListener('click', () => {
    pathInput.value = livePath();
    dirty = false;
    reset.hidden = true;
    updatePresetActive();
    syncPresets();
    previewNow();
  });
  urlInput.addEventListener('input', () => {
    if (!dirty) pathInput.value = livePath();
    updatePresetActive();
    if (recos.open) syncPresets();
    schedulePreview();
  });
  modelInput()?.addEventListener('input', schedulePreview);
  keyInput()?.addEventListener('input', schedulePreview);
  const observer = new MutationObserver(() => {
    if (!box.isConnected) { observer.disconnect(); harness = null; }
  });
  observer.observe(box.parentElement || document.body, { childList: true, subtree: true });

  async function previewNow(): Promise<void> {
    const base = bridgeBase();
    if (!base) { slot.textContent = '—'; why.textContent = 'bridge not learned yet'; return; }
    const rawUrl = (urlInput.value || '').trim();
    let foreign = false;
    if (rawUrl) {
      try { foreign = new URL(rawUrl, location.href).host !== new URL(base).host; } catch { foreign = false; }
    }
    if (foreign) {
      slot.textContent = '—';
      why.textContent = 'not a Zen bridge URL';
      warn.style.display = 'flex';
      const msg = 'Route preview only applies when this proxy URL points at the Zen bridge. Save it first, or use the bridge URL JanitorAI is already configured with.';
      warn.innerHTML = svgIcon('warn', 13) + '<span>' + escapeHtml(msg) + '</span>';
      warn.title = msg;
      return;
    }
    slot.textContent = '…'; why.textContent = 'checking';
    const key = keyInput()?.value || '';
    const p = effectivePath();
    const d = await routePreview({ path: p, model: modelInput()?.value || '', authorization: key ? (/^bearer\s/i.test(key) ? key : 'Bearer ' + key) : '' });
    if (!d) { slot.textContent = '?'; why.textContent = 'bridge did not answer the preview'; return; }
    slot.textContent = d.slot || 'no route';
    why.textContent = d.reason || '';
    why.title = 'POST ' + p + (d.upstream_suffix ? ' → upstream ' + d.upstream_suffix : '');
    if (d.warnings && d.warnings.length) {
      const msg = d.warnings.join(' ');
      warn.style.display = 'flex';
      warn.innerHTML = svgIcon('warn', 13) + '<span>' + escapeHtml(msg) + '</span>';
      warn.title = msg;
    } else { warn.style.display = 'none'; warn.title = ''; }
  }

  async function runTest(): Promise<void> {
    out.style.display = 'block';
    out.textContent = 'Testing through the bridge…';
    const key = keyInput()?.value || '';
    const res = await testChat({ path: effectivePath(), key, model: modelInput()?.value || '' });
    if (!res) { out.textContent = 'Bridge unreachable or not configured.'; return; }
    const slotH = res.headers['x-zen-slot'] || '';
    const reasonH = res.headers['x-zen-route-reason'] || '';
    let msg = '';
    try { const j = JSON.parse(res.text); msg = j?.error?.message || j?.message || ''; } catch { msg = (res.text || '').slice(0, 300); }
    out.textContent = `HTTP ${res.status}${slotH ? ' · slot ' + slotH : ''}${reasonH ? ' · ' + reasonH : ''}${msg ? '\n' + msg : ''}`;
  }

  syncPresets();
  pathInput.value = livePath();
  schedulePreview();
  return box;
}

function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c] as string));
}

// ---------------------------------------------------------------------------
// Diagnostics / tap events
// ---------------------------------------------------------------------------
export function noteNet(detail: any): void {
  if (!detail || typeof detail.url !== 'string') return;
  netJournal.push({ ...detail, t: Date.now() });
  if (netJournal.length > 120) netJournal.splice(0, netJournal.length - 120);
}

export function noteProxyFailure(detail: any): void {
  lastFailure = { ...detail, t: Date.now() };
  logDiag('proxy', 'warn', 'chat request failed', {
    status: detail.status, slot: detail.slot, reason: detail.reason, reqId: detail.reqId,
  });
  if (detail.status === 401) {
    toast('Your proxy rejected the request. Open Zen for the route that was used.', 'error', 6000);
  }
}

/**
 * Build a privacy-safe page map for debugging/support. No chat text is included:
 * only landmark presence/counts, class-name families, viewport, theme tokens,
 * the redacted network journal and recent diagnostics. Downloadable as JSON.
 */
export function capturePageMap(): any {
  const c = composer();
  const prefixes = new Set<string>();
  for (const el of Array.from(document.querySelectorAll('[class]')).slice(0, 1200)) {
    for (const cls of String((el as HTMLElement).className).split(/\s+/)) {
      const m = /^_([A-Za-z0-9]+)_[a-z0-9]{4,6}/.exec(cls);
      if (m) prefixes.add(m[1]);
    }
  }
  const rows = messageRows();
  const has = (sel: string) => { try { return !!document.querySelector(sel); } catch { return false; } };
  const tokens: Record<string, string> = {};
  const probe = c.root || document.body;
  if (probe) {
    const cs = getComputedStyle(probe as Element);
    for (const k of ['font-family', 'font-size', 'color', 'background-color', 'border-radius']) tokens[k] = cs.getPropertyValue(k);
  }
  return {
    kind: 'zen-page-map',
    generatedAt: new Date().toISOString(),
    version: (typeof GM_info !== 'undefined' && GM_info?.script?.version) || 'dev',
    page: { url: location.origin + location.pathname, title: document.title, viewport: { w: innerWidth, h: innerHeight, dpr: devicePixelRatio } },
    chatPage: isChatPage(),
    landmarks: {
      header: has('[data-chat-header]'),
      composer: has('[data-chat-composer]'),
      composerControlsLeft: !!c.left,
      composerControlsRight: !!c.right,
      sendButton: !!c.send,
      editor: c.editor ? { tag: c.editor.tagName, placeholder: (c.editor as HTMLTextAreaElement).placeholder || '' } : null,
      messageRows: rows.length,
      messageBodies: document.querySelectorAll('[class*="_messageBody_"]').length,
      menuList: has('[class*="_menuList_"]'),
      proxyEditor: has('#proxy-url'),
      editorKind: c.editor ? (c.editor.tagName === 'TEXTAREA' ? 'textarea' : 'contenteditable') : 'none',
    },
    classFamilies: Array.from(prefixes).slice(0, 120),
    themeTokens: tokens,
    net: netJournal.slice(-80),
    diagnostics: get().diag.slice(-40),
    settings: { bridgePinned: get().bridge.pinned, storeOpen: get().auth.storeOpen, kinds: get().kinds },
  };
}

export function downloadCapture(): void {
  const data = capturePageMap();
  const text = JSON.stringify(data, null, 2);
  try {
    const blob = new Blob([text], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'zen-page-map-' + new Date().toISOString().replace(/[:.]/g, '-') + '.json';
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 3000);
    toast('Page map downloaded (no chat text, no tokens)', 'info');
  } catch {
    fallbackCopy(text, () => toast('Page map copied as JSON', 'info'));
  }
}

export function attachCount(): number { return attachments.size; }
export function attachmentsSnapshot(): any[] {
  return Array.from(attachments.values()).map((a) => ({ id: a.id, kind: a.kind, name: a.name, size: a.size, state: a.state, remoteUrl: a.remoteUrl }));
}

export function rescanAll(): void {
  schedule(() => { ensureComposerUi(); scanMessages(); ensureRouteHarness(); });
}
