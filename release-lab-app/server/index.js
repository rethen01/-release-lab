/**
 * Точка входа: HTTP + статика + REST + два канала живых обновлений.
 *
 *   /ws            — события платформы (WebSocket)
 *   /events        — то же через SSE, для прокси без WebSocket
 *   /recorder/ws   — интерактивная сессия браузера стенда
 *   /recorder/sse  — она же через SSE + POST /recorder/rpc
 *   /product/:vmId — веб-интерфейс продукта на конкретной ВМ
 */
const http = require('http');
const fs = require('fs');
const path = require('path');
const { WebSocketServer } = require('ws');

const store = require('./store');
const api = require('./api');
const engine = require('./engine');
const browser = require('./browser');
const { seed } = require('./seed');

const PORT = Number(process.env.PORT || 8020);
const ROOT = path.join(__dirname, '..', 'public');
const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon' };

if (store.isEmpty()) { seed(); console.log('Созданы демонстрационные данные'); }

// ── живые обновления ──────────────────────────────────────────────────────────
const subscribers = new Set();
function broadcast(msg) {
  for (const s of subscribers) { try { s(msg); } catch {} }
}
store.bus.on('change', e => broadcast({ t: 'change', ...e, doc: e.collection === 'runs' ? e.doc : undefined }));
store.bus.on('log', e => broadcast({ t: 'log', entry: e }));

// ── страница продукта на ВМ ───────────────────────────────────────────────────
function productPage(vmId) {
  const f = api.findVm(vmId);
  if (!f) return null;
  const tpl = fs.readFileSync(path.join(ROOT, 'product.html'), 'utf8');
  return tpl
    .replace(/{{VM_ID}}/g, f.vm.id)
    .replace(/{{VM_NAME}}/g, f.vm.name)
    .replace(/{{VM_IP}}/g, f.vm.ip)
    .replace(/{{PRODUCT}}/g, f.vm.product)
    .replace(/{{VERSION}}/g, f.vm.version)
    .replace('{{CONFIG}}', JSON.stringify(f.vm.config));
}

// ── HTTP ──────────────────────────────────────────────────────────────────────
const recorderSessions = new Map();

// Превью внутри приложения показывает страницу в песочнице (opaque origin):
// без разрешающих заголовков браузер блокирует запросы к API и SSE.
const CORS = {
  'access-control-allow-origin': '*',
  'access-control-allow-methods': 'GET,POST,PATCH,PUT,DELETE,OPTIONS',
  'access-control-allow-headers': 'content-type',
  'access-control-max-age': '600'
};

// Браузер стенда живёт внутри контейнера и не видит внешний адрес превью:
// любой адрес страницы продукта переводим на внутренний.
const INTERNAL = process.env.RL_BASE || `http://127.0.0.1:${PORT}`;
function internalUrl(u) {
  try {
    const x = new URL(u, INTERNAL);
    const m = x.pathname.match(/\/product\/([\w-]+)/);
    return m ? `${INTERNAL}/product/${m[1]}` : x.href;
  } catch { return u; }
}
function recorderCommand(session, m) {
  if (m && typeof m.url === 'string') m = { ...m, url: internalUrl(m.url) };
  return session.handle(m);
}

