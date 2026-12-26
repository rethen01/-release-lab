// Browser-only regression checks for the injected JS and product fixture.
// This does not start or validate the Rust API. Requires playwright + Chromium.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');
const root = path.resolve(__dirname, '../../..');
const template = fs.readFileSync(path.join(root, 'platform/web/product.html'), 'utf8');
const locatorJs = path.join(root, 'engine/js/replay.js');
const recorderJs = path.join(root, 'engine/js/recorder.js');
const malicious = '</script><img src=x onerror="window.__xss=1">';
const js = x => JSON.stringify(x).replaceAll('<', '\\u003c').replaceAll('>', '\\u003e').replaceAll('&', '\\u0026');
const html = template.replace(/\{\{(\w+)\}\}/g, (_, key) => ({
  VM_ID: js('vm_test'), VM_NAME: 'Fixture VM', PRODUCT: 'PAM', VM_IP: '127.0.0.1', VERSION: 'test',
  CONFIG: js({hostname: malicious}), DEMO_TOKEN: js('scoped-token'), CSRF: js('')
})[key]);
(async () => {
  const browser = await chromium.launch({ executablePath: process.env.RL_CHROMIUM || (fs.existsSync(chromium.executablePath()) ? chromium.executablePath() : '/usr/bin/chromium'), headless: true, args: ['--disable-dev-shm-usage', '--no-sandbox'] });
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', err => errors.push(err.message));
    await page.route('http://rl.test/product/vm_test', route => route.fulfill({ contentType: 'text/html', body: html }));
    let mode = 200, posted = null;
    await page.route('http://rl.test/api/vm/vm_test/config?demo_token=scoped-token', async route => {
      posted = route.request().postDataJSON();
      await route.fulfill({ status: mode, contentType: 'application/json', body: JSON.stringify(mode === 200 ? {...posted, configured: true} : {error:'denied'}) });
    });
    await page.goto('http://rl.test/product/vm_test');
    assert.equal(await page.locator('#hostname').inputValue(), malicious);
    assert.equal(await page.evaluate(() => window.__xss), undefined);
    console.log('PASS: script-context escaping, injected HTML stays data');
    await page.addScriptTag({path: locatorJs});
    assert.equal(await page.evaluate(() => window.__rlReplay.resolve({strategy:'id',value:'hostname'}).found), true);
    assert.equal(await page.evaluate(() => window.__rlReplay.resolve({strategy:'name',value:'hostname'}).found), true);
    console.log('PASS: ID and name locators in real Chromium');
    await page.evaluate(() => {window.actions=[]; window.__rlRecord = text => window.actions.push(JSON.parse(text));});
    await page.addScriptTag({path: recorderJs});
    await page.evaluate(() => window.__rlSetEnabled(true));
    await page.locator('#pwd').fill('must-not-leak');
    await page.locator('#hostname').focus();
    assert(!JSON.stringify(await page.evaluate(() => window.actions)).includes('must-not-leak'));
    assert(!JSON.stringify(await page.evaluate(() => window.__rlSnapshot())).includes('must-not-leak'));
    assert((await page.evaluate(() => window.actions)).some(a=>a.secret));
    console.log('PASS: recorder events and snapshot omit password value');
    await page.locator('#hostname').fill('actual-host');
    await page.locator('#saveBtn').click();
    await page.evaluate(() => window.__rlSavePending);
    assert.equal(posted.hostname, 'actual-host');
    assert.equal(await page.evaluate(() => window.__rlSavedConfig.configured), true);
    assert.equal(await page.locator('#ok').isVisible(), true);
    console.log('PASS: display success only after successful fixture response');
    mode = 403;
    await page.locator('#saveBtn').click();
    await page.evaluate(() => window.__rlSavePending);
    assert.equal(await page.evaluate(() => window.__rlSavedConfig), null);
    assert.equal(await page.locator('#ok').isVisible(), false);
    assert.deepEqual(errors, []);
    console.log('PASS: failed save does not claim success');
  } finally { await browser.close(); }
})().catch(err=>{ console.error(err); process.exitCode = 1; });
