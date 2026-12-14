// JanitorKit integration tests: run the built userscript against the mock JanitorAI DOM in jsdom.
import test, { after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const BUNDLE = fs.readFileSync(path.join(__dirname, '..', 'dist', 'janitorai-zen.user.js'), 'utf8');
const FIXTURE = fs.readFileSync(path.join(__dirname, 'fixtures', 'janitorai-mock.html'), 'utf8')
  .replace('<!--ZEN_SCRIPT--><script src="../dist/janitorai-zen.user.js"></script>', '');

const ALL_DOMS = [];
after(() => { for (const d of ALL_DOMS) { try { d.window.close(); } catch { /* ignore */ } } });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const waitFor = async (fn, timeout = 3000, label = 'condition') => {
  const t0 = Date.now();
  while (Date.now() - t0 < timeout) {
    const v = fn();
    if (v) return v;
    await sleep(30);
  }
  throw new Error('timeout waiting for ' + label);
};

function makeDom(opts = {}) {
  const store = { ...(opts.store || {}) };
  const calls = [];
  const dom = new JSDOM(FIXTURE, {
    url: opts.url || 'https://janitorai.com/chats/12345',
    runScripts: 'dangerously',
    pretendToBeVisual: true,
    beforeParse(w) {
      w.GM_getValue = (k, d) => (k in store ? store[k] : d);
      w.GM_setValue = (k, v) => { store[k] = v; };
      w.GM_info = { script: { version: '2.2.0-test' } };
      w.GM_xmlhttpRequest = (req) => {
        calls.push({ method: req.method, url: req.url, data: req.data });
        setTimeout(() => {
          const u = String(req.url);
          const respond = (status, obj, headers = {}) => req.onload({
            status, responseText: typeof obj === 'string' ? obj : JSON.stringify(obj),
            responseHeaders: Object.entries({ 'content-type': 'application/json', ...headers }).map(([k, v]) => k + ': ' + v).join('\r\n'),
          });
          if (u.includes('/healthz')) return respond(200, { ok: true, v: '2.10' });
          if (u.includes('/capabilities')) return respond(200, {
            ok: true, v: '2.10',
            features: { images: true, audio: opts.audio !== false, files: opts.files !== false, model_routing: false },
            slots: [
              { name: 'opencode', label: 'OpenCode Go', paths: ['/zen/go', '/zen'], model_prefixes: [] },
              { name: 'hemmingway', label: 'Hemmingway', paths: ['/hemmingway', '/hw'], model_prefixes: ['hemmingway'] },
              { name: 'deepseek', label: 'DeepSeek', paths: ['/deepseek', '/ds'], model_prefixes: ['deepseek'] },
              { name: 'xiaomi', label: 'Xiaomi MiMo', paths: ['/xiaomi', '/mimo'], model_prefixes: ['mimo', 'xiaomi'] },
              { name: 'subq', label: 'SubQ', paths: ['/subq', '/sq'], model_prefixes: ['subq'] },
              { name: 'inferx', label: 'InferX', paths: ['/inferx', '/ix'], model_prefixes: [] },
            ],
            limits: { max_images: 4 },
            store: { open: true },
          });
          if (u.includes('/img/token')) return respond(200, { ok: true, token: '', auth: 'disabled' });
          if (u.includes('/img/upload')) return respond(200, { ok: true, url: 'https://bridge.example/img/mock-cat.png', id: 'mock-cat.png', size: 3 });
          if (u.includes('/img/mock-cat.png')) {
            const png = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 0]).buffer;
            return setTimeout(() => req.onload({
              status: 200, response: png, responseText: '',
              responseHeaders: 'content-type: image/png\r\n',
            }), 5);
          }
          if (u.includes('/route/preview')) {
            let payload = {};
            try { payload = JSON.parse(req.data || '{}'); } catch { /* ignore */ }
            const path = String(payload.path || '/v1');
            let slot = 'opencode', reason = 'default';
            if (/^\/(xiaomi|mimo)(\/|$)/.test(path)) { slot = 'xiaomi'; reason = 'path:/xiaomi'; }
            else if (/^\/(deepseek|ds)(\/|$)/.test(path)) { slot = 'deepseek'; reason = 'path:/deepseek'; }
            else if (/^\/(hemmingway|hw)(\/|$)/.test(path)) { slot = 'hemmingway'; reason = 'path:/hemmingway'; }
            else if (/^\/(subq|sq)(\/|$)/.test(path)) { slot = 'subq'; reason = 'path:/subq'; }
            else if (/^\/(inferx|ix)(\/|$)/.test(path)) { slot = 'inferx'; reason = 'path:/inferx'; }
            return respond(200, {
              ok: true, path, method: 'POST', slot, reason, upstream_suffix: '/chat/completions',
              model: 'mimo-v2.6-flash', model_routing: false,
              model_prefix_match: { slot: 'xiaomi', prefix: 'mimo' },
              warnings: [],
            });
          }
          if (u.includes('/chat/completions') && String(req.data || '').includes('mock-model')) return respond(200, {
            choices: [{ message: { role: 'assistant', content: 'I step beneath the awning, glancing back at the docks.' } }],
          });
          if (u.includes('/chat/completions') || /\/v1$/.test(u)) return respond(401,
            { error: { message: 'Invalid credential  [zen: routed to opencode because default | req mock]', type: 'authentication_error' } },
            { 'x-zen-slot': 'opencode', 'x-zen-route-reason': 'default', 'x-zen-request-id': 'mockreq' });
          return respond(404, { error: 'not found' });
        }, 5);
      };
      try {
        w.URL.createObjectURL = () => 'blob:mock-' + Math.random().toString(36).slice(2);
        w.URL.revokeObjectURL = () => {};
      } catch { /* ignore */ }
      const origRandomUUID = () => 'id-' + Math.random().toString(36).slice(2);
      if (w.crypto) { try { w.crypto.randomUUID = origRandomUUID; } catch { /* read only */ } }
    },
  });
  const w = dom.window;
  ALL_DOMS.push(dom);
  if (opts.legacy) store['settings'] = opts.legacy;
  if (opts.settings) store['zen.settings.v2'] = JSON.stringify(opts.settings);
  else if (!opts.legacy && !store['zen.settings.v2']) {
    store['zen.settings.v2'] = JSON.stringify({
      schema: 2, debug: false,
      bridge: { base: 'https://bridge.example', manual: false, pinned: true },
      auth: { token: '', storeOpen: true },
      ui: { placement: 'auto', previews: true },
      kinds: { image: true, audio: true, file: true },
      caps: null, diag: [],
    });
  }
  return { dom, w, store, calls };
}

