// Static catalogs and four synthetic destinations. No delivery leaves the browser.
const assert = require('node:assert/strict');
const { randomUUID } = require('node:crypto');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
module.exports = async function channelLanguages(browser) {
  const page = await browser.newPage({ locale: 'de-DE', viewport: { width: 1440, height: 940 } });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const done = await startCoverage(page, 'channel-languages');
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const channels = {
    telegram: { address: '12345', chart_hours: 24, delete_commands: false, charts: true },
    discord: { charts: true, chart_hours: 6 },
    mail: {
      address: 'receiver@example.test',
      from: 'sender@example.test',
      server: 'mail.example.test',
      user: 'fixture',
      port: 465,
    },
    webhook: {},
  };
  for (const c of Object.values(channels))
    Object.assign(c, {
      enabled: true,
      has_secret: true,
      language: 'en',
      language_revision: randomUUID(),
    });
  const writes = [];
  const profile = [];
  const rules = {
    thresholds: [66, 75, 90],
    minutes: 2,
    traffic_gb: 1,
    daily: true,
    hour: 17,
    minute: 47,
    routes: { summary: ['telegram'] },
  };
  const savedRules = [];
  await page.route(origin + '/api/v1/panel/rules-set', (r) => {
    savedRules.push(r.request().postDataJSON());
    return r.fulfill({ json: { ok: true } });
  });
  await page.route(origin + '/api/v1/panel/channels', (r) =>
    r.fulfill({ json: { channels, rules } }),
  );
  await page.route(origin + '/api/v1/panel/channel-set', (r) => {
    const change = r.request().postDataJSON();
    writes.push(change);
    Object.assign(channels[change.channel], change.config, { language_revision: randomUUID() });
    return r.fulfill({ json: true });
  });
  await page.route(origin + '/api/v1/auth/language', (r) => {
    const data = r.request().postDataJSON();
    profile.push(data);
    return r.fulfill({ json: data });
  });
  const by = (s) => page.locator(s);
  const edit = (id) => by('[data-action=channel][data-id=' + id + ']').click();
  const test = (id) => by('[data-action=test-channel][data-id=' + id + ']').click();
  const select = by('dialog [name=message_language]');
  const view = by('dialog [data-message-preview]');
  const dismiss = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const submit = async () => {
    await by('dialog [type=submit]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  };
  const preview = async (tag) => {
    const text = {
      en: 'Arivo · Connection test',
      ru: 'Arivo · Проверка подключения',
      de: 'Arivo · Verbindungstest',
    };
    const example = view.locator('[lang=' + tag + '] b');
    await example.waitFor();
    assert.equal(await example.innerText(), text[tag]);
    const details = await view.locator('[data-message-details]').innerText();
    assert.match(details, /UTC/);
    assert.match(details, /Telegram|Discord|[Ww]ebhook|почта|Вебхук|E-Mail|Email/i);
  };
  const saved = (id, tag) => by('[data-message-language=' + id + '] [lang=' + tag + ']').waitFor();
  let release;
  try {
    await page.goto(origin + '/#integrations');
    await by('[data-form=handoff] [name=code]').fill('demo');
    await by('[data-form=handoff] [type=submit]').click();
    await saved('telegram', 'en');
    await edit('telegram');
    await preview('en');
    assert.deepEqual((await select.locator('option').allTextContents()).slice(0, 3), [
      'English',
      'Русский',
      'Deutsch',
    ]);
    assert.equal(await select.inputValue(), 'en');
    await select.press('ArrowDown');
    const list = by('#arivo-choices');
    const german = list.locator('[role=option][lang=de]');
    await german.waitFor();
    assert.equal(await list.getAttribute('aria-label'), await select.getAttribute('aria-label'));
    assert.ok(await list.getAttribute('aria-label'));
    assert.equal(await german.getAttribute('dir'), 'ltr');
    await page.keyboard.press('D');
    assert.equal(await list.getAttribute('aria-activedescendant'), await german.getAttribute('id'));
    await page.keyboard.press('Escape');
    await list.waitFor({ state: 'detached' });
    assert.equal(await select.inputValue(), 'en');
    await preview('en');
    const pending = new Promise((resolve) => {
      release = resolve;
    });
    const route = /\/i18n\/[0-9a-f]+\/locales\/de\/telegram\.json$/;
    await page.route(
      route,
      async (r) => {
        await pending;
        await r.fallback();
      },
      { times: 1 },
    );
    const requested = page.waitForRequest(route);
    const received = page.waitForResponse(route);
    await select.selectOption('de');
    await requested;
    await select.selectOption('ru');
    await preview('ru');
    release();
    await received;
    await by('dialog [name=secret]').fill('fixture-only');
    await preview('ru');
    assert.equal(await select.inputValue(), 'ru');
    await require('./dialog_language.cjs')(page, 'de');
    assert.equal(await by('dialog [name=secret]').inputValue(), 'fixture-only');
    assert.equal(await by('dialog [name=chart_hours]').inputValue(), '24');
    assert.equal(await by('dialog [name=delete_commands]').isChecked(), false);
    assert.ok(await by('dialog [name=charts]').isChecked());
    await preview('ru');
    await dismiss();
    await saved('telegram', 'en');
    assert.equal(writes.length, 0);
    assert.equal(api.commands('panel/test-channel').length, 0);
    await edit('webhook');
    await page.route(
      /\/locales\/de\/webhook\.json$/,
      (r) => r.fulfill({ status: 503, body: 'Unavailable' }),
      { times: 1 },
    );
    await select.selectOption('de');
    await view.filter({ hasText: 'Vorschau nicht verfügbar' }).waitFor();
    await select.selectOption('en');
    await preview('en');
    await dismiss();
    assert.equal(writes.length, 0);
    for (const [id, tag] of [
      ['telegram', 'de'],
      ['discord', 'en'],
      ['mail', 'ru'],
      ['webhook', 'de'],
    ]) {
      await edit(id);
      const old = channels[id].language_revision;
      const before = writes.length;
      await select.selectOption(tag);
      await preview(tag);
      if (id === 'mail') {
        await page.setViewportSize({ width: 320, height: 680 });
        const hint = by('dialog #channel-keep-secret');
        assert.equal(
          await by('dialog [name=secret]').getAttribute('aria-describedby'),
          'channel-keep-secret',
        );
        assert.ok(
          await hint.evaluate(
            (el) => el.scrollWidth <= el.clientWidth + 1 && el.scrollHeight <= el.clientHeight + 1,
          ),
        );
        assert.match(await hint.innerText(), /beizubehalten/);
        await select.focus();
        await view.evaluate((el) => el.scrollIntoView({ block: 'center' }));
        assert.ok(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
        await captureScreen(page, 'channel-mail-de-ru-320');
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        assert.ok(
          await by('dialog').evaluate(
            (el) =>
              el.scrollWidth <= el.clientWidth + 1 &&
              document.documentElement.scrollWidth <= innerWidth + 1,
          ),
        );
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await page.setViewportSize({ width: 1440, height: 940 });
      }
      await submit();
      await saved(id, tag);
      if (tag === 'en') assert.equal(writes.length, before);
      else
        assert.deepEqual(writes.at(-1), {
          channel: id,
          config: { language: tag, language_revision: old },
        });
    }
    await captureScreen(page, 'channel-four-de');
    assert.equal(writes.length, 3);
    assert.deepEqual(profile, [{ language: 'de' }]);
    assert.equal(api.commands('panel/test-channel').length, 0);
    await test('mail');
    await preview('ru');
    assert.match(await by('dialog').innerText(), /receiver@example\.test/);
    assert.match(await by('dialog').innerText(), /Русский/);
    await dismiss();
    await test('webhook');
    await preview('de');
    assert.match(await by('dialog').innerText(), /Deutsch/);
    await by('dialog [data-action=confirm]').click();
    await by('.deliveryrow').first().waitFor();
    assert.deepEqual(api.commands('panel/test-channel'), [
      { channel: 'webhook', node: 'local', language_revision: channels.webhook.language_revision },
    ]);
    await page.goto(origin + '/#alerts');
    const form = by('[data-form=rules]');
    await form.locator('[name=traffic_gb]').fill('37');
    await form.locator('[name=urgent-mail]').check();
    await form.locator('[name=summary-discord]').check();
    const values = () => form.evaluate((f) => Array.from(new FormData(f)));
    const original = await values();
    for (const [tag, label] of [
      ['de', 'Zusammenfassung'],
      ['en', 'Summary'],
      ['ru', 'Сводка'],
    ]) {
      await by('#side [data-action=account-language]').click();
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      await dismiss();
      assert.equal(await form.locator('.routeLine:has([name=summary-mail]) h3').innerText(), label);
      assert.deepEqual(await values(), original);
      assert.deepEqual(savedRules, []);
      assert.equal(
        await page.evaluate(
          async () => (await import('/language.js')).languageDiagnostics().missing,
        ),
        0,
      );
      await captureScreen(page, 'notifications-rules-' + tag);
    }
    await form.locator('[type=submit]').click();
    await by('[data-form=rules]:not([data-pending])').waitFor();
    assert.equal(savedRules.length, 1);
    const change = savedRules[0].rules;
    assert.deepEqual(
      [change.hour, change.minute, change.daily, change.traffic_gb],
      [17, 47, true, 37],
    );
    assert.deepEqual(change.routes.urgent, ['mail']);
    assert.deepEqual(change.routes.summary.sort(), ['discord', 'telegram']);
    assert.equal(writes.length, 3);
    await page.goto(origin + '/#integrations');
    const timezone = by('dialog [name=message_timezone]');
    const details = view.locator('[data-message-details]');
    const earlier = channels.telegram.language_revision;
    await edit('telegram');
    await timezone.selectOption('Europe/Moscow');
    await details.filter({ hasText: 'Europe/Moscow' }).waitFor();
    assert.match(await details.innerText(), /UTC\+03:00/);
    assert.match(await details.innerText(), /Verbindung|Testnachricht|Benachrichtigungen/);
    assert.equal(await select.inputValue(), 'de');
    await submit();
    assert.deepEqual(writes.at(-1), {
      channel: 'telegram',
      config: { timezone: 'Europe/Moscow', language_revision: earlier },
    });
    await by('[data-message-language=telegram]').filter({ hasText: 'Europe/Moscow' }).waitFor();
    assert.equal(savedRules.length, 1);
    await test('telegram');
    await details.filter({ hasText: 'Europe/Moscow' }).waitFor();
    assert.match(await by('dialog').innerText(), /Deutsch/);
    await dismiss();
    await edit('telegram');
    assert.equal(await timezone.inputValue(), 'Europe/Moscow');
    await select.selectOption('ru');
    await details.filter({ hasText: 'Время' }).waitFor();
    assert.match(await details.innerText(), /UTC\+03:00/);
    assert.equal(await timezone.inputValue(), 'Europe/Moscow');
    await captureScreen(page, 'channel-zone-ru');
    await dismiss();
    await edit('mail');
    assert.equal(await timezone.inputValue(), '');
    const nepal = (await timezone.locator('option[value="Asia/Kathmandu"]').count())
      ? 'Asia/Kathmandu'
      : 'Asia/Katmandu';
    await timezone.selectOption(nepal);
    await details.filter({ hasText: 'UTC+05:45' }).waitFor();
    await select.selectOption('de');
    const mailRevision = channels.mail.language_revision;
    const chosen = await timezone.inputValue();
    await submit();
    assert.deepEqual(writes.at(-1), {
      channel: 'mail',
      config: { language: 'de', timezone: chosen, language_revision: mailRevision },
    });
    await edit('telegram');
    await timezone.selectOption('');
    await preview('de');
    await submit();
    assert.equal(writes.at(-1).config.timezone, '');
    assert.equal(channels.telegram.language, 'de');
    assert.equal(channels.mail.timezone, chosen);
    assert.equal(api.commands('panel/test-channel').length, 1);
    assert.equal(savedRules.length, 1);
    assert.equal(
      await page.evaluate(async () => (await import('/language.js')).languageDiagnostics().missing),
      0,
    );
    assert.deepEqual(errors, []);
    api.check();
    await done();
    console.log(
      'ok  independent_channel_languages_preserve_pending_drafts_and_require_explicit_test',
    );
  } finally {
    release?.();
    await page.close();
  }
};
