/**
 * Браузер стенда: Chromium под управлением Playwright.
 *
 *  • интерактивная сессия — картинка через CDP Page.startScreencast (push, не поллинг),
 *    ввод через Input.dispatch*, запись семантических действий из DOM;
 *  • воспроизведение — штатные локаторы Playwright с подстановкой параметров.
 *
 * Один браузер на процесс, отдельный контекст на сессию.
 */
const { chromium } = require('playwright');
const recorderSource = require('./recorder');

const VK_PUNCT = { ' ': 32, '.': 190, ',': 188, '-': 189, '/': 191, ';': 186, '=': 187, '[': 219, ']': 221, '\\': 220, "'": 222, '`': 192 };
const VK_NAMED = { Enter: 13, Tab: 9, Backspace: 8, Escape: 27, Delete: 46, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Home: 36, End: 35, PageUp: 33, PageDown: 34 };
function vkFor(ch) {
  if (!ch) return 0;
  if (VK_NAMED[ch] != null) return VK_NAMED[ch];
  if (VK_PUNCT[ch] != null) return VK_PUNCT[ch];
  if (/^[a-z]$/i.test(ch)) return ch.toUpperCase().charCodeAt(0);
  return ch.charCodeAt(0);
}

/**
 * Один Chromium на процесс. Поднимается как Playwright-сервер: страницы ВМ, рекордер
 * и сквозные тесты работают в одном экземпляре — в контейнере жёсткий лимит памяти,
 * второй браузер приводит к падению вкладки. Адрес подключения пишется рядом с базой.
 */
const fs = require('fs');
const path = require('path');
let browserPromise = null, browserServer = null;
const endpointFile = () => (process.env.RL_DB || path.join(process.cwd(), 'data', 'db.json')).replace(/\.json$/, '-browser.json');

function getBrowser() {
  if (!browserPromise) {
    browserPromise = (async () => {
      // RL_BROWSER_WS — уже поднятый браузер (его используют наборы тестов, чтобы
      // не запускать второй Chromium рядом с working приложением).
      const ws = process.env.RL_BROWSER_WS;
      if (!ws) browserServer = await chromium.launchServer({ headless: true, args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--renderer-process-limit=2'] });
      const b = await chromium.connect(ws || browserServer.wsEndpoint());
      try {
        fs.mkdirSync(path.dirname(endpointFile()), { recursive: true });
        fs.writeFileSync(endpointFile(), JSON.stringify({ ws: ws || browserServer.wsEndpoint() }));
      } catch {}
      return b;
    })().catch(e => { browserPromise = null; throw e; });
  }
  return browserPromise;
}
const wsEndpoint = () => (browserServer ? browserServer.wsEndpoint() : null);
async function shutdown() {
  // Для подключённого браузера close() закрывает свои контексты и отсоединяется,
  // сам чужой браузер продолжает жить — это то, что нужно в режиме RL_BROWSER_WS.
  if (browserPromise) { try { await (await browserPromise).close(); } catch {} browserPromise = null; }
  if (browserServer) { try { await browserServer.close(); } catch {} browserServer = null; }
  try { fs.rmSync(endpointFile(), { force: true }); } catch {}
}

function locate(page, loc) {
  switch (loc.strategy) {
    case 'testid': return page.getByTestId(loc.value);
    case 'label': return page.getByLabel(loc.value, { exact: false });
    case 'placeholder': return page.getByPlaceholder(loc.value);
    case 'role': return page.getByRole(loc.value.role, { name: loc.value.name, exact: false });
    default: return page.locator(loc.value);
  }
}

/** Выполнение веб-шагов сценария на конкретной ВМ. */
async function executeSteps(url, steps, values = {}, onStep = () => {}) {
  const browser = await getBrowser();
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, locale: 'ru-RU', ignoreHTTPSErrors: true });
  const page = await context.newPage();
  const results = [];
  let ok = true;
  try {
    await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
    for (let i = 0; i < steps.length; i++) {
      const s = steps[i];
      const val = s.param ? (values[s.param] ?? '') : (s.value ?? '');
      const t0 = Date.now();
      try {
        const el = locate(page, s.locator).first();
        if (s.type === 'fill') await el.fill(String(val), { timeout: 8000 });
        else if (s.type === 'click') await el.click({ timeout: 8000 });
        else if (s.type === 'check') await el.check({ timeout: 8000 });
        else if (s.type === 'uncheck') await el.uncheck({ timeout: 8000 });
        else if (s.type === 'select') await el.selectOption(String(val), { timeout: 8000 });
        else if (s.type === 'press') await el.press(s.key || 'Enter', { timeout: 8000 });
        const r = { title: s.title, status: 'ok', ms: Date.now() - t0 };
        results.push(r); onStep(i, r);
      } catch (e) {
        const r = { title: s.title, status: 'error', ms: Date.now() - t0, error: String(e.message || e).split('\n')[0], output: String(e.message || e).split('\n').slice(0, 6).join('\n') };
        results.push(r); onStep(i, r);
        for (let j = i + 1; j < steps.length; j++) results.push({ title: steps[j].title, status: 'skipped' });
        ok = false; break;
      }
    }
  } catch (e) {
    results.push({ title: 'Открыть страницу продукта', status: 'error', ms: 0, error: String(e.message || e).split('\n')[0] });
    ok = false;
  }
  let saved = null;
  try { saved = await page.evaluate(() => window.__rlSavedConfig || null); } catch {}
  await context.close();
  return { ok, steps: results, saved };
}

