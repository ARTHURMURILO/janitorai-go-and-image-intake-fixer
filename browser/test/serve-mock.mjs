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
  const p = url.pathname;
  if (p === '/mock-bridge/healthz') return json(res, { ok: true, v: '2.10' });
  if (p === '/mock-bridge/capabilities') return json(res, {
    ok: true, v: '2.10',
    features: { images: true, audio: true, files: true, video: false, model_routing: false, diagnostics: true, route_preview: true },
    limits: { max_images: 4, max_dim: 1568, max_image_bytes: 12582912, last_n: 0 },
    store: { open: true },
  });
  if (p === '/mock-bridge/img/token') return json(res, { ok: true, token: '', auth: 'disabled' });
  if (p === '/mock-bridge/img/upload' && req.method === 'POST') {
    return json(res, { ok: true, path: '/img/mock-1.png', url: `http://127.0.0.1:${PORT}/mock-bridge/img/mock-1.png`, id: 'mock-1.png', size: 128 });
  }
  if (p === '/mock-bridge/img/mock-1.png') {
    const f = path.join(__dirname, 'fixtures', 'sample-image.png');
    res.writeHead(200, { 'content-type': 'image/png', 'access-control-allow-origin': '*', 'cache-control': 'no-store' });
    return res.end(fs.readFileSync(f));
  }
  if (p === '/mock-bridge/route/preview') {
    return json(res, {
      ok: true, path: '/v1/chat/completions', method: 'POST', slot: 'opencode', upstream_suffix: '/chat/completions',
      reason: 'default', model: 'mimo-v2.6-flash', stream: false, messages: 1, key_fp: 'deadbeef', model_routing: false,
      model_prefix_match: { slot: 'xiaomi', prefix: 'mimo' },
      warnings: ["model 'mimo-v2.6-flash' matches the 'xiaomi' slot's model prefix 'mimo', but model-name routing is disabled; this request goes to 'opencode'. Use an explicit path like /xiaomi/v1 if you meant 'xiaomi'."],
    });
  }
  if (p === '/mock-bridge/v1/chat/completions') {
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