async function boot(opts) {
  const ctx = makeDom(opts);
  const { w } = ctx;
  await sleep(30);
  w.eval(BUNDLE);
  await sleep(250);
  return ctx;
}

test('1) composer-first mount: attach + Zen buttons live inside the composer, no floating cluster', async () => {
  const { w, dom } = await boot();
  const actions = await waitFor(() => w.document.querySelector('[data-chat-composer] [data-zen="composer-actions"]'), 3000, 'composer actions');
  assert.ok(actions, 'composer actions mounted');
  const buttons = actions.querySelectorAll('button');
  assert.equal(buttons.length, 2, 'attach + zen buttons');
  assert.match(buttons[0].getAttribute('aria-label'), /attach/i);
  assert.match(buttons[1].getAttribute('aria-label'), /zen/i);
  assert.equal(w.document.querySelector('.zk-fallback'), null, 'no floating fallback');
  assert.equal(w.document.querySelector('.ji-cluster'), null, 'legacy cluster never created');
  dom.window.close();
});

test('2) settings migration v1 -> v2 keeps bridge/token/store state', async () => {
  const legacy = JSON.stringify({ bridgeBase: 'https://legacy-bridge.example', bridgeManual: true, bridgePinned: true, uploadToken: 'tok-123', storeOpen: true, debugLog: false });
  const { w, dom } = await boot({ legacy });
  const st = w.JanitorZen.state();
  assert.equal(st.bridge, 'https://legacy-bridge.example', 'bridge migrated');
  assert.equal(st.bridgePinned, true, 'pin migrated');
  assert.equal(st.storeOpen, true, 'store mode migrated');
  dom.window.close();
});

