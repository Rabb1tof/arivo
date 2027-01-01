// Author the schedule in another timezone. Recorded server time, not
// Chromium's locale or local machine clock, is the source of the next slot.
const assert = require('node:assert/strict');
const path = require('node:path');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function run(browser) {
  const page = await browser.newPage({
    viewport: { width: 1440, height: 975 },
    locale: 'ru-RU',
    timezoneId: 'Europe/Amsterdam',
  });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'cleanup-controls');
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.setDefaultTimeout(7500);
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const clock = Date.UTC(2026, 11, 28, 14, 47) / 1000;
  let policy = {
    mode: 'off',
    weekday: 0,
    hour: 4,
    minute: 0,
    days: [14, 30, 7, 30],
    selected: [true, false, true, false],
  };
  const schedule = { next: clock, last: null };
  const saves = [],
    previews = [];
  const on = (key, cb) =>
    page.route(origin + '/api/v1/' + key, (r) =>
      r.fulfill({ json: cb(r.request().postDataJSON()) }),
    );
  const image = async (label) => {
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          [...document.querySelectorAll('dialog[open]')].every(
            (el) => el.scrollWidth <= el.clientWidth + 1,
          ),
      ),
    );
    if (process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
  };
  try {
    await page.clock.install();
    await on('auth/language', (request) => request);
    await on('auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'qa' },
      access_version: 6,
    }));
    const inbox = { unread: 0, decisions: 0, items: [] };
    await on('panel/inbox', () => inbox);
    let diskTime = 0;
    const historyReads = [];
    await on('nodes/local/disk-overview', () => ({
      checked: diskTime,
      items: diskTime
        ? [
            {
              key: 'log-series',
              name: 'System logs',
              kind: 'logs',
              used: 123,
              warning: 'Waiting for measurement.',
              labels: {
                name: { key: 'server.storage.logs', args: {} },
                warning: { key: 'server.storage.waiting', args: {} },
              },
            },
          ]
        : [],
      warnings: [],
    }));
    await on('nodes/local/disk-history', ({ key }) => {
      historyReads.push(key);
      return { key, points: [{ at: clock, bytes: 123 }] };
    });
    await on('panel/nodes', () => [
      {
        id: 'local',
        name: 'Lab',
        online: true,
        control: true,
        local: true,
        version: '0.18.0-rc.2',
        snapshot: {
          host: { name: 'lab', capacity: 8 * 2 ** 30 },
          ts: Math.floor(Date.now() / 1000),
          privileges: { enabled: ['cleanup', 'host-cleanup', 'auto-cleanup'] },
        },
      },
    ]);
    await on('nodes/local/cleanup-policy', () => ({
      policy,
      schedule,
      server_sources: true,
      revision: 'v' + saves.length,
      events: [],
    }));
    await on('nodes/local/save-cleanup', (body) => {
      saves.push(body);
      policy = body.policy;
      return true;
    });
    await on('nodes/local/cleanup-preview', (body) => {
      previews.push(body);
      return {
        draft: !!body.policy,
        count: 2,
        items: [
          { name: 'Ротация журнала', kind: 4, age: 30, id: 'journal', bytes: 0 },
          { name: '/srv/sample/logs/worker.log', kind: 7, id: 'closed', age: 32, bytes: 4096 },
        ],
        journal: true,
        server: { journal_usage: 2 ** 26, active: 2, recent: 3, unrotated: 12 },
        bytes: 4096,
        confirmed: 'hash',
        selectable: true,
      };
    });
    await on('panel/jobs', () => ({
      jobs: [
        {
          action: 'disks',
          targets: ['local'],
          zone: 'Europe/Moscow',
          title: 'Пример',
          next: [clock],
          last: { at: clock - 86400, state: 'skipped', message: 'Узел недоступен' },
        },
      ],
    }));
    await page.goto(origin + '/#cleanup');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] button[type=submit]').click();
    await action('read-measure-jobs').click();
    await by('#measure-jobs').filter({ hasText: 'Узел недоступен' }).waitFor();
    assert.match(await by('#measure-jobs').innerText(), /Europe\/Moscow.*17:47/);
    await action('growth-limits').click();
    await by('dialog').filter({ hasText: 'владелец исходного Compose' }).waitFor();
    await page.keyboard.press('Escape');
    assert.equal(api.commands('cleanup-run').length, 0);
    assert.equal(previews.length, 0);
    await action('cleanup-config').click();
    assert.equal(await by('[data-action=care-open]').count(), 0);
    await field('mode').selectOption('report');
    await field('at').fill('17:47');
    await by('dialog .cleanChoice')
      .getByText(/Все службы systemd/)
      .waitFor();
    await field('pick4').check();
    await field('pick5').check();
    await image('cleanup-config-full');
    if (process.env.ARIVO_TEST_SCREENS) {
      await page.setViewportSize({ width: 1440, height: 1260 });
      await page.mouse.move(1, 1);
      await by('#modal').screenshot({
        path: path.join(process.env.ARIVO_TEST_SCREENS, 'cleanup.png'),
        animations: 'disabled',
      });
    }
    await action('clean-folder-add').click();
    await field('kind0').selectOption('logs');
    await field('folder0').fill('/srv/sample/logs');
    await action('clean-draft').click();
    await by('[data-draft]')
      .filter({ hasText: 'Объём' })
      .or(by('[data-draft]').filter({ hasText: 'systemd' }))
      .first()
      .waitFor();
    assert.equal(saves.length, 0);
    await image('cleanup-rule-draft');
    await submit();
    await by('#clean-schedule').filter({ hasText: 'Ежедневно · 17:47 МСК' }).waitFor();
    assert.match(await by('#clean-schedule').innerText(), /Следующий запуск.*17:47 МСК/);
    assert.deepEqual([policy.minute, policy.hour, policy.weekday], [47, 17, 0]);
    assert.deepEqual(policy.server, {
      folders: [{ path: '/srv/sample/logs', kind: 'logs', days: 14 }],
      journal: 30,
      rotated: 30,
    });
    assert.equal(saves[0].expected.mode, 'off');
    assert.equal(saves[0].expected_revision, 'v0');
    schedule.last = {
      mode: 'report',
      slot: clock,
      at: clock + 2,
      state: 'empty',
      message: 'Отчёт · 17:47 МСК · Срок хранения ещё не истёк',
    };
    schedule.next += 86400;
    diskTime = clock;
    await page.clock.runFor(12200);
    await by('[data-state=empty]').filter({ hasText: 'Нечего очищать' }).waitFor();
    await by('[data-disk-panel][data-checked="' + clock + '"]').waitFor();
    const lastRun = await by('[data-state=empty]').innerText();
    assert(lastRun.includes('Срок хранения ещё не истёк'));
    assert.equal(lastRun.split('17:47').length, 2);
    await image('cleanup-schedule');
    await by('[data-disk-panel] details[data-group=logs] summary').click();
    await action('disk-details').click();
    await by('dialog .disk-points').waitFor();
    for (const [tag, title, warning] of [
      ['de', 'Systemprotokolle', 'Messung steht noch aus'],
      ['en', 'System logs', 'Waiting for measurement'],
      ['ru', 'Системные журналы', 'Замер по очереди'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await by('#modal-title').innerText()).includes(title));
      assert((await by('[data-disk-panel]').innerText()).includes(warning));
      assert.equal(await by('dialog .disk-points .list-row').count(), 1);
      assert.deepEqual(historyReads, ['log-series']);
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    let release;
    const pending = new Promise((resolve) => {
      release = resolve;
    });
    const endpoint = origin + '/api/v1/nodes/local/cleanup-preview';
    await page.route(
      endpoint,
      async (route) => {
        await pending;
        await route.fallback();
      },
      { times: 1 },
    );
    const button = action('preview-clean');
    const beforePreview = previews.length;
    try {
      await Promise.all([page.waitForRequest(endpoint), button.click()]);
      await action('account').click();
      await by('dialog [data-action=choose-language][data-id=de]').click();
      await by('html[lang=de] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await button.innerText(), 'Dateien werden geprüft…');
      assert(await button.isDisabled());
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
    } finally {
      release();
    }
    await by('dialog [data-clean-preview]').waitFor();
    assert.equal(previews.length, beforePreview + 1);
    assert.equal(await button.innerText(), 'Platz freigeben');
    await action('dialog-language').click();
    await by('dialog [data-action=choose-language][data-id=ru]').click();
    await by('html[lang=ru] dialog [data-language-picker] [aria-busy=false]').waitFor();
    await action('dialog-language').click();
    assert.equal(await button.innerText(), 'Освободить место');
    await by('[data-clean-preview]')
      .getByText(/worker.log/)
      .waitFor();
    assert.equal(await by('[data-action=remove-files]').count(), 0);
    await page.mouse.click(6, 6);
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await page.setViewportSize({ width: 320, height: 680 });
    await action('cleanup-config').click();
    await field('mode').selectOption('auto');
    await field('days4').fill('15');
    schedule.last = {
      mode: 'report',
      slot: clock,
      state: 'busy',
      message: 'Сервер занят другим заданием',
    };
    await page.clock.runFor(12500);
    assert.equal(await field('days4').inputValue(), '15');
    await image('cleanup-schedule-320');
    await submit();
    await by('dialog [type=submit]').filter({ hasText: 'Сохранить автоочистку' }).waitFor();
    assert.equal(saves.length, 1);
    await field('days4').fill('31');
    await submit();
    await by('dialog [data-draft]').filter({ hasText: 'Каждый раз' }).waitFor();
    assert.equal(saves.length, 1);
    await image('cleanup-auto-320');
    const before = previews.length;
    const verified = await by('dialog [data-draft]').elementHandle();
    await action('dialog-language').click();
    for (const [lang, alert] of [
      ['de', 'keine weitere Bestätigung'],
      ['en', 'no further confirmation'],
      ['ru', 'Дополнительного подтверждения не будет'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + lang + ']').click();
      await by('html[lang=' + lang + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert((await verified.innerText()).includes(alert));
      assert.equal(await field('days4').inputValue(), '31');
      assert.equal(await field('at').inputValue(), '17:47');
      assert.equal(previews.length, before);
      assert.equal(saves.length, 1);
      assert.equal(api.commands('cleanup-run').length, 0);
    }
    await action('dialog-language').click();
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(saves.length, 2);
    assert.equal(saves[1].policy.server.journal, 31);
    assert.deepEqual(
      previews.filter((d) => d.policy).map((d) => d.policy.server.journal),
      [30, 15, 31],
    );
    assert.equal(api.commands('cleanup-run').length, 0);
    await action('cleanup-config').click();
    await field('at').fill('');
    await field('mode').selectOption('off');
    assert(await field('at').isDisabled());
    await field('mode').selectOption('auto');
    assert(!(await field('at').isDisabled()));
    assert(!(await field('at').evaluate((input) => input.validity.valid)));
    await field('mode').selectOption('off');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(saves.length, 3);
    assert.equal(saves[2].policy.mode, 'off');
    assert.equal(saves[2].policy.hour, saves[1].policy.hour);
    assert.equal(saves[2].policy.minute, saves[1].policy.minute);
    await action('cleanup-config').click();
    assert.equal(await field('mode').inputValue(), 'off');
    await page.keyboard.press('Escape');
    const cursor = {
      directories: [{ offset: '8900000000000000111', stamp: 'fixture' }, null],
      skip: 0,
      batch: null,
    };
    const attempts = [];
    await on('nodes/local/cleanup-preview', () => ({
      count: 0,
      bytes: 0,
      items: [],
      selectable: true,
      server: { active: 1, skipped: 2 },
    }));
    await action('preview-clean').click();
    await by('[data-clean-preview]').filter({ hasText: 'Активные журналы' }).waitFor();
    assert.equal(await by('[data-action=remove-files]').count(), 0);
    await page.keyboard.press('Escape');
    await on('nodes/local/cleanup-preview', (body) => {
      if (attempts.length)
        return {
          count: 1,
          bytes: 0,
          items: [{ name: 'Ротация журнала', kind: 4, age: 31, id: 'journal', bytes: 0 }],
          selectable: true,
          confirmed: 'checked-journal',
          journal: true,
        };
      if (!body.cursor)
        return {
          count: 0,
          bytes: 0,
          items: [],
          selectable: true,
          incomplete: true,
          next_cursor: cursor,
        };
      assert.deepEqual(body.cursor, cursor);
      return {
        count: 1,
        bytes: 42,
        items: [{ name: 'archive.log.gz', kind: 0, age: 31, id: 'log', bytes: 42 }],
        selectable: true,
        confirmed: 'checked-page',
      };
    });
    await page.route(origin + '/api/v1/nodes/local/cleanup-run', (route) => {
      attempts.push(route.request().postDataJSON());
      return attempts.length === 1
        ? route.fulfill({ status: 400, json: { state: 'unknown', error: 'Проверьте результат' } })
        : route.abort('connectionclosed');
    });
    for (let i = 0; i < 2; i++) {
      await action('preview-clean').click();
      if (!i) {
        await action('next-clean').waitFor();
        assert.equal(await action('remove-files').count(), 0);
        await action('next-clean').click();
      }
      await action('remove-files').click();
      const confirmation = await action('confirm').elementHandle();
      await action('dialog-language').click();
      for (const [tag, actionName, scope] of [
        [
          'en',
          'Permanently delete selected items',
          i ? 'all services, including SSH' : 'current page',
        ],
        [
          'de',
          'Einträge endgültig löschen',
          i ? 'aller Dienste einschließlich SSH' : 'aktuelle Seite',
        ],
        ['ru', 'Удалить безвозвратно', i ? 'всех служб, включая SSH' : 'текущая страница'],
      ]) {
        await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
        await by(
          'html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]',
        ).waitFor();
        assert.equal(await confirmation.innerText(), actionName);
        assert((await by('dialog').innerText()).includes(scope));
        if (i) {
          const item = await by('dialog .clean-confirm li').innerText();
          assert(item.includes({ en: '31 days', de: '31 Tage', ru: '31 день' }[tag]));
          if (tag !== 'ru') assert.doesNotMatch(item, /Ротация/);
        } else assert.match(await by('dialog .clean-confirm li').innerText(), /archive\.log\.gz/);
        assert.equal(attempts.length, i);
        assert.equal(
          await page.evaluate(
            async () => (await import('/language.js')).languageDiagnostics().missing,
          ),
          0,
        );
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        await confirmation.scrollIntoViewIfNeeded();
        assert(
          await confirmation.evaluate((el) => {
            const rect = el.getBoundingClientRect();
            return el.contains(
              document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2),
            );
          }),
        );
        await image('cleanup-confirm-' + tag + '-' + i);
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      }
      await action('dialog-language').click();
      await action('confirm').click();
      await action('cleanup-verify').waitFor();
      assert.equal(await action('confirm').count(), 0);
      assert.equal(attempts.length, i + 1);
      assert.equal(attempts[i].confirmed, i ? 'checked-journal' : 'checked-page');
      assert.deepEqual(attempts[i].cursor, i ? undefined : cursor);
      assert.match(attempts[i].request_id, /^[0-9a-f-]{36}$/);
      await action('cleanup-verify').click();
      await by('dialog[open]').waitFor({ state: 'hidden' });
    }
    assert.notEqual(attempts[0].request_id, attempts[1].request_id);
    inbox.decisions = inbox.unread = 1;
    inbox.items.push({
      id: 'check-cleanup',
      operation_id: 'check-cleanup',
      operation: 'node.save-cleanup',
      review_context: { kind: 'cleanup', automatic: true },
      actor: 'operator',
      title: 'Изменить правила очистки',
      can_decide: true,
      node: 'local',
      state: 'pending',
      created: clock,
      expires: clock + 3600,
      summary_display: {
        'Новые сроки': {
          labels: { name: { key: 'server.review_field.new_periods', args: {} } },
          lines: [
            { key: 'server.approval_cleanup.journal', args: { days: 31 } },
            {
              key: 'server.approval_cleanup.folder_log',
              args: { path: '/srv/sample/logs', days: 14 },
            },
          ],
        },
        Удаление: { labels: { value: { key: 'server.approval_cleanup.automatic', args: {} } } },
      },
      summary: {
        Сейчас: 'Только отчёт · Ежедневно · 17:47 МСК',
        'Текущие сроки': 'Системный журнал · 30 дн.',
        'Nach dem Speichern': 'Automatische Bereinigung · 17:47 MSK',
        'Новые сроки': 'Системный журнал · 31 дн.\n/srv/sample/logs · 14 дн.',
        Удаление: 'По расписанию без дополнительных подтверждений',
      },
    });
    await action('inbox').click();
    await action('review-op').click();
    const details = await by('dialog[open]').innerText();
    for (const text of [
      'Только отчёт',
      '30 дн.',
      'Automatische Bereinigung',
      '31 дн.',
      '/srv/sample/logs',
      'без нового запроса',
      'все службы',
    ])
      assert(details.includes(text), text);
    assert.equal(await action('decide-yes').innerText(), 'Сохранить правила');
    const choose = require('./dialog_language.cjs');
    for (const [tag, warning, period] of [
      ['de', 'ohne weitere Bestätigung', '31 T.'],
      ['en', 'without further approval', '31 d'],
      ['ru', 'без дополнительных подтверждений', '31 дн.'],
    ]) {
      await choose(page, tag);
      const review = await by('dialog[open]').innerText();
      assert(
        review.includes('/srv/sample/logs') && review.includes(warning) && review.includes(period),
      );
      assert.equal(await action('decide-yes').getAttribute('data-id'), 'check-cleanup');
      assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    }
    await image('cleanup-approval-320');
    await action('decide-no').focus();
    await page.keyboard.press('Tab');
    const confirmButton = action('decide-yes');
    assert(await confirmButton.evaluate((el) => el === document.activeElement));
    await confirmButton.click({ trial: true });
    const warning = by('dialog[open] small').filter({ hasText: 'без нового запроса' });
    assert(
      await warning.evaluate((el) => {
        const row = el.getBoundingClientRect();
        const bounds = el.closest('dialog').getBoundingClientRect();
        return row.top >= bounds.top && row.bottom <= bounds.bottom;
      }),
    );
    await image('cleanup-approval-actions-320');
    assert.deepEqual(errors, []);
    api.check();
    await hits();
    console.log(
      'ok  cleanup rules, protected preview, live Moscow schedule and reconfirmation on mobile',
    );
  } finally {
    await page.close();
  }
};
