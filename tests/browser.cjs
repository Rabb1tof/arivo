// Run with an isolated Chromium installation. This fixture has no privileged socket.
const { chromium } = require('playwright');
const { spawn } = require('node:child_process');
const { randomBytes } = require('node:crypto');
const { createInterface } = require('node:readline');
const assert = require('node:assert/strict');
const path = require('node:path');
const assertNoOverflow = async (page) =>
  assert.ok(
    await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
    'horizontal overflow at ' + page.viewportSize().width,
  );

const { totp } = require('./otp.cjs');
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
    const saveCoverage = await require('./ui_coverage.cjs').startCoverage(page, 'browser');
    const by = (s) => page.locator(s);
    page.setDefaultTimeout(7500);
    page.on('pageerror', (err) => consoleErrors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text().slice(0, 200));
    });
    const shot = async (name) => {
      await by('#toast.show').waitFor({ state: 'hidden' });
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
      await by('#side [aria-current=page][data-id="' + k + '"]').waitFor();
      await page.waitForFunction(() => !document.querySelector('#view[aria-busy]'));
      assert.equal(await by('.page-error').count(), 0, 'page load failed: ' + k);
    };
    // WSL localhost forwarding can lag behind a successful in-guest health check.
    const maxAttempts = win ? 12 : 3;
    for (let n = 0; n < maxAttempts; n++) {
      try {
        await page.goto(data.url, { waitUntil: 'domcontentloaded' });
        break;
      } catch (e) {
        if (n === maxAttempts - 1 || !String(e).includes('ERR_CONNECTION_REFUSED')) throw e;
        await new Promise((r) => setTimeout(r, 500));
      }
    }
    await by('[name=code]').waitFor();
    await shot('activation');
    await by('[data-form=begin] [name=name]').fill('owner');
    await by('[name=code]').fill(data.code);
    await by('[data-form=begin] button[type=submit]').click();
    const secret = await by('details.enroll code').textContent();
    const password = randomBytes(18).toString('hex');
    await by('[data-form=activate] input[name=password]').fill(password);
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
    for (const [sensor, label] of [
      ['cpu', 'Процессор'],
      ['ram', 'Память'],
      ['disk', 'Диск'],
    ]) {
      await by('svg[data-plot=' + sensor + ']').hover();
      await by('#arivoSample').filter({ hasText: label }).waitFor();
    }
    const net = by('[data-action=inspect][data-id=net]');
    await net.locator('svg[data-plot=net]').click();
    await by('[data-action=range][data-id="86400"]').click();
    await by('[data-action=range][data-id="86400"][aria-pressed=true]').waitFor();
    const chart = by('svg[data-detail=net][tabindex="0"]');
    await chart.focus();
    await page.keyboard.press('End');
    await by('#arivoSample').waitFor();
    assert.match(await by('#arivoSample').innerText(), /Исходящий/);
    await page.keyboard.press('ArrowLeft');
    assert.equal(await chart.getAttribute('aria-describedby'), 'arivoSample');
    await page.keyboard.press('Escape');
    await by('#arivoSample').waitFor({ state: 'hidden' });
    await by('[data-action=range][data-id="3600"]').click();
    await nav('overview');
    await by('.hero').waitFor();
    console.log('ok  browser_change_history_window_and_use_chart_by_keyboard');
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
    await nav('nodes');
    await by('[data-action=invite]').click();
    await by('dialog [name=name]').fill('extra-node');
    await by('dialog [name=address]').fill(data.agent);
    await by('dialog [name=local]').check();
    assert.equal(await by('dialog [name=control]').isChecked(), false);
    assert.equal(await by('dialog [name=updates]').isVisible(), false);
    await by('dialog [name=control]').check();
    await by('dialog [name=updates]').check();
    await by('dialog [name=control]').uncheck();
    await by('dialog button[type=submit]').click();
    await by('#invitation').waitFor();
    assert.ok((await by('#invitation').inputValue()).trim().length > 64);
    assert.ok(!(await by('dialog pre').innerText()).includes('--updates'));
    assert.ok(!(await by('dialog pre').innerText()).includes('--control'));
    await page.keyboard.press('Escape');
    await by('[data-action=stop-fleet]').click();
    await by('dialog [data-action=confirm]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    console.log('ok  browser_invite_defaults_to_observation_and_explicitly_closes_listener');
    await nav('domains');
    await by('[data-action=bind]').click();
    await by('dialog').filter({ hasText: 'Нужен запущенный проект' }).waitFor();
    await page.keyboard.press('Escape');
    await by('[name=zone]').fill('Demo.Test');
    await by('[data-form=zone] button[type=submit]').click();
    await by('#toast').filter({ hasText: 'Настройки сохранены' }).waitFor();
    await nav('settings');
    assert.equal(await by('[name=zone]').inputValue(), 'demo.test');
    await by('[data-action=go][data-id=usage]').click();
    await by('#overhead').waitFor();
    await nav('overview');
    await by('[data-action=go][data-id=events]').first().click();
    await by('#view').filter({ hasText: 'Журнал событий' }).waitFor();
    await nav('integrations');
    await by('[data-action=go][data-id=deliveries]').click();
    await by('#view').filter({ hasText: 'Последние отправки' }).waitFor();
    await by('[data-action=go][data-id=integrations]').first().click();
    await by('.connectorgrid').waitFor();
    console.log('ok  browser_default_domain_events_usage_and_delivery_history');
    await by('[data-action=channel][data-id=telegram]').click();
    await by('dialog [name=secret]').waitFor();
    await page.keyboard.press('Escape');
    await by('[data-action=channel][data-id=webhook]').click();
    const endpoint = 'https://receiver.invalid/fixture-' + randomBytes(8).toString('hex');
    await by('dialog [name=secret]').fill(endpoint);
    await by('dialog button[type=submit]').click();
    await by('[data-action=test-channel][data-id=webhook]').waitFor();
    await by('[data-action=channel][data-id=webhook]').click();
    assert.equal(await by('dialog [name=secret]').inputValue(), '');
    assert.ok(!(await page.content()).includes(endpoint));
    await page.keyboard.press('Escape');
    await nav('alerts');
    await by('[name=summary-webhook]').check();
    await by('[name=daily]').uncheck();
    await by('[name=minutes]').fill('8');
    await by('[name=traffic_gb]').fill('75');
    await by('[data-form=rules] button[type=submit]').click();
    await by('#toast').filter({ hasText: 'Правила сохранены' }).waitFor();
    await nav('traffic');
    await by('#view').filter({ hasText: 'из 75 ГБ' }).waitFor();
    await nav('alerts');
    assert.equal(await by('[name=summary-webhook]').isChecked(), true);
    assert.equal(await by('[name=minutes]').inputValue(), '8');
    await nav('integrations');
    await by('[data-action=channel][data-id=webhook]').click();
    await by('dialog [data-action=disconnect]').click();
    await by('dialog [data-action=confirm]').click();
    await by('[data-action=test-channel][data-id=webhook]').waitFor({ state: 'detached' });
    await nav('alerts');
    await by('[data-form=rules]').waitFor();
    assert.equal(await by('[name=summary-webhook]').count(), 0);
    console.log('ok  browser_alert_routing_traffic_limit_and_redacted_channel_lifecycle');
    await nav('settings');
    await by('[data-action=storage][data-id="5"]').click();
    await by('[data-action=storage][data-id="5"][aria-pressed=true]').waitFor();
    await by('[data-action=go][data-id=updates]').click();
    await by('[data-action=check-release]').waitFor();
    await shot('updates');
    console.log('ok  browser_all_sections_and_storage_policy');
    await nav('settings');
    await by('[data-action=palette][data-id="1"]').click();
    await by('[data-action=palette][data-id="1"][aria-pressed=true]').waitFor();
    await by('[data-action=base][data-id="1"]').click();
    await by('[data-action=base][data-id="1"].selected').waitFor();
    await by('[data-action=reset-colors]').click();
    await by('[data-action=base][data-id="0"].selected').waitFor();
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
    await by('[data-action=choose-image]').click();
    await by('dialog [data-action=fit][data-id=stretch]').click();
    await by('dialog [data-change=upload]').setInputFiles(
      path.join(__dirname, '..', 'web', 'landscapes', '3.webp'),
    );
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('#scene.selectedArt').waitFor();
    await saveCoverage(true);
    await page.reload();
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[data-form=login] [name=password]').fill(password);
    await by('[data-form=login] [name=otp]').fill(totp(secret, 1));
    await by('[data-form=login] button[type=submit]').click();
    await by('#scene.selectedArt').waitFor();
    assert.equal(await by('html').getAttribute('data-theme'), 'light');
    await by('[data-action=choose-image]').click();
    await by('dialog [data-action=use-current]').waitFor();
    assert.equal(
      await by('dialog [data-action=fit][data-id=stretch]').getAttribute('aria-pressed'),
      'true',
    );
    await by('dialog [data-action=picture][data-id="0"]').click();
    await by('#scene:not(.selectedArt)').waitFor();
    console.log('ok  browser_custom_panorama_fit_and_theme_survive_sign_in');
    assert.deepEqual(consoleErrors, []);
    if (!process.env.ARIVO_NO_PASSKEY_TEST) {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('WebAuthn.enable');
      const newAuthenticator = () =>
        cdp.send('WebAuthn.addVirtualAuthenticator', {
          options: {
            protocol: 'ctap2',
            transport: 'internal',
            hasResidentKey: true,
            hasUserVerification: true,
            isUserVerified: true,
            automaticPresenceSimulation: true,
          },
        });
      const firstAuthenticator = await newAuthenticator();
      await saveCoverage(true);
      await page.goto(data.url.replace('127.0.0.1', 'localhost'));
      await by('[data-form=login]').waitFor();
      // Reset only the throwaway fixture to permit this different test origin.
      child.stdin.write('reset\n');
      const line = await new Promise((resolve) =>
        createInterface({ input: child.stdout }).once('line', resolve),
      );
      const recovery = JSON.parse(line);
      await saveCoverage(true);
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
      await cdp.send('WebAuthn.removeVirtualAuthenticator', firstAuthenticator);
      await newAuthenticator();
      await nav('settings');
      await by('[data-action=add-key]').click();
      await by('#toast').filter({ hasText: 'Ключ доступа добавлен' }).waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('[data-action=passkey-login]').click();
      await by('[data-action=add-key]').waitFor();
      await nav('overview');
      await by('.hero').waitFor();
      assert.deepEqual(consoleErrors, []);
      console.log('ok  browser_sign_in_with_a_second_passkey');
    }
    await saveCoverage();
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
