// Real renderer, synthetic history and deliveries. No external traffic or new checks.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
module.exports = async function eventLanguages(browser) {
  const page = await browser.newPage({
    locale: 'ru-RU',
    timezoneId: 'Europe/Berlin',
    viewport: { width: 1440, height: 940 },
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const done = await startCoverage(page, 'event-languages');
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const by = (s) => page.locator(s);
  const act = (name) => by('[data-action="' + name + '"]:visible').first();
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const calls = [];
  const set = async (tag) => {
    await by('dialog [data-action=choose-language][data-id=' + tag + ']').press('Enter');
    await by('html[lang=' + tag + '] dialog [aria-pressed=true][data-id=' + tag + ']').waitFor();
  };
  const display = async (tag) => {
    await act('account').click();
    await set(tag);
    await close();
  };
  const reply = (op, fn) =>
    page.route(origin + '/api/v1/' + op, (r) => {
      const data = r.request().postDataJSON();
      calls.push([op, data]);
      return r.fulfill({ json: fn(data) });
    });
  const session = { owner: 'qa', language: 'de', access_version: 8 };
  await reply('auth/status', () => ({
    registered: true,
    handoff: true,
    session,
    access_version: 8,
  }));
  await reply('auth/handoff', () => ({ ...session, token: 'a'.repeat(43) }));
  await reply('auth/language', (data) => data);
  await reply('nodes/local/package-requirements', () => ({ manager: 'apt', tools: [] }));
  const ts = Date.UTC(2026, 0, 2, 16, 37, 5) / 1000;
  const literal = '<em>β</em> · ÄÖÜ';
  const event = {
    id: 71,
    ts,
    kind: 'update',
    target: 'local',
    actor: 'check',
    outcome: 'done',
    message: 'Template catalog ' + literal + ' available · 2 changes',
    presentation: { key: 'updates.catalog_release', args: { label: literal, count: 2 } },
  };
  const old = {
    id: 70,
    ts,
    kind: 'update',
    target: 'local',
    message: 'Обновление Arivo · old-only',
  };
  const items = [event, old].map((r) => ({
    id: 'event-' + r.id,
    kind: r.kind,
    created: ts,
    title: r.message,
    node: 'local',
    read: false,
    destination: r.presentation ? 'templates' : '',
    presentation: r.presentation,
  }));
  await reply('panel/inbox', (q) => ({ decisions: 0, unread: 2, ...(q.summary ? {} : { items }) }));
  const failed = {
    id: 69,
    ts,
    kind: 'error',
    target: 'site:prod',
    actor: 'owner',
    outcome: 'failed',
    message: 'site:prod · Deployment failed',
    presentation: { key: 'deploy.failed', args: { instance: 'site:prod' } },
    reason: 'Port 18080 is reserved for Arivo',
    reason_presentation: { key: 'server.checks.arivo', args: { port: '18080' } },
    build_log: true,
  };
  const withoutLog = {
    ...failed,
    id: 68,
    reason_presentation: null,
    build_log: false,
    reason: 'Не удалось собрать Docker-образ. Скачайте журнал сборки.',
  };
  await reply('nodes/local/timeline', (q) => ({
    from: q.from,
    to: q.to,
    items: [event, failed, withoutLog, old],
  }));
  const sent = 'Arivo-Vorabversion · 0.19.0-rc.1';
  await reply('panel/deliveries', () => [
    { id: 34, ts, channel: 'telegram', state: 'sent', language: 'de', tries: 1, message: sent },
    {
      id: 33,
      ts,
      channel: 'mail',
      state: 'failed',
      language: null,
      tries: 3,
      message: 'Первая строка\n\n<em>original</em>',
    },
  ]);
  const count = (op) => calls.filter(([name]) => name === op).length;
  try {
    await page.goto(origin + '/#events');
    await by('[data-form=handoff] [name=code]').fill('demo');
    await by('[data-form=handoff] [type=submit]').click();
    const card = by('.audit-row').first();
    const heading = card.locator('.grow>b').first();
    await heading.filter({ hasText: 'Vorlagenkatalog' }).waitFor();
    assert.equal(
      await heading.innerText(),
      'Vorlagenkatalog ' + literal + ' verfügbar · 2 Änderungen',
    );
    assert.equal(await card.locator('em').count(), 0);
    assert.match(await card.locator('.audit-time').innerText(), /17:37:05/);
    const logLink = by('.audit-row [data-action=download-source]');
    assert.equal(await logLink.count(), 1);
    assert.equal(await logLink.getAttribute('data-id'), 'build:site:prod');
    const deployment = by('.audit-row').nth(1);
    assert.equal(
      await deployment.locator('.grow>b').first().innerText(),
      'site:prod · Bereitstellung fehlgeschlagen',
    );
    assert.match(
      await deployment.locator('.audit-reason').innerText(),
      /Port 18080 ist für Arivo reserviert/,
    );
    await card.locator('.audit-raw summary').click();
    await by('[data-form=timeline-filter] summary').click();
    await by('[data-form=timeline-filter] [name=actor]').fill('qa');
    const before = count('nodes/local/timeline');
    await display('en');
    assert.equal(await heading.innerText(), event.message);
    assert.equal(await deployment.locator('.audit-reason').innerText(), failed.reason);
    assert.equal(await deployment.locator('.grow>b').first().innerText(), failed.message);
    assert.equal(await logLink.count(), 1);
    assert.equal(await logLink.getAttribute('data-id'), 'build:site:prod');
    assert.equal(api.commands('log-export').length, 0);
    assert.equal(await by('[data-form=timeline-filter] [name=actor]').inputValue(), 'qa');
    assert.ok(await card.locator('details[open]').count());
    assert.match(await card.locator('.audit-time').innerText(), /05:37:05\s*PM/i);
    assert.match(await by('.audit-row').last().innerText(), /Original text/);
    assert.equal(count('nodes/local/timeline'), before);
    await act('inbox').click();
    await by('#inbox [data-action=inbox][data-id=update]').click();
    await by('#inbox [data-action=inbox][data-id=update][aria-pressed=true]').waitFor();
    const record = by('[data-notice=event-71]');
    const title = record.locator('.notice-body>b');
    await record.locator('summary').click();
    assert.equal(await title.innerText(), event.message);
    assert.equal(await record.locator('[data-action=notice-open]').innerText(), 'View templates');
    await act('dialog-language').click();
    await set('ru');
    assert.equal(
      await title.innerText(),
      'Доступен каталог шаблонов ' + literal + ' · 2 изменения',
    );
    assert.equal(await record.locator('[data-action=notice-open]').innerText(), 'К шаблонам');
    assert.match(await by('[data-notice=event-70]').innerText(), /Исходный текст/);
    await set('de');
    assert.equal(await record.locator('[data-action=notice-open]').innerText(), 'Zu den Vorlagen');
    assert.match(await title.innerText(), /Vorlagenkatalog/);
    assert.equal(await record.locator('.notice-full').getAttribute('lang'), 'en');
    assert.equal(await record.locator('.notice-full > bdi').textContent(), event.message);
    assert.equal(await record.locator('em').count(), 0);
    assert.ok(await record.locator('details[open]').count());
    assert.equal(
      await by('#inbox [data-action=inbox][data-id=update]').getAttribute('aria-pressed'),
      'true',
    );
    assert.equal(
      calls.filter(
        ([op, data]) => op === 'panel/inbox' && ['read', 'read-all'].includes(data.action),
      ).length,
      0,
    );
    await act('dialog-language').click();
    await page.setViewportSize({ width: 320, height: 780 });
    assert.ok(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await captureScreen(page, 'language-event-320-de');
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [width, height] of [
      [320, 680],
      [390, 840],
      [680, 320],
    ]) {
      await page.setViewportSize({ width, height });
      assert.ok(
        await by('dialog').evaluate(
          (el) =>
            el.scrollWidth <= el.clientWidth + 1 &&
            document.documentElement.scrollWidth <= innerWidth + 1,
        ),
      );
      const link = record.locator('[data-action=notice-open]');
      await link.focus();
      await link.scrollIntoViewIfNeeded();
      assert.ok(
        await link.evaluate((el) => {
          const r = el.getBoundingClientRect();
          const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          return el === top || el.contains(top);
        }),
        'Destination is reachable with the keyboard at 200% text',
      );
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1440, height: 940 });
    await close();
    await require('./navigate.cjs')(page, 'deliveries');
    const delivery = by('[data-delivery="34"]');
    await delivery.filter({ hasText: 'Gesendeter Text' }).waitFor();
    const raw = delivery.locator('.delivery-verbatim');
    assert.equal((await raw.innerText()).trim(), sent);
    assert.equal(await raw.getAttribute('lang'), 'de');
    assert.equal(await raw.locator('bdi').textContent(), sent);
    await by('.delivery-body summary').click();
    assert.equal(await by('.delivery-body em').count(), 0);
    const loads = count('panel/deliveries');
    await display('ru');
    assert.equal(await by('.delivery-body[open]').count(), 1);
    assert.match(await by('.delivery-body').innerText(), /<em>original<\/em>/);
    assert.match(await delivery.innerText(), /Отправленный текст/);
    assert.equal((await raw.innerText()).trim(), sent);
    assert.equal(count('panel/deliveries'), loads);
    assert.equal(api.commands('panel/retry-delivery').length, 0);
    assert.equal(api.commands('panel/check-release').length, 0);
    assert.deepEqual(errors, []);
    api.check();
    await done();
    console.log(
      'ok  structured_event_locale_switch_keeps_filters_read_markers_raw_evidence_and_sent_language',
    );
  } finally {
    await page.close();
  }
};