test('3) image attach: upload -> markdown inserted at caret -> chip rendered -> remove cleans both', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  const file = new w.File([new Uint8Array([1, 2, 3])], 'cat.png', { type: 'image/png' });
  w.JanitorZen.attachFiles([file]);
  const ta = w.document.querySelector('textarea._chatTextarea_1e2lg_1');
  await waitFor(() => ta.value.includes('![cat.png](https://bridge.example/img/mock-cat.png)'), 4000, 'markdown inserted');
  const chip = await waitFor(() => w.document.querySelector('.zk-chip'), 2000, 'chip');
  assert.match(chip.textContent, /cat\.png/);
  assert.match(chip.textContent, /Ready/);
  assert.equal(w.document.querySelectorAll('.zk-chip').length, 1);
  chip.querySelector('.zk-chip-x').click();
  await waitFor(() => ta.value.trim() === '', 2000, 'markdown removed');
  assert.equal(w.document.querySelectorAll('.zk-chip').length, 0, 'chip removed');
  dom.window.close();
});

test('3b) cut/paste restores the real thumbnail, not a generic icon', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  const file = new w.File([new Uint8Array([1, 2, 3])], 'cat.png', { type: 'image/png' });
  w.JanitorZen.attachFiles([file]);
  const ta = w.document.querySelector('textarea._chatTextarea_1e2lg_1');
  const md = '![cat.png](https://bridge.example/img/mock-cat.png)';
  await waitFor(() => ta.value.includes(md), 4000, 'markdown inserted');
  const thumb0 = await waitFor(() => w.document.querySelector('.zk-chip img'), 3000, 'chip thumbnail');
  assert.ok(thumb0, 'thumbnail after upload');
  // simulate cutting the markdown out of the composer
  ta.value = '';
  ta.dispatchEvent(new w.Event('input', { bubbles: true }));
  await waitFor(() => w.document.querySelectorAll('.zk-chip').length === 0, 3000, 'chip pruned');
  // simulate pasting the same markdown back: the chip must re-fetch the source thumbnail
  ta.value = md;
  ta.dispatchEvent(new w.Event('input', { bubbles: true }));
  const chip2 = await waitFor(() => w.document.querySelector('.zk-chip'), 4000, 'chip back');
  const thumb = await waitFor(() => chip2.querySelector('img'), 4000, 'thumbnail restored');
  assert.match(thumb.getAttribute('src') || '', /^blob:/, 'thumbnail comes from the actual source');
  dom.window.close();
});

test('3c) multiple attachments render under their own link, not all at the top', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  const row = w.document.createElement('li');
  row.className = '_messageDisplayWrapper_1iman_2';
  row.innerHTML = '<div class="_messageBody_1iman_116"><div class="msg-text">alpha <a href="https://example.com/one.mp3">one.mp3</a> beta <a href="https://example.com/two.pdf">two.pdf</a> gamma</div></div>';
  w.document.querySelector('#scroller').appendChild(row);
  w.JanitorZen.rescan();
  await waitFor(() => row.querySelectorAll('.zk-media-row').length === 2, 4000, 'two media rows');
  const anchors = [...row.querySelectorAll('a.zk-inline-ref')];
  assert.equal(anchors.length, 2);
  for (const a of anchors) {
    assert.equal(a.nextElementSibling?.classList.contains('zk-media-row'), true, 'media row follows its own link');
  }
  const order = [...row.querySelectorAll('a.zk-inline-ref,.zk-media-row')].map((e) => e.classList.contains('zk-media-row') ? 'MEDIA' : (e.textContent || '').trim());
  assert.deepEqual(order, ['one.mp3', 'MEDIA', 'two.pdf', 'MEDIA']);
  assert.equal(row.querySelector('.zk-attachments'), null, 'no shared tray');
  dom.window.close();
});

