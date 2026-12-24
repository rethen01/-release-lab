/** Сквозной прогон интерфейса настоящим браузером: запись → сценарий → запуск → проверка. */
const path = require('path');
const fs = require('fs');
const { chromium } = require('playwright');
const { startServer, ok, api, wait } = require('./harness');

const SHOTS = path.join(__dirname, '..', 'shots');
fs.mkdirSync(SHOTS, { recursive: true });

(async () => {
  const srv = await startServer();
  const B = srv.base;
  // Подключаемся к Chromium самого приложения: второй браузер не помещается в лимит памяти.
  const boot0 = await api(B, 'GET', 'bootstrap');
  const browser = await chromium.connect(srv.ws);
  try {
    // координаты элементов на странице продукта при 1280x800
    const probe = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    const lab = boot0.workspaces.find(w => w.kind === 'lab');
    const solo = boot0.stands.find(s => s.name === 'lab-collector-solo');
    const soloVm = solo.vms[0];
    await probe.goto(`${B}/product/${soloVm.id}`);
    const bb = async sel => { const r = await probe.locator(sel).boundingBox(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; };
    const hostBox = await bb('#hostname'), dcBox = await bb('#dc'), saveBox = await bb('[data-testid="save"]');
    await probe.close();

    const page = await browser.newPage({ viewport: { width: 1360, height: 900 } });
    const errors = [];
    page.on('pageerror', e => errors.push(String(e)));
    await page.goto(B);
    await page.waitForSelector('.stand-card', { timeout: 15000 });

    console.log('\n1. Стенды');
    ok(await page.locator('.stand-card').count() === 2, 'в лаборатории показаны два стенда');
    await page.locator('.stand-card', { hasText: 'lab-pam-full' }).click();
    await page.waitForSelector('.vm-card');
    ok(await page.locator('.vm-card').count() === 3, 'карточка стенда показывает три ВМ');
    ok((await page.locator('.links').innerText()).includes('управление'), 'показаны связи между компонентами');
    await page.screenshot({ path: path.join(SHOTS, 'stand.jpg'), type: 'jpeg', quality: 70 });

    console.log('\n2. Запись веб-настройки');
    await page.locator('.nav a[data-view="stands"]').click();
    await page.locator('.stand-card', { hasText: 'lab-collector-solo' }).click();
    await page.locator('[data-vm-web]').first().click();
    await page.waitForSelector('#screen[src^="data:image"]', { state: 'visible', timeout: 25000 });
    await page.waitForTimeout(1200);
    ok(await page.locator('#recBtn').isEnabled(), 'рекордер открыт, кнопка записи доступна');

    const rect = await page.locator('#screen').boundingBox();
    const k = rect.width / 1280;
    const clickAt = async p => { await page.mouse.click(rect.x + p.x * k, rect.y + p.y * k); await page.waitForTimeout(180); };
    await page.locator('#recBtn').click();
    await clickAt(hostBox);
    await page.keyboard.press('Control+a');
    await page.keyboard.type('collector-rec', { delay: 35 });
    await clickAt(dcBox);
    await page.keyboard.press('Control+a');
    await page.keyboard.type('10.20.1.10', { delay: 25 });
    await clickAt(saveBox);
    await page.waitForTimeout(700);
    await page.locator('#stopBtn').click();
    await page.waitForTimeout(400);
    const titles = await page.locator('.step-card .title').allTextContents();
    ok(titles.some(t => t.includes('Имя узла')), 'ввод Hostname записан как заполнение поля');
    ok(titles.some(t => t.includes('Сохранить настройки')), 'нажатие кнопки записано');
    const vals = await page.locator('.step-val code').allTextContents();
    ok(vals.includes('collector-rec'), 'значение видно в шагах: ' + vals.join(' | '));
    await page.screenshot({ path: path.join(SHOTS, 'recorder.jpg'), type: 'jpeg', quality: 70 });

    console.log('\n3. Параметризация и сохранение');
    const boxes = page.locator('.step-card input[type=checkbox]');
    for (let i = 0; i < await boxes.count(); i++) await boxes.nth(i).check();
    ok(await boxes.count() === 2, 'оба заполненных поля можно сделать параметрами');
    await page.locator('#scName').fill('Настройка из теста');
    await page.locator('#saveBtn').click();
    await page.waitForSelector('tbody tr', { timeout: 10000 });
    ok((await page.locator('#view').innerText()).includes('Настройка из теста'), 'сценарий появился в списке');

    console.log('\n4. Запуск на другой ВМ');
    await page.locator('tbody tr', { hasText: 'Настройка из теста' }).locator('[data-sc-run]').click();
    await page.waitForSelector('#rStand');
    await page.selectOption('#rStand', { label: 'lab-pam-full' });
    await page.waitForTimeout(200);
    const vmOptions = await page.locator('#rVm option').allTextContents();
    const targetIdx = vmOptions.findIndex(t => t.includes('collector-02'));
    await page.selectOption('#rVm', { index: targetIdx });
    await page.locator('[data-param="hostname"]').fill('collector-02-new');
    await page.locator('[data-param="domain_controller"]').fill('10.20.1.10');
    const mgmtInput = page.locator('[data-param="management_server"]');
    if (await mgmtInput.count()) await mgmtInput.fill('10.20.1.20');
    await page.locator('#mOk').click();
    await page.waitForSelector('.stage', { timeout: 10000 });
    let status = '';
    for (let i = 0; i < 40; i++) {
      await wait(500);
      status = await page.locator('.top .pill').first().innerText();
      if (!/выполняется/.test(status)) break;
    }
    ok(/готово/.test(status), 'выполнение завершилось успешно: ' + status);
    const stepRows = await page.locator('.step-row.ok').count();
    ok(stepRows >= 3, 'все записанные шаги отмечены как выполненные: ' + stepRows);
    await page.screenshot({ path: path.join(SHOTS, 'run.jpg'), type: 'jpeg', quality: 70 });

    const stands = await api(B, 'GET', 'stands');
    const full = stands.find(s => s.name === 'lab-pam-full');
    const c2 = full.vms.find(v => v.name.includes('collector-02'));
    ok(c2.config.hostname === 'collector-02-new', 'конфигурация второй ВМ изменена сценарием: ' + c2.config.hostname);
    ok(c2.config.configured === true, 'ВМ отмечена настроенной');

    console.log('\n5. Приёмка и обзор');
    await page.locator('.ws-switch button', { hasText: 'Приёмка' }).click();
    await page.waitForTimeout(500);
    await page.locator('.nav a[data-view="overview"]').click();
    await page.waitForTimeout(500);
    const overview = await page.locator('#view').innerText();
    ok(overview.includes('Требует внимания'), 'в обзоре есть блок «Требует внимания»');
    ok(/таймаут|ошибк/i.test(overview), 'показана причина ошибки приёмочного стенда');
    await page.screenshot({ path: path.join(SHOTS, 'overview-dark.jpg'), type: 'jpeg', quality: 70 });

    console.log('\n6. Логи, интеграции, настройки и тема');
    await page.locator('.nav a[data-view="logs"]').click();
    await page.waitForTimeout(400);
    ok(await page.locator('#logBox .line').count() > 0, 'журнал содержит записи');
    await page.locator('.nav a[data-view="integrations"]').click();
    await page.waitForTimeout(400);
    ok(await page.locator('[data-int]').count() >= 2, 'показаны интеграции пространства');
    await page.locator('[data-int]').first().locator('[data-test]').click();
    await page.waitForTimeout(900);
    ok((await page.locator('.toast').count()) > 0, 'проверка соединения даёт уведомление');
    await page.locator('.nav a[data-view="settings"]').click();
    await page.waitForTimeout(400);
    await page.locator('#mName').fill('e2e.user');
    await page.locator('#mAdd').click();
    await page.waitForTimeout(600);
    ok((await page.locator('#view').innerText()).includes('e2e.user'), 'участник добавлен через интерфейс');
    await page.locator('#themeBtn').click();
    await page.waitForTimeout(300);
    ok(await page.evaluate(() => document.documentElement.dataset.theme) === 'light', 'светлая тема включается');
    await page.locator('.nav a[data-view="overview"]').click();
    await page.waitForTimeout(400);
    await page.screenshot({ path: path.join(SHOTS, 'overview-light.jpg'), type: 'jpeg', quality: 70 });

    ok(errors.length === 0, 'ошибок в консоли нет' + (errors.length ? ': ' + errors[0] : ''));
    console.log('\nИнтерфейс: все проверки пройдены. Скриншоты в shots/\n');
  } finally {
    await browser.close();
    await srv.stop();
  }
})().catch(e => { console.error('ОШИБКА:', e.message); process.exitCode = 1; });