/** Интерактивная сессия для рекордера. send — функция доставки события клиенту. */
function createSession(send, opts = {}) {
  let context, page, cdp;
  let recording = false, actions = [], startUrl = '', closed = false, streaming = false;

  const close = async () => { closed = true; try { if (context) await context.close(); } catch {} context = null; };

  async function open(url) {
    await close(); closed = false;
    actions = []; recording = false; startUrl = url;
    const browser = await getBrowser();
    context = await browser.newContext({ viewport: { width: 1280, height: 800 }, locale: 'ru-RU', ignoreHTTPSErrors: true });
    page = await context.newPage();
    cdp = await context.newCDPSession(page);
    await cdp.send('Runtime.enable');
    await cdp.send('Page.enable');
    await cdp.send('Runtime.addBinding', { name: '__rlRecord' });
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: recorderSource() });

    cdp.on('Runtime.bindingCalled', ev => {
      if (ev.name !== '__rlRecord') return;
      try {
        const a = JSON.parse(ev.payload);
        a.ts = Date.now(); a.id = 'a' + (actions.length + 1);
        const last = actions[actions.length - 1];
        if (a.type === 'fill' && last && last.type === 'fill' && JSON.stringify(last.locator) === JSON.stringify(a.locator)) {
          last.value = a.value;
          return send({ t: 'action-update', action: last, index: actions.length - 1 });
        }
        actions.push(a);
        send({ t: 'action', action: a, index: actions.length - 1 });
      } catch {}
    });

    // Кадры прореживаем: без ограничения поток JPEG забивает канал и память вкладки.
    // Подтверждаем каждый кадр (иначе скринкаст останавливается), отдаём не чаще ~14 к/с,
    // но последний кадр обязательно доставляем с задержкой — иначе статичная страница
    // осталась бы без картинки.
    let lastFrame = 0, pending = null, frameTimer = null;
    const emit = ev => {
      lastFrame = Date.now();
      send({ t: 'frame', data: ev.data, w: ev.metadata.deviceWidth, h: ev.metadata.deviceHeight });
    };
    cdp.on('Page.screencastFrame', async ev => {
      try { await cdp.send('Page.screencastFrameAck', { sessionId: ev.sessionId }); } catch {}
      if (closed) return;
      const left = 70 - (Date.now() - lastFrame);
      if (left <= 0) { pending = null; if (frameTimer) { clearTimeout(frameTimer); frameTimer = null; } emit(ev); return; }
      pending = ev;
      if (!frameTimer) frameTimer = setTimeout(() => {
        frameTimer = null;
        const p = pending; pending = null;
        if (p && !closed) emit(p);
      }, left);
    });

    page.on('framenavigated', f => {
      if (f !== page.mainFrame()) return;
      send({ t: 'url', url: f.url() });
      if (recording) cdp.send('Runtime.evaluate', { expression: 'window.__rlSetEnabled && window.__rlSetEnabled(true)' }).catch(() => {});
    });

    await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
    if (!streaming) {
      streaming = true;
      await cdp.send('Page.startScreencast', opts.lite
        ? { format: 'jpeg', quality: 55, maxWidth: 1100, maxHeight: 700, everyNthFrame: 1 }
        : { format: 'jpeg', quality: 62, maxWidth: 1280, maxHeight: 800, everyNthFrame: 1 });
    }
    send({ t: 'ready', url: page.url() });
  }

  async function handle(m) {
    try {
      switch (m.t) {
        case 'open': await open(m.url); break;
        case 'nav': await page.goto(m.url, { waitUntil: 'domcontentloaded' }); break;
        case 'rec':
          recording = !!m.on;
          if (recording) { actions = []; startUrl = page.url(); }
          await cdp.send('Runtime.evaluate', { expression: `window.__rlSetEnabled && window.__rlSetEnabled(${recording})` });
          send({ t: 'rec-state', on: recording });
          break;
        case 'mouse':
          await cdp.send('Input.dispatchMouseEvent', { type: m.kind, x: m.x, y: m.y, button: m.button || 'left', buttons: m.buttons ?? (m.kind === 'mousePressed' ? 1 : 0), clickCount: m.clickCount ?? (m.kind === 'mouseMoved' ? 0 : 1), deltaX: m.deltaX || 0, deltaY: m.deltaY || 0 });
          break;
        case 'key': {
          const vk = m.text && m.text.length === 1 ? vkFor(m.text) : (m.keyCode || vkFor(m.key));
          const base = { key: m.key, code: m.code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers: (m.shift ? 8 : 0) | (m.ctrl ? 2 : 0) | (m.alt ? 1 : 0) | (m.meta ? 4 : 0) };
          await cdp.send('Input.dispatchKeyEvent', m.kind === 'down'
            ? { type: m.text ? 'keyDown' : 'rawKeyDown', text: m.text || undefined, unmodifiedText: m.text || undefined, ...base }
            : { type: 'keyUp', ...base });
          break;
        }
        case 'insert': await cdp.send('Input.insertText', { text: m.text || '' }); break;
        case 'stop':
          recording = false;
          await cdp.send('Runtime.evaluate', { expression: 'window.__rlSetEnabled && window.__rlSetEnabled(false)' }).catch(() => {});
          send({ t: 'actions', actions, startUrl });
          break;
        case 'preview': {
          const r = await executeSteps(m.url, m.steps, m.values || {});
          send({ t: 'preview-done', ...r });
          break;
        }
        case 'eval': send({ t: 'eval-result', id: m.id, value: await page.evaluate(m.expr) }); break;
        case 'close': await close(); break;
      }
    } catch (e) {
      send({ t: 'error', message: String(e.message || e).split('\n')[0] });
    }
  }

  return { handle, close };
}

module.exports = { createSession, executeSteps, shutdown, getBrowser, wsEndpoint, endpointFile, recorderSource };