test('4) inline rendering: images become figures, audio and files become cards, dead links stay links', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.document.querySelector('.zk-fig img'), 4000, 'image figure');
  const srcs = [...w.document.querySelectorAll('.zk-fig img')].map((i) => i.getAttribute('src'));
  assert.ok(srcs.some((x) => /mock-bridge\/img\/mock-1\.png/.test(x)), 'harbor image rendered');
  const cards = [...w.document.querySelectorAll('.zk-media')].map((c) => c.textContent || '');
  assert.ok(cards.some((t) => /rain\.mp3/.test(t)), 'audio card rendered');
  assert.ok(cards.some((t) => /notes\.pdf/.test(t)), 'file card rendered');
  const anchorEl = [...w.document.querySelectorAll('a[href*="mock-1.png"]')][0];
  assert.ok(anchorEl.classList.contains('zk-inline-ref'), 'original link turned into an inline reference');
  assert.match(anchorEl.textContent || '', /Image/, 'inline reference keeps the link words');
  assert.equal(anchorEl.nextElementSibling?.classList.contains('zk-media-row'), true, 'media row sits right after its link');
  assert.equal(w.document.querySelector('.zk-attachments'), null, 'no shared tray');
  dom.window.close();
});

test('5) route harness: editable proxy path + bridge presets preview the routing decision', async () => {
  const { w, dom } = await boot();
  const harness = await waitFor(() => w.document.querySelector('[data-zen="route-harness"]'), 3000, 'harness');
  assert.ok(harness, 'harness mounted');
  const pathInput = harness.querySelector('.zk-harness-path');
  const slot = harness.querySelector('.zk-harness-slot');
  const why = harness.querySelector('.zk-harness-why');
  assert.ok(pathInput, 'editable path input present');
  assert.equal(pathInput.value, '/v1', 'path starts from the proxy URL');
  await waitFor(() => /opencode/.test(slot?.textContent || ''), 4000, 'preview slot');
  assert.match(slot.textContent, /opencode/);
  assert.match(why.textContent, /default/);
  // the old model-prefix warning is gone (backend no longer sends it)
  assert.equal(harness.querySelector('.zk-harness-warn').style.display, 'none');
  assert.equal(/model-name routing is disabled/i.test(harness.textContent), false);
  // presets come from the bridge slot table
  const presets = [...harness.querySelectorAll('datalist option')].map((o) => o.value);
  assert.ok(presets.includes('/deepseek/v1'), 'deepseek preset: ' + presets.join(','));
  assert.ok(presets.includes('/xiaomi/v1'), 'xiaomi preset');
  assert.ok(presets.includes('/subq/v1'), 'subq preset');
  const presetChips = [...harness.querySelectorAll('.zk-harness-preset')].map((c) => c.dataset.path);
  assert.ok(presetChips.includes('/deepseek/v1') && presetChips.includes('/inferx/v1'), 'visible preset chips: ' + presetChips.join(','));
  // editing the path previews another slot without touching the saved proxy
  pathInput.value = '/deepseek/v1';
  pathInput.dispatchEvent(new w.Event('input', { bubbles: true }));
  await waitFor(() => /deepseek/.test(slot.textContent || ''), 4000, 'deepseek slot');
  assert.match(why.textContent, /path:\/deepseek/);
  assert.equal(harness.querySelector('.zk-harness-reset').hidden, false, 'reset appears for an edited path');
  harness.querySelector('.zk-harness-reset').click();
  await waitFor(() => /opencode/.test(slot.textContent || ''), 4000, 'reset slot');
  assert.equal(pathInput.value, '/v1', 'reset restores the proxy path');
  // preset chips write the real Proxy URL (assist, never save for the user)
  const deepChip = [...harness.querySelectorAll('.zk-harness-preset')].find((c) => c.dataset.path === '/deepseek/v1');
  deepChip.click();
  await waitFor(() => /deepseek/.test(slot.textContent || ''), 4000, 'preset slot');
  assert.match(w.document.querySelector('#proxy-url').value, /\/deepseek\/v1\/chat\/completions$/);
  assert.equal(pathInput.value, '/deepseek/v1/chat/completions');
  const recoUrls = [...harness.querySelectorAll('.zk-harness-reco-url')].map((e) => e.textContent || '');
  assert.ok(recoUrls.some((u) => /\/deepseek\/v1\/chat\/completions$/.test(u)), 'recommended URL table: ' + recoUrls.join(','));
  // put the proxy URL back on the default slot before the bridge test
  [...harness.querySelectorAll('.zk-harness-preset')].find((c) => c.dataset.path === '/v1').click();
  await waitFor(() => /opencode/.test(slot.textContent || ''), 4000, 'default slot after preset');
  assert.match(w.document.querySelector('#proxy-url').value, /\/v1\/chat\/completions$/);
  // test-through-bridge sends to the edited path
  const testBtn = [...harness.querySelectorAll('button')].find((b) => /Test through bridge/.test(b.textContent || ''));
  assert.ok(testBtn, 'test button present');
  testBtn.click();
  await waitFor(() => /HTTP 401/.test(harness.querySelector('.zk-harness-out')?.textContent || ''), 4000, 'test output');
  assert.match(harness.querySelector('.zk-harness-out').textContent, /slot opencode/);
  dom.window.close();
});