const server = http.createServer(async (req, res) => {
  for (const [k, v] of Object.entries(CORS)) res.setHeader(k, v);
  if (req.method === 'OPTIONS') { res.writeHead(204); return res.end(); }

  const url = new URL(req.url, 'http://x');
  const p = url.pathname.replace(/\/+$/, '') || '/';

  if (p === '/healthz') return api.json(res, 200, { ok: true, running: engine.running(), subscribers: subscribers.size });

  if (p.startsWith('/product/')) {
    const html = productPage(p.slice('/product/'.length));
    if (!html) { res.writeHead(404); return res.end('ВМ не найдена'); }
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
    return res.end(html);
  }

  if (p === '/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache, no-transform', connection: 'keep-alive', 'x-accel-buffering': 'no' });
    res.write('retry: 3000\n\n');
    const send = m => res.write('data: ' + JSON.stringify(m) + '\n\n');
    subscribers.add(send);
    send({ t: 'hello', transport: 'sse' });
    const ping = setInterval(() => { try { res.write(': ping\n\n'); } catch {} }, 15000);
    req.on('close', () => { clearInterval(ping); subscribers.delete(send); });
    return;
  }

  if (p === '/recorder/sse') {
    const sid = (url.searchParams.get('sid') || '').replace(/[^\w-]/g, '').slice(0, 32);
    if (!sid) return api.json(res, 400, { error: 'sid required' });
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache, no-transform', connection: 'keep-alive', 'x-accel-buffering': 'no' });
    res.write('retry: 5000\n\n');
    const send = m => { try { res.write('data: ' + JSON.stringify(m) + '\n\n'); } catch {} };
    const session = browser.createSession(send, { lite: true });
    recorderSessions.set(sid, session);
    send({ t: 'hello', mode: 'chromium', transport: 'sse' });
    const ping = setInterval(() => { try { res.write(': ping\n\n'); } catch {} }, 15000);
    req.on('close', () => { clearInterval(ping); recorderSessions.delete(sid); session.close(); });
    return;
  }

  if (p === '/recorder/rpc' && req.method === 'POST') {
    const sid = (url.searchParams.get('sid') || '').replace(/[^\w-]/g, '').slice(0, 32);
    const session = recorderSessions.get(sid);
    if (!session) return api.json(res, 404, { error: 'нет сессии' });
    try {
      const m = await api.body(req);
      if (m.t === 'batch') for (const it of m.items) await recorderCommand(session, it);
      else await recorderCommand(session, m);
      api.json(res, 200, { ok: true });
    } catch (e) { api.json(res, 400, { error: String(e.message || e) }); }
    return;
  }

  if (p === '/recorder/source') { res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' }); return res.end(browser.recorderSource()); }

  if (p.startsWith('/api/')) {
    const handled = await api.handle(req, res, url);
    if (!handled) api.json(res, 404, { error: 'нет такого маршрута: ' + p });
    return;
  }

  const file = p === '/' ? '/index.html' : p;
  const full = path.join(ROOT, path.normalize(file).replace(/^(\.\.[/\\])+/, ''));
  if (!full.startsWith(ROOT) || !fs.existsSync(full) || fs.statSync(full).isDirectory()) { res.writeHead(404); return res.end('not found'); }
  res.writeHead(200, { 'content-type': MIME[path.extname(full)] || 'application/octet-stream', 'cache-control': 'no-store' });
  fs.createReadStream(full).pipe(res);
});

// ── WebSocket: события платформы и сессии рекордера ───────────────────────────
const wssEvents = new WebSocketServer({ noServer: true });
const wssRecorder = new WebSocketServer({ noServer: true });

server.on('upgrade', (req, socket, head) => {
  const { pathname } = new URL(req.url, 'http://x');
  if (pathname === '/ws') {
    wssEvents.handleUpgrade(req, socket, head, ws => {
      const send = m => { if (ws.readyState === 1) ws.send(JSON.stringify(m)); };
      subscribers.add(send);
      send({ t: 'hello', transport: 'ws' });
      ws.on('close', () => subscribers.delete(send));
      ws.on('error', () => subscribers.delete(send));
    });
  } else if (pathname === '/recorder/ws') {
    wssRecorder.handleUpgrade(req, socket, head, ws => {
      const send = m => { if (ws.readyState === 1 && ws.bufferedAmount < 2e6) ws.send(JSON.stringify(m)); };
      const session = browser.createSession(send);
      ws.on('message', raw => { let m; try { m = JSON.parse(raw); } catch { return; } recorderCommand(session, m); });
      ws.on('close', session.close);
      ws.on('error', session.close);
      send({ t: 'hello', mode: 'chromium', transport: 'ws' });
    });
  } else socket.destroy();
});

server.listen(PORT, '0.0.0.0', async () => {
  console.log(`Release Lab → http://0.0.0.0:${PORT}`);
  try { await browser.getBrowser(); console.log('Chromium для страниц ВМ готов'); }
  catch (e) { console.error('Chromium не запустился:', e.message); }
});

const bye = async () => { await browser.shutdown(); process.exit(0); };
process.on('SIGINT', bye);
process.on('SIGTERM', bye);

module.exports = server;
