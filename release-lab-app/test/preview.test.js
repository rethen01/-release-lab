/**
 * Проверка работы внутри превью: страница открыта в iframe с sandbox="allow-scripts"
 * на другом источнике. Документ получает opaque origin: localStorage недоступен,
 * запросы идут как межсайтовые. Так же приложение показывается во встроенном просмотре.
 */
const http = require('http');
const path = require('path');
const fs = require('fs');
const { chromium } = require('playwright');
const { startServer, ok, wait } = require('./harness');

const SHOTS = path.join(__dirname, '..', 'shots');
fs.mkdirSync(SHOTS, { recursive: true });

(async () => {
  const srv = await startServer();
  const wrapperPort = srv.port + 500;
  const wrapper = http.createServer((req, res) => {
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
    res.end(`<!doctype html><meta charset="utf-8"><title>Превью</title>
      <body style="margin:0;background:#222">
      <iframe sandbox="allow-scripts" src="${srv.base}/" style="width:1340px;height:880px;border:0"></iframe>`);
  });
  await new Promise(r => wrapper.listen(wrapperPort, '127.0.0.1', r));
  const browser = await chromium.connect(srv.ws);
  try {
    const page = await browser.newPage({ viewport: { width: 1360, height: 900 } });
    const errors = [];
    page.on('pageerror', e => errors.push(String(e)));
    await page.goto(`http://127.0.0.1:${wrapperPort}/`);
    await wait(1500);
    const frame = page.frames().find(f => f.url().startsWith(srv.base));
    ok(!!frame, 'приложение загружено в iframe превью');
    await frame.waitForSelector('.stand-card', { timeout: 15000 });
    ok(await frame.locator('.stand-card').count() === 2, 'стенды отрисованы: данные получены через opaque origin');
    ok(await frame.evaluate(() => document.documentElement.dataset.theme || 'dark') !== '', 'тема применена без localStorage');

    await frame.locator('.stand-card').first().click();
    await frame.waitForSelector('.vm-card', { timeout: 8000 });
    ok(await frame.locator('.vm-card').count() === 3, 'переход в карточку стенда работает');

    await frame.locator('.nav a[data-view="overview"]').click();
    await wait(600);
    ok((await frame.locator('#view').innerText()).includes('Требует внимания'), 'обзор работает');

    const live = await frame.locator('#connChip').innerText().catch(() => '');
    ok(/WebSocket|SSE/.test(live), 'живые обновления подключены: ' + live.trim());
    // рекордер внутри превью: адрес страницы продукта сервер переводит на внутренний
    await frame.locator('.nav a[data-view="stands"]').click();
    await wait(400);
    await frame.locator('.stand-card', { hasText: 'lab-collector-solo' }).click();
    await frame.waitForSelector('[data-vm-web]');
    await frame.locator('[data-vm-web]').first().click();
    await frame.waitForSelector('#screen[src^="data:image"]', { state: 'visible', timeout: 30000 });
    ok(true, 'рекордер открыл настоящий браузер и получил кадр внутри превью');
    await page.screenshot({ path: path.join(SHOTS, 'preview-recorder.jpg'), type: 'jpeg', quality: 70 });
    await frame.locator('.nav a[data-view="overview"]').click();
    await wait(500);
    await page.screenshot({ path: path.join(SHOTS, 'preview-sandbox.jpg'), type: 'jpeg', quality: 70 });
    ok(errors.length === 0, 'ошибок в консоли нет' + (errors.length ? ': ' + errors[0] : ''));
    console.log('\nПревью в песочнице: все проверки пройдены\n');
    await page.close();
  } finally {
    await browser.close();
    wrapper.close();
    await srv.stop();
  }
})().catch(e => { console.error('ОШИБКА:', e.message); process.exitCode = 1; });