test('5b) text documents attach inline: wrapped block in the editor + removable chip', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  const file = new w.File(['# Notes\n\nRemember the milk.'], 'notes.md', { type: 'text/markdown' });
  await w.JanitorZen.attachFiles([file]);
  const ta = w.document.querySelector('textarea._chatTextarea_1e2lg_1');
  await waitFor(() => /Attached document: notes\.md/.test(ta.value), 3000, 'doc inserted');
  assert.match(ta.value, /\[\[Attached document: notes\.md\]\]/);
  assert.match(ta.value, /<<<BEGIN DOCUMENT>>>/);
  assert.match(ta.value, /Remember the milk\./);
  assert.match(ta.value, /<<<END DOCUMENT>>>/);
  const chip = await waitFor(() => [...w.document.querySelectorAll('.zk-chip')].find((c) => /notes\.md/.test(c.textContent || '')), 3000, 'doc chip');
  assert.match(chip.textContent, /Inline text/);
  chip.querySelector('.zk-chip-x').click();
  await waitFor(() => !/Attached document/.test(ta.value), 2000, 'doc block removed');
  assert.equal(w.document.querySelectorAll('.zk-chip').length, 0, 'chip removed');
  dom.window.close();
});

test('5c) editor assistant: context sent, preview, Keep applies, Discard restores', async () => {
  const ctx = await boot();
  const { w, dom, calls } = ctx;
  await waitFor(() => w.JanitorZen, 3000, 'api');
  const editor = w.document.querySelector('#msg-editor');
  editor.style.display = 'block';
  w.JanitorZen.rescan();
  const toggle = await waitFor(() => w.document.querySelector('[data-zen="assistant-toggle"]'), 4000, 'assistant toggle');
  toggle.click();
  const panel = w.document.querySelector('[data-zen="assistant-panel"]');
  assert.ok(panel, 'panel shown');
  assert.equal(panel.hidden, false);
  assert.match(panel.querySelector('.zk-assistant-head').textContent, /Zen assistant/);
  const instr = panel.querySelector('.zk-assistant-instr');
  const model = panel.querySelector('.zk-assistant-model');
  const key = panel.querySelector('.zk-assistant-key');
  instr.value = 'make it shorter';
  model.value = 'mock-model';
  key.value = 'sk-test-assistant';
  const edText = w.document.querySelector('#msg-editor-text');
  const original = edText.value;
  const sendBtn = [...panel.querySelectorAll('button')].find((b) => /Send/.test(b.textContent || ''));
  sendBtn.click();
  const out = await waitFor(() => { const o = panel.querySelector('.zk-assistant-out'); return o && /glancing back/.test(o.textContent || '') ? o : null; }, 6000, 'assistant result');
  assert.ok(out, 'result previewed');
  assert.equal(edText.value, original, 'editor untouched before Keep');
  // the request carried surrounding context (first message) + the target
  const call = calls.find((c) => String(c.data || '').includes('mock-model'));
  assert.ok(call, 'assistant request sent');
  assert.match(call.data, /lantern light catches/, 'previous message in context');
  assert.match(call.data, /Message being edited/, 'target marked');
  assert.match(call.data, /make it shorter/, 'instruction sent');
  const keepBtn = panel.querySelector('.zk-assistant-keep');
  keepBtn.click();
  assert.equal(edText.value, 'I step beneath the awning, glancing back at the docks.', 'Keep applies to editor');
  const discardBtn = [...panel.querySelectorAll('button')].find((b) => /Discard/.test(b.textContent || ''));
  discardBtn.click();
  assert.equal(edText.value, original, 'Discard after Keep restores the original');
  dom.window.close();
});

