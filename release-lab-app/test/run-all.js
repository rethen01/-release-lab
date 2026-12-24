/** Последовательный прогон наборов проверок. Тесты поднимают собственные экземпляры приложения. */
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { chromium } = require('playwright');

// Один Chromium на весь прогон. Если приложение уже запущено — берём его браузер,
// иначе поднимаем свой: в контейнере 1 ГБ памяти, второй экземпляр роняет вкладки.
async function sharedBrowser() {
  const ep = path.join(__dirname, '..', 'data', 'db-browser.json');
  try {
    const ws = JSON.parse(fs.readFileSync(ep, 'utf8')).ws;
    const b = await chromium.connect(ws);
    await b.close();   // у подключённого браузера это отсоединение, чужой браузер живёт дальше
    console.log('Браузер: используется экземпляр запущенного приложения');
    return { ws, close: async () => {} };
  } catch {}
  const server = await chromium.launchServer({ headless: true, args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--renderer-process-limit=2'] });
  console.log('Браузер: поднят отдельный экземпляр для прогона');
  return { ws: server.wsEndpoint(), close: () => server.close() };
}

const suites = [
  ['API и движок', 'api.test.js'],
  ['Интерфейс сквозным прогоном', 'e2e.test.js'],
  ['Работа во встроенном превью (песочница)', 'preview.test.js']
];

function run(file, ws) {
  return new Promise(resolve => {
    const p = spawn(process.execPath, [path.join(__dirname, file)], { cwd: path.join(__dirname, '..'), stdio: 'inherit', env: { ...process.env, RL_BROWSER_WS: ws } });
    p.on('exit', code => resolve(code || 0));
  });
}

(async () => {
  let failed = 0;
  const shared = await sharedBrowser();
  for (const [title, file] of suites) {
    console.log('\n════ ' + title + ' ════');
    if (await run(file, shared.ws)) failed++;
    await new Promise(r => setTimeout(r, 1500));   // даём памяти освободиться между наборами
  }
  await shared.close();
  console.log(failed ? `\nЕсть провалы: ${failed} из ${suites.length} наборов\n` : `\nВсе наборы пройдены (${suites.length} из ${suites.length})\n`);
  process.exit(failed ? 1 : 0);
})();
