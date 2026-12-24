// Run with an isolated Chromium installation. This fixture has no privileged socket.
const { chromium } = require('playwright');
const { spawn } = require('node:child_process');
const { createHmac, randomBytes } = require('node:crypto');
const { createInterface } = require('node:readline');
const assert = require('node:assert/strict');
const path = require('node:path');
const assertNoOverflow = async (page) =>
  assert.ok(
    await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
    'horizontal overflow at ' + page.viewportSize().width,
  );

function totp(key) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const bits = Array.from(key, (c) => alphabet.indexOf(c).toString(2).padStart(5, '0')).join('');
  const bytes = Buffer.from(bits.match(/.{8}/g).map((s) => parseInt(s, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const mac = createHmac('sha1', bytes).update(counter).digest();
  return String((mac.readUInt32BE(mac[19] & 15) & 0x7fffffff) % 1000000).padStart(6, '0');
}
async function run() {
  const win = process.platform === 'win32';
  const binary = process.argv[2] || 'target/debug/arivo';
  const child = spawn(
    win ? 'wsl.exe' : 'python3',
    [...(win ? ['-d', 'Ubuntu', '--exec', 'python3'] : []), 'tests/ui_fixture.py', binary],
    { stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true },
  );
  let browser;
  try {
    const consoleErrors = [];
    const data = await new Promise((resolve, reject) => {
      const stream = createInterface({ input: child.stdout });
      stream.once('line', (line) => resolve(JSON.parse(line)));
      child.once('exit', () => reject(Error('UI fixture not available')));
    });
    browser = await chromium.launch({ headless: true });
    const page = await browser.newPage({ viewport: { width: 1440, height: 940 }, locale: 'ru-RU' });
    const by = (s) => page.locator(s);
    page.setDefaultTimeout(7500);
    page.on('pageerror', (err) => consoleErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text().slice(0, 200));
    });
    const shot = async (name) => {
      await page.evaluate(() =>
        Promise.all(
          document
            .getAnimations()
            .filter((x) => Number.isFinite(x.effect.getTiming().iterations))
            .map((x) => x.finished.catch(() => {})),
        ),
      );
      if (process.env.ARIVO_SCREENSHOTS)
        await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, name + '.png') });
    };
    const nav = async (k) => {
      await by('#side .navitem[data-action=go][data-id="' + k + '"]').click();
      await page.waitForFunction(() => !document.querySelector('#view[aria-busy]'));
      assert.equal(await by('.page-error').count(), 0, 'page load failed: ' + k);
    };
    for (let n = 0; n < 3; n++) {
      try {
        await page.goto(data.url, { waitUntil: 'domcontentloaded' });
        break;
      } catch (e) {
        if (n === 2) throw e;
        await new Promise((r) => setTimeout(r, 500));
      }
    }
    await by('[name=code]').waitFor();
    await shot('activation');
    await by('[name=code]').fill(data.code);
    await by('[data-form=begin] button[type=submit]').click();
    const secret = await by('details.enroll code').textContent();
    await by('[data-form=activate] input[name=password]').fill(randomBytes(18).toString('hex'));
    await by('[data-form=activate] input[name=otp]').fill(totp(secret));
    await by('[data-form=activate] button[type=submit]').click();
    await by('.hero').waitFor();
    await by('svg.spark path').first().waitFor({ state: 'attached' });
    assert.equal(await by('.metric').count(), 4);
    await shot('overview');
    await assertNoOverflow(page);
    await by('[data-plot=net]').hover();
    const tip = await by('#arivoSample').innerText();
    assert.ok(tip.includes('Входящий') && tip.includes('Исходящий'));
    console.log('ok  browser_activation_graphs_and_network_tooltip');
    await by('[data-action=choose-image]').click();
    await by('[data-action=picture][data-id="5"]').click();
    await by('#scene.selectedArt').waitFor();
    await by('[data-action=rail]').click();
    await by('[data-action=mode][data-id=compact]').click();
    await by('.summary').waitFor();
    await by('[data-action=mode][data-id=panorama]').click();
    await by('.hero').waitFor();
    await nav('services');
    await by('#service-rows').waitFor();
    await shot('services');
    await nav('projects');
    await by('[data-id=deploy]').first().click();
    await by('[name=method]').selectOption('systemd');
    assert.equal(await by('[name=build]').isVisible(), true);
    await by('[name=method]').selectOption('compose');
    assert.equal(await by('[name=service]').isVisible(), true);
    await by('[name=project]').fill('test');
    await by('.contextHelp').first().click();
    await page.keyboard.press('Escape');
    assert.equal(await by('[name=project]').inputValue(), 'test');
    await shot('deployment');
    console.log('ok  browser_switch_launch_method_and_keep_draft');
    for (const [pageName, element] of [
      ['nodes', '[data-action=invite]'],
      ['domains', '[data-action=bind]'],
      ['cleanup', '[data-action=preview-clean]'],
      ['traffic', '#view .card'],
      ['security', '#security-list'],
      ['alerts', '[data-form=rules]'],
      ['integrations', '.connectorgrid'],
    ]) {
      await nav(pageName);
      await by(element).first().waitFor();
      await assertNoOverflow(page);
      if (['nodes', 'alerts', 'integrations', 'cleanup'].includes(pageName)) await shot(pageName);
    }
    await by('[data-action=channel][data-id=telegram]').click();
    await by('dialog [name=secret]').waitFor();
    await page.keyboard.press('Escape');
    await nav('settings');
    await by('[data-action=storage][data-id="5"]').click();
    await by('[data-action=storage][data-id="5"][aria-pressed=true]').waitFor();
    await by('[data-action=go][data-id=updates]').click();
    await by('[data-action=check-release]').waitFor();
    await shot('updates');
    console.log('ok  browser_all_sections_and_storage_policy');
    await nav('settings');
    await by('[data-action=theme][data-id=light]').click();
    await by('html[data-theme=light]').waitFor();
    await shot('settings');
    await nav('overview');
    await page.setViewportSize({ width: 390, height: 844 });
    await by('#scene').waitFor();
    await assertNoOverflow(page);
    assert.ok(
      await page.evaluate(
        () =>
          document.querySelector('#head').getBoundingClientRect().bottom <=
          document.querySelector('#view .switchView').getBoundingClientRect().top + 1,
      ),
      'title overlaps mobile tabs',
    );
    await shot('phone');
    await page.setViewportSize({ width: 1280, height: 850 });
    assert.deepEqual(consoleErrors, []);
    if (!process.env.ARIVO_NO_PASSKEY_TEST) {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('WebAuthn.enable');
      await cdp.send('WebAuthn.addVirtualAuthenticator', {
        options: {
          protocol: 'ctap2',
          transport: 'internal',
          hasResidentKey: true,
          hasUserVerification: true,
          isUserVerified: true,
          automaticPresenceSimulation: true,
        },
      });
      await page.goto(data.url.replace('127.0.0.1', 'localhost'));
      await by('[data-form=login]').waitFor();
      // Reset only the throwaway fixture to permit this different test origin.
      child.stdin.write('reset\n');
      const line = await new Promise((resolve) =>
        createInterface({ input: child.stdout }).once('line', resolve),
      );
      const recovery = JSON.parse(line);
      await page.reload();
      await by('[data-action=recover]').click();
      await by('[name=code]').fill(recovery.code);
      await by('[data-form=begin] button[type=submit]').click();
      await by('[data-action=activate-key]').click();
      await by('.hero').waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('[data-action=passkey-login]').click();
      await by('.hero').waitFor();
      console.log('ok  browser_passkey_registration_and_login');
    }
    console.log('ok  browser_panorama_theme_mobile_and_no_exceptions');
  } finally {
    child.stdin.end();
    await browser?.close();
  }
}
run().catch((e) => {
  console.error(e.message.slice(0, 500));
  process.exitCode = 1;
});
