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
    await on('nodes/local/disk-overview', () => ({ checked: diskTime, items: [], warnings: [] }));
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
    await page.goto(origin + '/#cleanup');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] button[type=submit]').click();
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
    await action('preview-clean').click();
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
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(saves.length, 2);
    assert.equal(saves[1].policy.server.journal, 31);
    assert.deepEqual(
      previews.filter((d) => d.policy).map((d) => d.policy.server.journal),
      [30, 15, 31],
    );
    assert.equal(api.commands('cleanup-run').length, 0);
    inbox.decisions = inbox.unread = 1;
    inbox.items.push({
      id: 'check-cleanup',
      operation_id: 'check-cleanup',
      operation: 'node.save-cleanup',
      actor: 'operator',
      title: 'Изменить правила очистки',
      can_decide: true,
      node: 'local',
      state: 'pending',
      created: clock,
      expires: clock + 3600,
      summary: {
        Сейчас: 'Только отчёт · Ежедневно · 17:47 МСК',
        'Текущие сроки': 'Системный журнал · 30 дн.',
        'После сохранения': 'Автоочистка · Ежедневно · 17:47 МСК',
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
      'Автоочистка',
      '31 дн.',
      '/srv/sample/logs',
      'без нового запроса',
      'все службы',
    ])
      assert(details.includes(text), text);
    assert.equal(await action('decide-yes').innerText(), 'Сохранить правила');
    await image('cleanup-approval-320');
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
