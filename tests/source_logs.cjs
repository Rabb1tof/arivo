const assert = require('node:assert/strict');
const { captureScreen } = require('./ui_runner.cjs');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function sourceLogs(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 800 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  const api = await fixture(page),
    coverage = await startCoverage(page, 'source-logs');
  const base = origin + '/api/v1/nodes/local/';
  const by = (s) => page.locator(s);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const pick = (name) => by('[data-pick="service:' + name + '"]');
  const lines = by('#log-window .line');
  const log = by('#log-window');
  const ids = Array.from({ length: 20 }, (_, i) => (i + 1).toString(16).padStart(64, '0'));
  const items = ids.map((id, i) => {
    const name = ['frontend', 'db', 'backend-1', 'backend-2', 'worker', 'job'][i] || 'other-' + i;
    return {
      id: 'docker:' + name,
      name,
      kind: 'docker',
      running: i !== 5,
      state: i === 5 ? 'exited' : 'running',
      docker: { id, engine: 'demo', service: name.split('-')[0], health: 'none', ports: [] },
      stack: 'shop',
      description: 'demo/shop',
    };
  });
  const reads = [],
    streams = [];
  let selected = items.slice(0, 6),
    delay,
    release,
    blocked = '';
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  await page.route(base + 'services', (r) =>
    r.fulfill({
      json: {
        items: selected,
        control: true,
        log_history: true,
        free_logs: 4,
        docker_guard: true,
        warning: '',
        sources: { docker: { complete: true, available: true } },
      },
    }),
  );
  await page.route(base + 'service-log-read', async (r) => {
    const data = r.request().postDataJSON();
    reads.push(data);
    if (delay && data.id === 'docker:db')
      await new Promise((resolve) => {
        release = resolve;
        delay();
      });
    if (blocked === data.id) return r.fulfill({ status: 403, json: { error: 'No access' } });
    if (data.id === 'docker:other-13')
      return r.fulfill({ status: 400, json: { error: 'Драйвер none' } });
    const second = data.id === 'docker:db' ? 1 : 2;
    return r.fulfill({
      json: {
        lines: [
          '2026-03-01T10:01:0' + second + '.000000123Z INFO identical',
          '2026-03-01T10:01:0' +
            second +
            '.000000123Z second Straße · Mu\u0308nchen · ёлка ' +
            data.id,
        ],
        from: 1,
        to: 1800000000,
        free: 4,
      },
    });
  });
  await page.route(base + 'logs/**', (r) => {
    const url = new URL(r.request().url());
    streams.push(url.searchParams.get('container'));
    return r.fulfill({
      contentType: 'text/event-stream',
      body: 'data: {"text":"2026-03-01T10:01:59Z WARN live\\n"}\n\ndata: {"end":true,"error":"Service not found","error_key":"server.ops.service_missing"}\n\n',
    });
  });
  page.setDefaultTimeout(7500);
  const wait = (n) =>
    page.waitForFunction(
      (count) => document.querySelectorAll('#log-window .line').length === count,
      n,
    );
  const enter = async (managed) => {
    for (const s of items) s.managed_by = managed ? 'site:prod' : null;
    if (managed) {
      await page.goto(origin + '/#project-logs/site%3Aprod');
      // Both routes have a picker. Wait until the old one is replaced.
      await by(
        '.projectTabs [data-action=project-logs][aria-pressed=true][data-id="site:prod"]',
      ).waitFor();
    } else {
      await page.goto(origin + '/#services/docker');
      await by('[data-action=docker-mode][data-id=groups]').click();
      if (!(await by('.dockerGroup').evaluate((e) => e.open)))
        await by('.dockerGroup > summary').click();
      await action('group-logs').click();
    }
    await by('#view:not([aria-busy]) #log-picker').waitFor();
  };
  const exportSources = async () => {
    await by('#save-logs').click();
    const values = await by('dialog [name=source] option').evaluateAll((options) =>
      options.map((o) => o.value).filter(Boolean),
    );
    await page.keyboard.press('Escape');
    return values;
  };
  try {
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    for (const managed of [false, true]) {
      reads.length = 0;
      await page.setViewportSize({ width: managed ? 320 : 1366, height: 800 });
      await enter(managed);
      assert.equal(reads.length, 0);
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      assert.equal(await lines.count(), 0);
      assert(await by('#save-logs').isDisabled());
      await pick('frontend').scrollIntoViewIfNeeded();
      await pick('frontend').focus();
      assert(await pick('frontend').evaluate((el) => el === document.activeElement));
      await page.keyboard.press('Space');
      await wait(2);
      const single = await log.innerText();
      await by('#save-logs').click();
      const downloads = api.commands('service-log-export').length;
      for (const tag of ['en', 'de', 'ru']) {
        await require('./dialog_language.cjs')(page, tag);
        assert.equal(
          await by('dialog [data-form=download-logs] strong').innerText(),
          'docker:frontend',
        );
        assert.equal(api.commands('service-log-export').length, downloads);
        assert(await pick('frontend').isChecked());
        assert(!(await pick('db').isChecked()));
        assert.equal(await log.innerText(), single);
        assert.deepEqual(
          reads.map((row) => row.id),
          ['docker:frontend'],
        );
      }
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await pick('db').tap();
      await wait(4);
      assert.equal(await by('.line').filter({ hasText: 'identical' }).count(), 2);
      assert.match(await lines.first().innerText(), /db.*identical/);
      await by('#log-search').fill('STRASSE · München · ЁЛКА');
      await wait(2);
      const before = await log.innerText();
      assert.match(before, /Straße · Mu\u0308nchen · ёлка/);
      const exportsBefore = api.commands('service-log-export').length;
      await by('#save-logs').click();
      await action('dialog-language').click();
      for (const tag of ['de', 'en', 'ru']) {
        await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
        await by(
          'html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]',
        ).waitFor();
        assert.equal(await by('#log-search').inputValue(), 'STRASSE · München · ЁЛКА');
        assert.equal(await log.innerText(), before);
        assert.equal(reads.length, 2);
        assert.equal(api.commands('service-log-export').length, exportsBefore);
      }
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await by('#log-search').clear();
      await wait(4);
      assert.deepEqual(await exportSources(), ['docker:frontend', 'docker:db']);
      await by('#save-logs').click();
      const languages = [];
      const recordLanguage = async (route) => {
        languages.push(route.request().headers()['x-arivo-language']);
        if (languages.length === 1) {
          await page.evaluate(async () => {
            const i = await import('/language.js');
            i.activateLanguage(await i.prepareLanguage('de'));
          });
        }
        return route.fallback();
      };
      await page.route(base + 'service-log-export', recordLanguage);
      const [download] = await Promise.all([
        page.waitForEvent('download'),
        by('dialog [data-form=download-logs] [type=submit]').click(),
      ]);
      await page.unroute(base + 'service-log-export', recordLanguage);
      assert.deepEqual(languages, ['ru', 'ru']);
      assert.equal(await by('html').getAttribute('lang'), 'de');
      await page.evaluate(async () => {
        const i = await import('/language.js');
        i.activateLanguage(await i.prepareLanguage('ru'));
      });
      const contents = require('node:fs').readFileSync(await download.path(), 'utf8');
      assert.match(contents, /fixture · docker:frontend/);
      assert.match(contents, /fixture · docker:db/);
      assert.doesNotMatch(contents, /backend|worker/);
      assert.deepEqual(
        api
          .commands('service-log-export')
          .slice(-2)
          .map((d) => d.container),
        ids.slice(0, 2),
      );
      assert.deepEqual(
        reads.map((d) => d.id),
        ['docker:frontend', 'docker:db'],
      );
      await pick('frontend').click();
      await wait(2);
      assert.doesNotMatch(await log.innerText(), /frontend/);
      await pick('db').click();
      await wait(0);
      assert(await by('#save-logs').isDisabled());
      assert.equal(reads.length, 2);
      await pick('backend').click();
      await wait(4);
      await by('#log-duration').selectOption('3600');
      await wait(4);
      await by('#pauseBtn').click();
      await by('#log-search').fill('identical');
      await by('#log-level').selectOption('INFO');
      await pick('backend').locator('..').locator('..').locator('summary').click();
      await by('[data-pick="' + ids[2] + '"]').uncheck();
      await wait(1);
      assert(await pick('backend').evaluate((e) => e.indeterminate));
      assert.match(await log.innerText(), /backend-2/);
      await page.setViewportSize({ width: 740, height: 320 });
      assert.equal(await by('#log-duration').inputValue(), '3600');
      assert.equal(await by('#log-level').inputValue(), 'INFO');
      assert.match(await by('#live').innerText(), /Пауза/);
      await by('#pauseBtn').click();
      await by('#log-search').clear();
      await by('#log-level').selectOption('');
      await by('[data-pick=all]').check();
      await wait(12);
      assert.equal((await exportSources()).length, 6);
      assert.match(await by('#log-gaps').innerText(), /четырёх/);
      assert.equal(streams.length, 0);
      await by('#log-follow').check();
      assert.equal(streams.length, 0);
      await by('[data-pick=all]').uncheck();
      assert(!(await by('#log-follow').isChecked()));
      await wait(0);
      await pick('frontend').check();
      await wait(2);
      const pending = new Promise((resolve) => {
        delay = resolve;
      });
      await pick('db').check();
      await pending;
      await pick('db').uncheck();
      delay = null;
      release();
      await page.evaluate(
        () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))),
      );
      assert.equal(await lines.count(), 2);
      assert.doesNotMatch(await log.innerText(), /docker:db/);
      await pick('frontend').uncheck();
      await wait(0);
      await page.setViewportSize({ width: 1366, height: 800 });
    }
    selected = items;
    await by('#log-rescan').click();
    await pick('other').waitFor();
    await by('[data-pick=all]').check();
    await by('#live').filter({ hasText: '19 из 20' }).waitFor();
    await wait(38);
    assert.match(await by('#log-gaps').innerText(), /Драйвер none/);
    const exported = await exportSources();
    assert.equal(exported.length, 19);
    assert(!exported.includes('docker:other-13'));
    await captureScreen(page, 'project-log-selection');
    await by('[data-pick=all]').uncheck();
    blocked = 'docker:db';
    await pick('db').click();
    await by('#log-gaps').filter({ hasText: 'отозван' }).waitFor();
    assert.equal(await pick('db').count(), 0);
    assert(await by('#save-logs').isDisabled());
    await pick('job').check();
    await wait(2);
    assert(await by('#log-follow').isDisabled());
    await pick('frontend').check();
    await wait(4);
    await by('#log-follow').check();
    await by('#log-window').filter({ hasText: 'WARN live' }).waitFor();
    await by('#log-gaps').filter({ hasText: 'Сервис не найден' }).waitFor();
    const original = await log.innerText();
    await by('#save-logs').click();
    await action('dialog-language').click();
    for (const [tag, label] of [
      ['de', 'Dienst nicht gefunden'],
      ['en', 'Service not found'],
      ['ru', 'Сервис не найден'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert((await by('#log-gaps').innerText()).includes(label));
      assert.equal(await log.innerText(), original);
    }
    await page.keyboard.press('Escape');
    assert.deepEqual(streams, [ids[0]]);
    api.check();
    await coverage();
    console.log(
      'ok  external and managed Compose direct selection, retained filters, cancellation, limits, export and role loss',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('source_logs');
