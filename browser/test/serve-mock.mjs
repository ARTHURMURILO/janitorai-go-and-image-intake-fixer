// Serves the mock JanitorAI page + the built userscript + a mock Zen bridge.
// Usage: node test/serve-mock.mjs [port]   (default 4173)
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const PORT = Number(process.argv[2] || 4173);

function json(res, obj, status = 200) {
  const body = JSON.stringify(obj);
  res.writeHead(status, { 'content-type': 'application/json', 'access-control-allow-origin': '*', 'access-control-expose-headers': '*' });
  res.end(body);
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, `http://127.0.0.1:${PORT}`);
  // Serve bridge endpoints at both /mock-bridge/* (fixture images) and at the
  // origin root, so the visual fixture can use a realistic proxy URL
  // (http://127.0.0.1:4173/v1) with the bridge learned at the origin.
  const rawPath = url.pathname;
  const p = rawPath.startsWith('/mock-bridge')
    ? (rawPath.slice('/mock-bridge'.length) || '/')
    : rawPath;
  if (p === '/healthz') return json(res, { ok: true, v: '2.10' });
  if (p === '/capabilities') return json(res, {
    ok: true, v: '2.10',
    features: { images: true, audio: true, files: true, video: false, model_routing: false, diagnostics: true, route_preview: true },
    slots: [
      { name: 'opencode', label: 'OpenCode Go', paths: ['/zen/go', '/zen'], model_prefixes: [] },
      { name: 'hemmingway', label: 'Hemmingway', paths: ['/hemmingway', '/hw'], model_prefixes: ['hemmingway'] },
      { name: 'deepseek', label: 'DeepSeek', paths: ['/deepseek', '/ds'], model_prefixes: ['deepseek'] },
      { name: 'xiaomi', label: 'Xiaomi MiMo', paths: ['/xiaomi', '/mimo'], model_prefixes: ['mimo', 'xiaomi'] },
      { name: 'subq', label: 'SubQ', paths: ['/subq', '/sq'], model_prefixes: ['subq'] },
      { name: 'inferx', label: 'InferX', paths: ['/inferx', '/ix'], model_prefixes: [] },
    ],
    limits: { max_images: 4, max_dim: 1568, max_image_bytes: 12582912, last_n: 0 },
    store: { open: true },
  });
  if (p === '/img/token') return json(res, { ok: true, token: '', auth: 'disabled' });
  if (p === '/img/upload' && req.method === 'POST') {
    return json(res, { ok: true, path: '/img/mock-1.png', url: `http://127.0.0.1:${PORT}/mock-bridge/img/mock-1.png`, id: 'mock-1.png', size: 128 });
  }
  if (p === '/img/mock-1.png') {
    const f = path.join(__dirname, 'fixtures', 'sample-image.png');
    res.writeHead(200, { 'content-type': 'image/png', 'access-control-allow-origin': '*', 'cache-control': 'no-store' });
    return res.end(fs.readFileSync(f));
  }
  if (p === '/route/preview') {
    let raw = '';
    req.on('data', (c) => { raw += c; });
    req.on('end', () => {
      let body = {};
      try { body = JSON.parse(raw || '{}'); } catch { /* ignore */ }
      const routePath = String(body.path || '/v1');
      let slot = 'opencode', reason = 'default';
      if (/^\/(xiaomi|mimo)(\/|$)/.test(routePath)) { slot = 'xiaomi'; reason = 'path:/xiaomi'; }
      else if (/^\/(deepseek|ds)(\/|$)/.test(routePath)) { slot = 'deepseek'; reason = 'path:/deepseek'; }
      else if (/^\/(hemmingway|hw)(\/|$)/.test(routePath)) { slot = 'hemmingway'; reason = 'path:/hemmingway'; }
      else if (/^\/(subq|sq)(\/|$)/.test(routePath)) { slot = 'subq'; reason = 'path:/subq'; }
      else if (/^\/(inferx|ix)(\/|$)/.test(routePath)) { slot = 'inferx'; reason = 'path:/inferx'; }
      json(res, {
        ok: true, path: routePath, method: 'POST', slot, upstream_suffix: '/chat/completions',
        reason, model: 'mimo-v2.6-flash', stream: false, messages: 1, key_fp: 'deadbeef',
        model_routing: false, model_prefix_match: { slot: 'xiaomi', prefix: 'mimo' }, warnings: [],
      });
    });
    return;
  }
  if ((p === '/v1' || p === '/v1/chat/completions') && req.method === 'POST') {
    let raw = '';
    req.on('data', (c) => { raw += c; });
    req.on('end', () => {
      let body = {};
      try { body = JSON.parse(raw || '{}'); } catch { /* ignore */ }
      if (body.model === 'mock-model') {
        return json(res, { choices: [{ message: { role: 'assistant', content: 'I duck beneath the awning, glancing back at the docks.' } }] });
      }
      return json(res, { error: { message: 'Invalid credential  [zen: routed to opencode because default; model mimo-v2.6-flash | req mock]', type: 'authentication_error' } }, 401);
    });
    return;
  }
  if (false) {
    return json(res, { error: { message: 'Invalid credential  [zen: routed to opencode because default; model mimo-v2.6-flash | req mock]', type: 'authentication_error' } }, 401);
  }
  if (p === '/dist/janitorai-zen.user.js') {
    const f = path.join(ROOT, 'dist', 'janitorai-zen.user.js');
    if (!fs.existsSync(f)) { res.writeHead(404); return res.end('build first: npm run build'); }
    res.writeHead(200, { 'content-type': 'text/javascript', 'cache-control': 'no-store' });
    return res.end(fs.readFileSync(f));
  }
  if (p === '/' || p === '/janitorai.html') {
    const f = path.join(__dirname, 'fixtures', 'janitorai-mock.html');
    let html = fs.readFileSync(f, 'utf8')
      .replace('<!--ZEN_SCRIPT--><script src="../dist/janitorai-zen.user.js"></script>', '<script src="/dist/janitorai-zen.user.js"></script>');
    res.writeHead(200, { 'content-type': 'text/html', 'cache-control': 'no-store' });
    return res.end(html);
  }
  res.writeHead(404); res.end('not found');
});
server.listen(PORT, '127.0.0.1', () => console.log(`mock JanitorAI: http://127.0.0.1:${PORT}/  (state=route|sheet|chips)`));
