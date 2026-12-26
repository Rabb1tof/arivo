// Static site assets and API replies are intercepted by the shared fixture.
const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require('playwright');
const { fixture, origin } = require('./control_fixture.cjs');

async function run(browser, touch) {
  const page = await browser.newPage({
    locale: 'ru-RU',
    hasTouch: touch,
    isMobile: touch,
    viewport: touch ? { width: 320, height: 640 } : { width: 1280, height: 840 },
  });
  const api = await fixture(page);
  const hits = await require('./ui_coverage.cjs').startCoverage(
    page,
    touch ? 'tooltips-mobile' : 'tooltips',
  );
  page.setDefaultTimeout(6000);
  await page.addInitScript((origin) => {
    if (location.origin === origin)
      sessionStorage.setItem(
        'arivo-session',
        JSON.stringify({ tab: 's'.repeat(43), node: 'local' }),
      );
  }, origin);
  const by = (selector) => page.locator(selector);
  const bubble = by('.help-popup[role=tooltip]');
  const act = (button) => (touch ? button.tap() : button.click());
  const closed = () => bubble.waitFor({ state: 'detached' });
  const load = (route) => page.goto(origin + '/#' + route);
  const shown = async (button, pattern, shot) => {
    await bubble.waitFor();
    assert.equal(await bubble.count(), 1);
    assert.match(await bubble.innerText(), pattern);
    assert.equal(await button.getAttribute('aria-describedby'), await bubble.getAttribute('id'));
    assert.ok(
      await bubble.evaluate((el) => {
        const r = el.getBoundingClientRect();
        return (
          r.left >= 0 &&
          r.right <= innerWidth + 1 &&
          r.top >= 0 &&
          r.bottom <= innerHeight + 1 &&
          el.scrollWidth <= el.clientWidth + 1 &&
          document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) === el
        );
      }),
      'Hint is visible, in the viewport, above the dialog',
    );
    if (shot && process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({
        path: path.join(process.env.ARIVO_SCREENSHOTS, shot + (touch ? '-mobile' : '') + '.png'),
        animations: 'disabled',
      });
  };
  await load('integrations');
  const telegram = by('.channel').filter({ hasText: 'Telegram' }).locator('.contextHelp');
  await telegram.waitFor();
  assert.ok(!(await by('#view').innerText()).includes('токен бота'));
  if (!touch) {
    await telegram.hover();
    await shown(telegram, /токен бота/, 'tips-hover');
    await bubble.hover();
    await shown(telegram, /токен бота/);
    await page.mouse.move(2, 2);
    await closed();
    assert.equal(await telegram.getAttribute('aria-describedby'), null);
    // Moving directly between help buttons transfers the one active hint.
    const discord = by('.channel').filter({ hasText: 'Discord' }).locator('.contextHelp');
    await telegram.hover();
    await shown(telegram, /токен бота/);
    await discord.hover();
    await shown(discord, /вебхук.*Discord/);
    assert.equal(await telegram.getAttribute('aria-describedby'), null);
    await page.mouse.move(2, 2);
    await closed();
    assert.equal(await discord.getAttribute('aria-describedby'), null);
    await telegram.focus();
    await shown(telegram, /токен бота/);
    await page.keyboard.press('Tab');
    await closed();
    assert.equal(await telegram.getAttribute('aria-describedby'), null);
  }
  await act(telegram);
  await shown(telegram, /токен бота/, 'tips-channel');
  await act(telegram);
  await closed();
  await act(telegram);
  await act(by('h1'));
  await closed();
  await act(telegram);
  await load('nodes');
  await by('[data-action=invite]').waitFor();
  await closed();
  await act(by('[data-action=invite]'));
  const name = by('dialog [name=name]');
  await name.fill('qa-node');
  const control = by('dialog [name=control]');
  const help = by('dialog [aria-label="Разрешения на управление агентом"]');
  if (!touch) {
    await control.focus();
    await page.keyboard.press('Tab');
    await shown(help, /подтвердить управление/);
    await page.keyboard.press('Escape');
    await closed();
  }
  await act(help);
  await shown(help, /подтвердить управление/, 'tips-dialog');
  assert.ok(
    await control.evaluate((el) => {
      const row = el.closest('label').getBoundingClientRect();
      const tip = document.querySelector('#arivo-tooltip').getBoundingClientRect();
      return tip.bottom <= row.top || tip.top >= row.bottom;
    }),
    'A wrapped control label stays readable',
  );
  assert.equal(await control.isChecked(), false);
  assert.equal(await by('dialog[open]').count(), 1);
  await page.keyboard.press('Escape');
  await closed();
  assert.equal(await by('dialog[open]').count(), 1);
  assert.equal(await name.inputValue(), 'qa-node');
  assert.equal(api.commands('panel/invite').length, 0);
  await page.keyboard.press('Escape');
  await load('cleanup');
  const protection = by('[data-action=protection]');
  await act(protection);
  await shown(protection, /резервные копии/);
  assert.equal(await by('dialog[open]').count(), 0);
  await page.keyboard.press('Escape');
  await closed();
  await load('integrations');
  await act(by('[data-action=channel][data-id=telegram]'));
  const select = by('dialog [name=chart_hours]');
  const initial = await select.inputValue();
  const tip = by('dialog .field-help button').last();
  await act(tip);
  await shown(tip, /всем серверам/);
  assert.equal(await select.inputValue(), initial);
  assert.equal(await by('.choice-list').count(), 0);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await load('services');
  const history = by('#service-rows [aria-label="Запись истории включена"]').first();
  await act(history);
  await shown(history, /Запись истории включена/);
  await page.keyboard.press('Escape');
  api.enablePlacements();
  await load('deploy');
  const servers = by('.also-deploy');
  const info = servers.locator('.contextHelp');
  await act(info);
  await shown(info, /отдельный инстанс/);
  assert.equal(await servers.evaluate((el) => el.open), false);
  await page.keyboard.press('Escape');
  await act(servers.locator('summary span'));
  await servers.locator('[name=additional][value=edge]').check();
  assert.equal(await info.count(), 1);
  assert.equal(api.commands('deploy').length, 0);
  let scheme = 'http',
    mode = 'direct',
    enabled = true;
  await page.route(origin + '/api/v1/panel/access', (route) =>
    route.fulfill({
      json: {
        mode,
        ip_origin: scheme + '://192.168.10.13:8731',
        ip_enabled: enabled,
        tls: scheme === 'https',
        domains: ['panel.arivo.test'],
        local_port: 8731,
      },
    }),
  );
  await load('addresses');
  const net = by('.network-info');
  await net.waitFor();
  assert.match(await net.innerText(), /HTTP не шифрует/);
  assert.doesNotMatch(await by('#view').innerText(), /Прямой HTTPS|публичн/iu);
  assert.match(await by('#view dl').first().innerText(), /HTTP по IP/);
  mode = 'domain';
  await hits(true);
  await page.reload();
  await net.waitFor();
  assert.match(await by('#view dl').first().innerText(), /Домены и HTTP по IP/);
  enabled = false;
  await hits(true);
  await page.reload();
  await act(by('[name=public_ip]'));
  assert.match(await by('dialog').innerText(), /Пароль и сеанс доступны для перехвата/);
  await page.keyboard.press('Escape');
  assert.equal(api.commands('panel/access-ip').length, 0);
  scheme = 'https';
  enabled = true;
  await hits(true);
  await page.reload();
  await net.waitFor();
  assert.match(await by('#view dl').first().innerText(), /Домены и HTTPS по IP/);
  assert.doesNotMatch(await net.innerText(), /HTTP не шифрует/);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  api.check();
  await hits();
  await page.close();
  console.log(
    'ok  tooltips_' + (touch ? 'touch' : 'hover_keyboard') + '_dialog_and_private_ip_scheme',
  );
}

(async () => {
  const browser = await chromium.launch({ headless: true });
  try {
    await run(browser, false);
    await run(browser, true);
  } finally {
    await browser.close();
  }
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