test('6) quick sheet opens with status and actions', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  w.JanitorZen.openSettings();
  const panel = await waitFor(() => w.document.querySelector('.zk-panel'), 2000, 'panel');
  assert.match(panel.querySelector('.zk-panel-title').textContent, /Zen/);
  assert.match(panel.textContent, /Bridge connection/);
  assert.ok([...panel.querySelectorAll('button')].some((b) => /Copy diagnostics/.test(b.textContent || '')));
  dom.window.close();
});

test('7) unsupported kind is refused with a clear message (capability driven)', async () => {
  const { w, dom, store } = await boot({ audio: false });
  await waitFor(() => w.JanitorZen, 3000, 'api');
  // capability refresh sets kinds.audio=false after boot; give it a beat
  await sleep(300);
  const file = new w.File([new Uint8Array([1])], 'voice.mp3', { type: 'audio/mpeg' });
  w.JanitorZen.attachFiles([file]);
  await sleep(300);
  const ta = w.document.querySelector('textarea._chatTextarea_1e2lg_1');
  assert.equal(ta.value.includes('audio'), false, 'nothing inserted for unsupported kind');
  assert.equal(w.JanitorZen.state().attachments.length, 0, 'no attachment recorded');
  dom.window.close();
});

test('8) message textarea caret insertion keeps surrounding text', async () => {
  const { w, dom } = await boot();
  const ta = w.document.querySelector('textarea._chatTextarea_1e2lg_1');
  ta.value = 'hello world';
  ta.dispatchEvent(new w.Event('input', { bubbles: true }));
  ta.focus();
  ta.setSelectionRange(5, 5);
  const file = new w.File([new Uint8Array([1])], 'x.png', { type: 'image/png' });
  w.JanitorZen.attachFiles([file]);
  await sleep(1500);
  assert.match(ta.value, /hello!\[x\.png\]\(https:\/\/bridge\.example\/img\/mock-cat\.png\)\n world/, 'actual: ' + JSON.stringify(ta.value));
  dom.window.close();
});

