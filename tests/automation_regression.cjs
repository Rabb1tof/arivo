// Controlled HTTP responses only. Every request is intercepted before DNS.
const assert = require('node:assert/strict');
const path = require('node:path');
const chooseInDialog = require('./dialog_language.cjs');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');

module.exports = async function automationRegression(browser) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'automation-regression');
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.setDefaultTimeout(7500);
  const by = (s) => page.locator(s);
  const act = (name) => by('[data-action="' + name + '"]:visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const nav = async (target) => {
    await page.goto(origin + '/#' + target);
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  };
  const route = (url, cb) => page.route(origin + '/api/v1/' + url, cb);
  const reply = (url, cb) => route(url, (r) => r.fulfill({ json: cb(r.request().postDataJSON()) }));
  const shot = async (label) => {
    if (process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
  };
  const mobile = async () => {
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          Array.from(document.querySelectorAll('dialog[open]')).every(
            (d) => d.scrollWidth <= d.clientWidth + 1,
          ),
      ),
    );
  };
  try {
    await page.clock.install();
    const host = { name: 'Hub', os: 'Linux', total: 1024 ** 3, capacity: 8 * 1024 ** 3, cores: 1 };
    const snapshot = {
      host,
      ts: Math.floor(Date.now() / 1000),
      free: 4 * 1024 ** 3,
      disk: 4 * 1024 ** 3,
      load: [1, 1, 1],
      ram: 128 * 1024 ** 2,
      privileges: { enabled: ['services', 'cleanup'] },
    };
    const local = {
      id: 'local',
      local: true,
      control: true,
      online: true,
      workflows: true,
      snapshot,
    };
    const edge = { id: 'edge', name: 'Edge', control: true, online: true, snapshot };
    let revoked = false;
    await reply('panel/nodes', () => (revoked ? [local] : [local, edge]));
    const files = Array.from({ length: 8 }, (_, index) => ({
      id: 'f' + (index + 1),
      name: 'file-' + (index + 1) + '.log',
      kind: 0,
      bytes: 1024,
      age: 30,
    }));
    let release, mark;
    const delayed = new Promise((resolve) => {
      release = resolve;
    });
    const calculating = new Promise((resolve) => {
      mark = resolve;
    });
    const selections = [];
    await route('nodes/local/cleanup-preview', async (r) => {
      const ids = r.request().postDataJSON().only;
      const items = files.filter((i) => !ids || ids.includes(i.id));
      if (ids) {
        selections.push(ids);
        if (selections.length === 1) {
          mark();
          await delayed;
        }
      }
      return r.fulfill({
        json: {
          selectable: true,
          items,
          count: items.length,
          bytes: items.length * 1024,
          snapshot: 'full',
          confirmed: ids ? 'picked-' + selections.length : 'full',
        },
      });
    });
    let jobReads = 0;
    const approval = {
      release: 'a'.repeat(32),
      lineage: 'b'.repeat(32),
      destination: 'd'.repeat(64),
      running: true,
    };
    await reply('nodes/local/backup-status', () => ({
      installed: true,
      data_verification: true,
      backup_protocol: 2,
      destination: approval.destination,
      settings: { location: '/fixture/night' },
    }));
    await reply('nodes/local/projects', () => [
      {
        id: 'site:prod',
        method: 'compose',
        runtime: {
          running: approval.running,
          release: approval.release,
          lineage: approval.lineage,
        },
      },
    ]);
    const job = {
      id: 'job',
      action: 'backup',
      backup: { ...approval },
      title: 'Nightly',
      targets: ['local'],
      zone: 'UTC',
      cron: '0 3 * * *',
      instance: 'site:prod',
      revision: 4,
      window_minutes: 7,
      paused: false,
      running: 'active',
      last: {
        state: 'unknown',
        targets: [
          {
            node: 'local',
            success: false,
            message: 'Original remote result',
            presentation: { key: 'server.schedule.unknown', args: {} },
          },
        ],
      },
      next: [snapshot.ts + 500],
    };
    const writes = [];
    const edits = [];
    const jobTitles = {};
    await reply('panel/jobs', () => {
      jobReads++;
      return { jobs: [job], job_titles: jobTitles, events: [], builtin: [] };
    });
    const previews = [];
    const moscow = Date.UTC(2026, 5, 14, 14, 47, 0) / 1000;
    await reply('auth/language', (data) => data);
    await reply('panel/job-preview', (request) => {
      previews.push(request);
      return {
        next:
          request.zone === 'Europe/Moscow' && request.cron === '47 17 * * *'
            ? [moscow, moscow + 86400, moscow + 172800]
            : [snapshot.ts + 300, snapshot.ts + 600, snapshot.ts + 900],
      };
    });
    await route('panel/job-save', (r) => {
      const body = r.request().postDataJSON();
      writes.push(body.job);
      edits.push(body.title_edited);
      return r.fulfill({
        status: 400,
        json: { error: 'Задание изменилось. Откройте актуальные настройки.' },
      });
    });
    let rule = {
      id: 'orphan',
      node: 'edge',
      generation: 8,
      name: 'Watch Edge',
      description: 'Сообщить об остановке',
      former_node: 'Edge',
      paused: true,
    };
    await reply('panel/trigger-list', (request) => ({
      items: request.node === 'edge' && rule ? [rule] : [],
      detached: revoked && rule ? [rule] : [],
    }));
    const removed = [];
    await reply('panel/trigger-delete', (body) => {
      removed.push(body);
      rule = null;
      return true;
    });
    await reply('panel/revoke', (body) => {
      assert.equal(body.id, 'edge');
      revoked = true;
      return true;
    });

    await page.goto(origin + '/#cleanup');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await act('cleanup-config').click();
    await field('mode').selectOption('auto');
    await by('dialog code')
      .filter({ hasText: 'sudo arivo settings --enable auto-cleanup' })
      .waitFor();
    assert(await by('dialog [type=submit]').isDisabled());
    await field('mode').selectOption('report');
    assert(await by('dialog [type=submit]').isEnabled());
    await close();
    await act('preview-clean').click();
    const box = (id) => by('dialog [data-change=clean-one][value="' + id + '"]');
    await box('f8').uncheck();
    await act('remove-files').click();
    await calculating;
    await box('f1').uncheck();
    await box('f8').check();
    release();
    await by('dialog [role=alert]').filter({ hasText: 'Выбор изменился' }).waitFor();
    assert.equal(await act('confirm').count(), 0);
    assert.deepEqual(api.commands('cleanup-run'), []);
    await act('remove-files').click();
    await by('dialog details summary').click();
    await page.setViewportSize({ width: 360, height: 800 });
    await mobile();
    const names = await by('dialog .clean-confirm li').allTextContents();
    assert.equal(names.length, 7);
    assert(names.every((line, i) => line.includes(files[i + 1].name)));
    await shot('cleanup-reviewed-files-mobile');
    await act('confirm').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(
      api.commands('cleanup-run').map((r) => [r.confirmed, r.only]),
      [['picked-2', files.slice(1).map((f) => f.id)]],
    );
    console.log('ok  a stale equal-sized cleanup selection never reaches delete');

    await nav('jobs');
    const card = by('[data-action=job-detail][data-id=job]');
    await card.filter({ hasText: 'выполняется' }).click();
    const before = jobReads;
    for (const [tag, reason] of [
      ['de', 'letzten Snapshot'],
      ['en', 'check the latest snapshot'],
      ['ru', 'сверьте последний снимок'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('dialog .grant-row').innerText()).includes(reason));
      assert.equal(await by('dialog #modal-title').innerText(), job.title);
      assert(await act('job-run').isDisabled());
      assert.equal(jobReads, before);
      assert.equal(writes.length, 0);
    }
    job.running = null;
    job.last = { state: 'done', at: snapshot.ts, duration: 1, actor: 'scheduler' };
    await page.clock.fastForward(8000);
    assert(await by('dialog[open]').isVisible());
    assert.equal(jobReads, before);
    await close();
    await card.filter({ hasText: 'Готово' }).waitFor();
    assert.equal(jobReads, before + 1);
    assert.deepEqual(api.commands('panel/job-run'), []);
    await card.click();
    assert(await act('job-run').isEnabled());
    await act('job-run').click();
    await act('confirm').waitFor();
    assert.match(await by('dialog').innerText(), /Hub.*site:prod/);
    assert.match(await by('dialog').innerText(), /7 мин с момента подтверждения/);
    assert.match(await by('dialog').innerText(), /приложение будет недоступно/);
    assert.deepEqual(api.commands('panel/job-run'), []);
    await close();
    await card.click();
    await act('job-edit').click();
    await field('window_minutes').waitFor();
    await mobile();
    assert.equal(await field('window_minutes').inputValue(), '7');
    await field('title').fill('Edited');
    approval.running = false;
    await by('dialog [type=submit]').click();
    await by('dialog [data-backup-terms]')
      .getByText(/только для остановленного/)
      .waitFor();
    assert.equal(writes.length, 0);
    assert.equal(await field('title').inputValue(), 'Edited');
    job.revision++;
    job.paused = true;
    await by('dialog [type=submit]').click();
    await by('dialog [role=alert]').filter({ hasText: 'Задание изменилось' }).waitFor();
    assert.equal(writes.length, 1);
    assert.equal(writes[0].revision, 4);
    assert(!Object.hasOwn(writes[0], 'paused'));
    assert.equal(writes[0].title, 'Edited');
    assert.equal(writes[0].window_minutes, 7);
    assert.deepEqual(writes[0].backup, approval);
    await close();
    delete job.backup.lineage;
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await card.filter({ hasText: 'Нужна сверка' }).click();
    assert(await act('job-run').isDisabled());
    assert(await act('job-pause').isDisabled());
    await by('dialog')
      .getByText(/В старом расписании/)
      .waitFor();
    assert.match(await by('dialog').innerText(), /После сохранения нажмите «Продолжить»/);
    await act('job-edit').click();
    await by('dialog')
      .getByText(/Задание останется на паузе/)
      .waitFor();
    await close();
    job.paused = false;
    job.revision++;
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await card.filter({ hasText: 'После сверки' }).click();
    assert(await act('job-run').isDisabled());
    assert(await act('job-pause').isEnabled());
    assert.match(await by('dialog').innerText(), /После сохранения расписание начнёт действовать/);
    assert.doesNotMatch(await by('dialog').innerText(), /Продолжить/);
    // Deliver the final read after close() but before the asynchronous
    // close event removes the old controls. The original button is still in
    // the DOM in this interval, even though its dialog has closed.
    await page.evaluate(() => {
      const original = window.fetch;
      let count = 0;
      window.fetch = async (...args) => {
        const response = await original(...args);
        const path = new URL(args[0], location.href).pathname;
        if (!['/api/v1/nodes/local/backup-status', '/api/v1/nodes/local/projects'].includes(path))
          return response;
        const read = response.json.bind(response);
        response.json = async () => {
          const data = await read();
          if (++count === 2) {
            window.fetch = original;
            const modal = document.querySelector('dialog[open]');
            modal.close();
            document.body.dataset.closedOnRead = 'yes';
          }
          return data;
        };
        return response;
      };
    });
    await act('job-edit').click();
    await by('body[data-closed-on-read=yes]').waitFor();
    await by('[data-action=job-edit][aria-busy=true]').waitFor({ state: 'detached' });
    assert.equal(
      await by('dialog[open]').count(),
      0,
      'editing must not reopen after closing the detail view',
    );
    await card.filter({ hasText: 'После сверки' }).click();
    await act('job-edit').click();
    await field('window_minutes').waitFor();
    await by('dialog [data-form=scheduled-job]')
      .getByText(/После сохранения расписание начнёт действовать/)
      .waitFor();
    await mobile();
    await close();
    assert.equal(writes.length, 1);
    assert.deepEqual(api.commands('panel/job-pause'), []);
    console.log('ok  jobs refresh after a modal closes and old drafts never send pause state');

    await act('job-open').click();
    const optionTitle = await field('job_action').locator('[value=inventory]').innerText();
    await field('title').fill(optionTitle);
    await field('job_action').selectOption('disks');
    assert.equal(await field('title').inputValue(), optionTitle);
    await field('zone').fill('Europe/Moscow');
    await field('at').fill('17:47');
    await field('title').fill('Übung · Замер 17:47');
    await page.clock.fastForward(350);
    await by('dialog [data-next] small')
      .filter({ hasText: '47 17 * * * · Europe/Moscow' })
      .waitFor();
    const seen = previews.length;
    const original = await by('dialog form').evaluate((f) => Array.from(new FormData(f)));
    await act('dialog-language').click();
    for (const tag of ['en', 'de', 'ru']) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      const unchanged = await by('dialog [data-next] span')
        .first()
        .evaluate(
          (el, [tag, clock]) =>
            el.innerText ===
            new Intl.DateTimeFormat(tag, {
              timeZone: 'Europe/Moscow',
              month: 'short',
              day: 'numeric',
              hour: '2-digit',
              minute: '2-digit',
            }).format(clock * 1000),
          [tag, moscow],
        );
      assert(unchanged, tag + ' · same instant and job zone');
      assert.equal(
        await by('dialog [data-form=scheduled-job] [type=submit]').innerText(),
        { en: 'Save job', de: 'Aufgabe speichern', ru: 'Сохранить задание' }[tag],
      );
      await page.setViewportSize({ width: 320, height: 680 });
      assert(
        (await by('dialog [data-next] b').innerText()).includes(
          await field('job_action').locator('option:checked').innerText(),
        ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await mobile();
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 1280, height: 900 });
      assert.deepEqual(
        await by('dialog form').evaluate((f) => Array.from(new FormData(f))),
        original,
      );
    }
    await page.clock.fastForward(500);
    assert.equal(previews.length, seen);
    assert.equal(writes.length, 1);
    assert.deepEqual(api.commands('panel/job-run'), []);
    await close();
    console.log('ok  three display languages preserve a daily 17:47 Moscow draft and its preview');

    job.title = 'Backup · site:prod';
    job.backup = { ...approval };
    jobTitles[job.id] = {
      title: 'Резервная копия · site:prod',
      presentation: { key: 'server.profile.backup', args: { id: job.instance } },
    };
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await card.filter({ hasText: jobTitles[job.id].title }).click();
    await chooseInDialog(page, 'de');
    assert.equal(await by('dialog #modal-title').innerText(), 'Sicherung · site:prod');
    await act('job-edit').click();
    await field('window_minutes').waitFor();
    for (const [tag, prefix] of [
      ['en', 'Backup'],
      ['de', 'Sicherung'],
      ['ru', 'Резервная копия'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await field('title').inputValue(), prefix + ' · site:prod');
      assert.equal(await field('window_minutes').inputValue(), '7');
      assert.equal(await field('zone').inputValue(), job.zone);
      assert.equal(writes.length, 1);
    }
    await by('dialog [type=submit]').click();
    await by('dialog [role=alert]').filter({ hasText: 'Задание изменилось' }).waitFor();
    assert.equal(writes.at(-1).title, job.title);
    assert.deepEqual(writes.at(-1).targets, job.targets);
    assert.equal(writes.at(-1).cron, job.cron);
    assert.equal(edits.at(-1), undefined);
    await field('title').fill('Meine Sicherung {id}');
    await chooseInDialog(page, 'de');
    assert.equal(await field('title').inputValue(), 'Meine Sicherung {id}');
    await chooseInDialog(page, 'ru');
    assert.equal(writes.length, 2);
    await by('dialog [type=submit]').click();
    await by('dialog [role=alert]').filter({ hasText: 'Задание изменилось' }).waitFor();
    assert.equal(writes.length, 3);
    assert.equal(edits.at(-1), true);
    assert.equal(writes.at(-1).title, 'Meine Sicherung {id}');
    assert.deepEqual(writes.at(-1).targets, job.targets);
    assert.deepEqual(api.commands('panel/job-run'), []);
    await close();
    console.log('ok  a generated backup title follows the reader until explicitly edited');

    await act('trigger-new').click();
    await field('signal').selectOption('service');
    await field('action').selectOption('restart');
    await by('dialog code')
      .filter({ hasText: 'sudo arivo settings --enable auto-restart' })
      .waitFor();
    assert(await field('dry_run').isChecked());
    assert(await by('dialog [type=submit]').isEnabled());
    await field('dry_run').uncheck();
    assert(await by('dialog [type=submit]').isDisabled());
    await mobile();
    await act('dialog-language').click();
    for (const tag of ['en', 'de', 'ru']) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await field('signal').inputValue(), 'service');
      assert.equal(await field('action').inputValue(), 'restart');
      assert.equal(await field('dry_run').isChecked(), false);
      assert(await by('dialog [type=submit]').isDisabled());
      assert.equal(
        await by('dialog code').innerText(),
        'sudo arivo settings --enable auto-restart',
      );
      assert.equal(
        await page.evaluate(
          async () => (await import('/language.js')).languageDiagnostics().missing,
        ),
        0,
      );
    }
    await act('dialog-language').click();
    await field('action').selectOption('notify');
    assert(await by('dialog [type=submit]').isEnabled());
    await close();
    console.log('ok  local restart permission keeps test mode and notifications usable');

    await page.setViewportSize({ width: 1280, height: 900 });
    await nav('nodes');
    await by('[data-action=revoke][data-id=edge]').click();
    await by('dialog').filter({ hasText: 'Watch Edge' }).waitFor();
    assert.match(await by('dialog').innerText(), /Внешние проверки/);
    assert.match(await by('dialog').innerText(), /выданные ключи SSH/);
    await act('confirm').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('[data-action=revoke][data-id=edge]').waitFor({ state: 'detached' });
    await nav('jobs');
    await by('[data-detached-rules]').filter({ hasText: 'Watch Edge' }).waitFor();
    assert.equal(await by('[data-detached-rules] button').count(), 1);
    await page.setViewportSize({ width: 360, height: 800 });
    await mobile();
    await act('delete-retired-rule').click();
    await act('confirm').click();
    await by('[data-detached-rules]').waitFor({ state: 'detached' });
    assert.deepEqual(removed, [{ node: 'edge', id: 'orphan', generation: 8, confirm: true }]);
    console.log('ok  revocation names affected rules and offers deletion only on the former node');
    api.check();
    assert.deepEqual(errors, []);
    await hits();
  } finally {
    await page.close();
  }
};
