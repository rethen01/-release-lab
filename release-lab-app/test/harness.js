/** Поднимает отдельный экземпляр приложения на свободном порту с временной базой. */
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const http = require('http');

const ROOT = path.join(__dirname, '..');
const wait = ms => new Promise(r => setTimeout(r, ms));

function get(base, p) {
  return new Promise((res, rej) => {
    http.get(base + p, r => { let d = ''; r.on('data', c => d += c); r.on('end', () => res({ status: r.statusCode, body: d })); }).on('error', rej);
  });
}

async function startServer() {
  const port = 8100 + Math.floor(Math.random() * 400);
  const db = path.join(ROOT, 'data', `test-${port}.json`);
  const cdpPort = port + 1000;
  fs.rmSync(db, { force: true });
  const child = spawn(process.execPath, ['server/index.js'], {
    cwd: ROOT, env: { ...process.env, PORT: String(port), RL_DB: db, RL_BASE: `http://127.0.0.1:${port}`, RL_CDP_PORT: String(cdpPort) },
    stdio: ['ignore', 'pipe', 'pipe']
  });
  let log = '';
  child.stdout.on('data', d => { log += d; });
  child.stderr.on('data', d => { log += d; });
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 60; i++) {
    await wait(250);
    try {
      const r = await get(base, '/healthz');
      if (r.status === 200) {
        const epFile = db.replace(/\.json$/, '-browser.json');
        let ws = null;
        for (let j = 0; j < 80; j++) {
          try { ws = JSON.parse(fs.readFileSync(epFile, 'utf8')).ws; if (ws) break; } catch {}
          await wait(250);
        }
        if (!ws) { child.kill('SIGTERM'); throw new Error('браузер приложения не поднялся:\n' + log); }
        return { ws, endpointFile: epFile, base, port, cdpPort, db, log: () => log, stop: async () => { child.kill('SIGTERM'); await wait(800); fs.rmSync(db, { force: true }); fs.rmSync(epFile, { force: true }); } };
      }
    } catch {}
  }
  child.kill('SIGTERM');
  throw new Error('сервер не поднялся:\n' + log);
}

const ok = (cond, msg) => { console.log((cond ? '  ✓ ' : '  ✗ ') + msg); if (!cond) { console.error('\nПРОВАЛ: ' + msg); process.exitCode = 1; throw new Error(msg); } };

async function api(base, method, p, body) {
  const r = await fetch(base + '/api/' + p, { method, headers: body ? { 'content-type': 'application/json' } : undefined, body: body ? JSON.stringify(body) : undefined });
  const data = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(`${method} ${p} → ${r.status}: ${data.error || ''}`);
  return data;
}

module.exports = { startServer, ok, api, wait, get };