test('9) page-map capture is privacy safe: landmarks only, no chat text, no tokens', async () => {
  const { w, dom } = await boot();
  await waitFor(() => w.JanitorZen, 3000, 'api');
  await sleep(400);
  const map = w.JanitorZen.capture();
  assert.equal(map.kind, 'zen-page-map');
  assert.equal(map.chatPage, true);
  assert.equal(map.landmarks.composer, true);
  assert.ok(map.landmarks.editor && map.landmarks.editor.tag, 'editor landmark captured');
  assert.ok(map.landmarks.messageRows >= 2, 'message rows counted');
  assert.ok(Array.isArray(map.classFamilies) && map.classFamilies.length > 0, 'class families extracted');
  const json = JSON.stringify(map);
  assert.equal(/lantern light/i.test(json), false, 'no message text in capture');
  assert.equal(/legacy-bridge|bridge\.example\/img|bearer/i.test(json), false, 'no bridge secrets/urls from messages');
  dom.window.close();
});

test('10) bridge auto-learn: page traffic to a proxy origin is verified and pinned', async () => {
  const { w, dom } = await boot({ store: { 'zen.settings.v2': JSON.stringify({
    schema: 2, debug: false,
    bridge: { base: '', manual: false, pinned: false },
    auth: { token: '', storeOpen: false },
    ui: { placement: 'auto', previews: true },
    kinds: { image: true, audio: true, file: true }, caps: null, diag: [],
  }) } });
  await waitFor(() => w.JanitorZen, 3000, 'api');
  assert.equal(w.JanitorZen.state().bridge, '', 'no bridge initially');
  // the page itself POSTs to its configured proxy origin; the tap should see it
  w.fetch('https://my-tunnel.ngrok-free.dev/v1/chat/completions', { method: 'POST', body: '{}' }).catch(() => {});
  await waitFor(() => w.JanitorZen.state().bridge === 'https://my-tunnel.ngrok-free.dev', 4000, 'learned bridge');
  assert.equal(w.JanitorZen.state().bridgePinned, true, 'learned bridge pinned');
  dom.window.close();
});

test('11) composer buttons remount after React replaces the controls row', async () => {
  const { w, dom } = await boot();
  const actions = await waitFor(() => w.document.querySelector('[data-zen="composer-actions"]'), 3000, 'actions');
  assert.ok(actions, 'initially mounted');
  const left = actions.parentElement;
  left.innerHTML = '<button class="control-btn" id="persona-btn">BOB</button>'; // simulate React re-render
  assert.equal(w.document.querySelector('[data-zen="composer-actions"]'), null, 'wiped by re-render');
  await waitFor(() => w.document.querySelector('[data-zen="composer-actions"]'), 4000, 'remount');
  assert.ok(w.document.querySelector('[data-zen="composer-actions"]').closest('[class*="_controlsLeft_"]'),
    'remounted inside the control row');
  dom.window.close();
});

test('12) manual bridge URL is a recovery path when auto-learn cannot run', async () => {
  const freshStore = { 'zen.settings.v2': JSON.stringify({
    schema: 2, debug: false,
    bridge: { base: '', manual: false, pinned: false },
    auth: { token: '', storeOpen: false },
    ui: { placement: 'auto', previews: true },
    kinds: { image: true, audio: false, file: false }, caps: null, diag: [],
  }) };
  const { w, dom } = await boot({ store: freshStore });
  await waitFor(() => w.JanitorZen, 3000, 'api');
  assert.equal(w.JanitorZen.state().bridge, '');
  w.JanitorZen.openSettings();
  const input = await waitFor(() => w.document.querySelector('input[aria-label="Zen bridge URL"]'), 2000, 'bridge field');
  input.value = 'https://manual-tunnel.example';
  const save = [...w.document.querySelectorAll('.zk-panel button')].find((b) => /Save & verify/.test(b.textContent || ''));
  assert.ok(save, 'save button present');
  save.click();
  await waitFor(() => w.JanitorZen.state().bridge === 'https://manual-tunnel.example', 4000, 'manual bridge saved');
  assert.equal(w.JanitorZen.state().bridgePinned, true, 'manual bridge pinned');
  dom.window.close();
});
