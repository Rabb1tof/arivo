// Real browser against a disposable panel. Controlled replies exercise
// network loss, consent and mobile layout, not host operations.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, saveCoverage }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const send = (name) => by('[data-form="' + name + '"] button[type=submit]').click();
  const field = (name) => by('dialog [name="' + name + '"]');
  const id = 'notes:prod';
  const app = {
    id,
    version: '1.2.0',
    project: 'notes',
    instance: 'prod',
    method: 'compose',
    service: 'web',
    repo: 'https://git.example.test/team/notes',
    branch: 'main',
    source: 'compose.yaml',
    port: 8080,
    publish: 9040,
    domains: ['notes.example.test'],
    ports: [],
    variables: ['APP_KEY'],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: 1770000000 },
  };
  const config = { arch: 'x86_64', docker: '29.1.0', compose: '2.37.1', restic: '0.16.4' };
  const installed = [];
  let onlyLegacy = true;
  const checks = [];
  let installs = 0;
  let releaseIndex,
    reviewing = true;
  const index = new Promise((resolve) => (releaseIndex = resolve));
  let submitted = [],
    reviews = [],
    job,
    polls = 0;
  const routes =
    /\/(?:nodes\/local\/projects|nodes\/(?:local|target|alternative)\/(?:backup-status|package-install(?:-plan)?|package-refresh)|panel\/(?:nodes|migration-(?:review|start)|placements))$/;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'nodes') {
      const original = await (await r.fetch()).json();
      // This block provides a real protocol response for a simulated executor
      // on both ends. The observer remains read-only.
      const previous = original[0];
      const enabled = ['apps', 'backups', 'migration', 'packages', 'network'];
      original[0] = {
        ...previous,
        broker: true,
        snapshot: {
          ...previous.snapshot,
          privileges: previous.snapshot?.privileges ?? { enabled },
        },
      };
      return send([
        ...original,
        {
          ...original[0],
          local: false,
          id: 'observer',
          name: 'Наблюдатель',
          online: true,
          control: false,
        },
        {
          ...original[0],
          local: false,
          id: 'previous',
          name: 'Архив',
          version: '0.17.0-rc.1',
          online: true,
          control: true,
        },
        ...(onlyLegacy
          ? []
          : ['target', 'alternative'].map((id) => ({
              ...original[0],
              local: false,
              id,
              name: id === 'target' ? 'Другая площадка' : 'Alt · Новая',
              online: true,
              control: true,
            }))),
      ]);
    }
    if (op === 'projects') return send([app]);
    const node = r.request().url().split('/').at(-2);
    if (op === 'backup-status') {
      checks.push(node);
      return send({
        executor: true,
        data_verification: true,
        backup_protocol: 2,
        installed: installed.includes(node),
        settings: null,
        items: [],
        trials: [],
      });
    }
    if (op === 'package-refresh') {
      assert.equal(node, 'target');
      reviewing = false;
      await index;
      return send({});
    }
    if (op === 'package-install-plan') {
      assert.deepEqual(data, { component: 'restic' });
      return send({
        changes: [
          {
            name: 'restic',
            id: 'restic:amd64',
            arch: 'amd64',
            source: 'Ubuntu',
            version: '0.16.4',
          },
        ],
        blocked: node === 'target' && reviewing ? ['Проверьте список пакетов.'] : [],
        services: [],
        plan: 'for-' + node,
        transaction: 'fixed',
        start: 1770000000,
        end: 1770001500,
        download: 1024,
        space: 1024,
        system: { kernel: '6.8.0' },
      });
    }
    if (op === 'package-install') {
      assert(data.request_id && data.confirm);
      assert.equal(data.component, 'restic');
      assert.equal(data.plan, 'for-' + node);
      assert(!installed.includes(node));
      if (++installs === 1) return send({});
      installed.push(node);
      return send({ applied: true, audit_failed: true });
    }
    if (op === 'migration-review') {
      reviews.push(data);
      job = {
        id: 'review-' + reviews.length,
        state: 'review',
        mode: data.mode,
        method: 'compose',
        source: 'local',
        instance: 'notes:' + (data.as_instance || 'prod'),
        created: 1770000000,
        targets: [{ node: 'target', name: 'Другая площадка', state: 'ready' }],
        domains: app.domains,
        ports: [{ host: 19091, protocol: 'tcp', target: 9091, public: true }],
        publish: 9040,
        health: '/ready',
        parallel_required: data.mode === 'copy',
        migration: {
          source_instance: id,
          from: 'Исходный сервер',
          source_running: true,
          volume_bytes: 1048576,
          volumes: { records: 1048576 },
          variables: app.variables,
          git: true,
          registries: 1,
          source_free: 1073741824,
          source_profile: config,
          target_profile: {
            ...config,
            bind: data.bind || 9041,
            missing: 1,
            free: 2147483648,
            required: 268435456,
          },
          sample_speed: 7340032,
          phase: 'review',
        },
      };
      return send(job);
    }
    if (op === 'migration-start') {
      submitted.push(data);
      job.state = 'running';
      job.targets[0].state = 'running';
      job.targets[0].message = 'Передаём копию';
      Object.assign(job.migration, { phase: 'copy', total: 2048, sent: 1024 });
      return send(job);
    }
    if (op === 'placements') {
      if (!data.id) return send(job ? [job] : []);
      polls++;
      if (polls > 1 && job.state === 'running') {
        job.state = job.targets[0].state = 'done';
        job.targets[0].message = 'Проверено';
        Object.assign(job.migration, {
          phase: 'done',
          source_running: false,
          sent: 2048,
          speed: 87000,
          checks: { databases: 1, volumes: 1 },
        });
      }
      return send(job);
    }
    return r.abort();
  });
  try {
    await saveCoverage(true);
    await page.reload();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await nav('backups');
    await act('backup-install').click();
    assert(!installed.length);
    await send('os-approve');
    await by('#toast').filter({ hasText: 'Нет подтверждения результата' }).waitFor();
    assert.equal(installs, 1);
    assert(!installed.length);
    await act('backup-install').click();
    await send('os-approve');
    await act('backup-setup').waitFor();
    assert.match(
      await by('#toast').innerText(),
      /restic установлен.+Не удалось сохранить запись журнала/,
    );
    assert.deepEqual(installed, ['local']);
    await nav('projects');
    await act('project', id).click();
    await act('transfer', id).click();
    await by('[data-form=migration-review]').waitFor();
    assert.equal(await by('[data-form=migration-review] [type=submit]').count(), 0);
    assert.match(await by('dialog').innerText(), /доступен перенос только настроек/);
    await require('./dialog_language.cjs')(page, 'en');
    assert.match(await by('dialog').innerText(), /transfer settings only/);
    await require('./dialog_language.cjs')(page, 'ru');
    assert.equal(reviews.length + submitted.length, 0);
    await page.keyboard.press('Escape');
    onlyLegacy = false;
    await act('transfer', id).click();
    await by('[data-form=migration-review]').waitFor();
    assert.equal(await field('node').inputValue(), 'target');
    assert(await by('dialog option[value=observer]').evaluate((el) => el.disabled));
    const old = by('dialog option[value=previous]');
    assert(await old.evaluate((el) => el.disabled));
    assert.match(await old.textContent(), /Обновите агент до 0\.18/);
    await field('node').selectOption('alternative');
    await act('migration-restic', 'alternative').waitFor();
    const beforeSwitch = [...checks];
    await require('./dialog_language.cjs')(page, 'de');
    assert.equal(await field('node').inputValue(), 'alternative');
    assert(
      (await act('migration-restic', 'alternative').getAttribute('aria-label')).includes(
        'Alt · Новая',
      ),
    );
    assert.equal(await act('migration-restic', 'target').count(), 0);
    assert.deepEqual(checks, beforeSwitch);
    await require('./dialog_language.cjs')(page, 'ru');
    await field('node').selectOption('target');
    await act('migration-restic', 'target').waitFor();
    assert.equal(submitted.length + reviews.length, 0);
    await act('migration-settings').click();
    await by('[data-form=transfer]').waitFor();
    await act('migration-data').click();
    await by('[data-form=migration-review]').waitFor();
    // A late failure from a closed dialog must not rebind the new back
    // button to this earlier transfer draft.
    await act('migration-restic', 'target').click();
    await act('os-retry-index').click();
    const oldButton = await act('confirm').elementHandle();
    await Promise.all([page.waitForRequest(/\/target\/package-refresh$/), oldButton.click()]);
    await by('#os-index-progress').waitFor();
    await page.keyboard.press('Escape');
    await act('transfer', id).click();
    await by('[data-form=migration-review]').waitFor();
    await by('dialog [name=mode][value=copy]').check();
    await by('dialog details summary').click();
    await field('as_instance').fill('copy-a');
    await field('bind').fill('9041');
    await act('migration-restic', 'target').click();
    await by('dialog')
      .getByText(/План · Другая площадка/)
      .waitFor();
    assert.deepEqual(installed, ['local']);
    releaseIndex();
    await page.waitForFunction((b) => !b.hasAttribute('data-pending'), oldButton);
    await act('os-back').click();
    assert.equal(await field('as_instance').inputValue(), 'copy-a');
    await act('migration-restic', 'target').click();
    await send('os-approve');
    await by('[data-form=migration-review]').waitFor();
    await by('[data-restic-check]').waitFor({ state: 'hidden' });
    assert.match(await by('dialog').innerText(), /Не удалось сохранить запись журнала/);
    assert.deepEqual(installed, ['local', 'target']);
    assert.equal(await field('as_instance').inputValue(), 'copy-a');
    assert.equal(await field('bind').inputValue(), '9041');
    assert(await by('dialog [name=mode][value=copy]').isChecked());
    assert(!submitted.length && !reviews.length);
    await send('migration-review');
    await field('confirm_data').check();
    await field('confirm_pause').check();
    const choose = require('./dialog_language.cjs');
    for (const [tag, label] of [
      ['en', 'Create independent copy'],
      ['de', 'Unabhängige Kopie erstellen'],
      ['ru', 'Создать независимую копию'],
    ]) {
      await choose(page, tag);
      assert.equal(await by('[data-form=migration-start] [type=submit]').innerText(), label);
      assert(await field('confirm_data').isChecked());
      assert(await field('confirm_pause').isChecked());
      assert(!(await field('confirm_parallel').isChecked()));
      assert((await by('dialog').innerText()).includes('Другая площадка'));
      assert.equal(reviews.length, 1);
      assert.equal(submitted.length, 0);
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await assertNoOverflow(page);
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await field('confirm_parallel').focus();
      assert(
        await field('confirm_parallel').evaluate(
          (el) => document.activeElement === el && !el.checked,
        ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize(wide);
    }
    await send('migration-start');
    assert(await field('confirm_parallel').evaluate((e) => e.validity.valueMissing));
    assert.equal(submitted.length, 0);
    await shot('migration-copy-review');
    await act('migration-edit').click();
    assert.equal(await field('as_instance').inputValue(), 'copy-a');
    await by('dialog [name=mode][value=move]').check();
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await shot('migration-mobile');
    await send('migration-review');
    await by('[data-form=migration-start]').waitFor();
    assert.equal(await field('confirm_parallel').count(), 0);
    assert.equal(await by('dialog [name=confirm_data]').isChecked(), false);
    assert.equal(submitted.length, 0);
    await assertNoOverflow(page);
    assert(await by('dialog').evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
    assert.equal(await by('dialog').evaluate((el) => el.scrollTop), 0);
    await shot('migration-review-mobile');
    for (const tag of ['de', 'en', 'ru']) {
      await choose(page, tag);
      assert(!(await field('confirm_data').isChecked()));
      assert(!(await field('confirm_pause').isChecked()));
      assert.equal(await field('confirm_parallel').count(), 0);
      assert((await by('dialog').innerText()).includes('127.0.0.1:9041'));
      assert.equal(reviews.length, 2);
      assert.equal(submitted.length, 0);
    }
    await page.setViewportSize({ width: 320, height: 730 });
    await assertNoOverflow(page);
    const binding = by('dialog dd').filter({ hasText: '127.0.0.1:9041' });
    assert(
      await binding.evaluate(
        (el) => el.offsetHeight <= Math.ceil(parseFloat(getComputedStyle(el).lineHeight)),
      ),
      'Local address should fit on a single line on a small phone',
    );
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await field('confirm_data').focus();
    await page.keyboard.press('Space');
    await field('confirm_pause').check();
    await send('migration-start');
    await by('#placement-state progress').waitFor();
    assert.equal(submitted.length, 1);
    assert.deepEqual(reviews.at(-1), {
      source: 'local',
      node: 'target',
      bind: 9041,
      as_instance: 'copy-a',
      mode: 'move',
      instance: id,
    });
    assert.deepEqual(submitted[0], {
      source: 'local',
      node: 'target',
      id: job.id,
      confirm_pause: true,
      confirm_data: true,
      confirm_stop: true,
      confirm_parallel: false,
    });
    await by('.migration-list')
      .getByText(/Вебхуки/)
      .waitFor();
    const text = await by('#placement-state').innerText();
    assert.match(text, /notes.example.test/);
    assert.match(text, /APP_KEY/);
    assert.match(text, /19091\/tcp/);
    assert.match(text, /9040\/HTTP/);
    assert.match(text, /Данные сохранены/i);
    assert.match(text, /127\.0\.0\.1:9041/);
    assert.equal(await act('stop-source').count(), 0);
    await assertNoOverflow(page);
    await shot('migration-checklist-mobile');
    job.state = job.targets[0].state = 'failed';
    job.targets[0].message = 'План устарел';
    job.migration.source_running = false;
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await by('#placement-state').getByText('План устарел').waitFor();
    assert.match(await by('#placement-state').innerText(), /Проверьте состояние/);
    assert.doesNotMatch(await by('#placement-state').innerText(), /Остановлен, данные сохранены/);
    job.state = job.targets[0].state = 'unknown';
    job.targets[0].message = 'Original transfer receipt';
    job.targets[0].presentation = { key: 'server.transfer.unknown', args: {} };
    job.migration.source_running = null;
    job.migration.target_key = 'arivo-' + 'a'.repeat(16);
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await by('#placement-state')
      .getByText(/migration-pending.json/)
      .waitFor();
    await by('#placement-state')
      .getByText(/Сначала сверьте данные/)
      .waitFor();
    assert.equal(await act('stop-source').count(), 0);
    await assertNoOverflow(page);
    const changeLanguage = require('./draft_language.cjs');
    for (const [tag, notice] of [
      ['de', 'nicht wiederholt'],
      ['en', 'did not retry'],
      ['ru', 'Повторного запуска не было'],
    ]) {
      await page.setViewportSize(wide);
      await changeLanguage(page, tag);
      await page.setViewportSize({ width: 375, height: 815 });
      assert((await by('#placement-state').innerText()).includes(notice));
      assert.equal(submitted.length, 1);
      assert.equal(await act('stop-source').count(), 0);
      await assertNoOverflow(page);
    }
    await shot('migration-review-required-mobile');
    await page.setViewportSize(wide);
    await act('migration-instance', 'local').click();
    await act('transfer', id).waitFor();
    assert.equal(submitted.length, 1);
    await nav('overview');
  } finally {
    releaseIndex();
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await saveCoverage(true);
    await page.reload();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  }
  console.log(
    'ok  migration source and target selection, explicit parallel consent, progress and mobile switch checklist',
  );
};
