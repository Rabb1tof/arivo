// Real page and routing, controlled executor responses for workflows that
// would otherwise create real containers or need the release signing key.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const act = (action, id) =>
    by(
      '[data-action="' + action + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible',
    ).first();
  const view = page.viewportSize();
  const field = (n) => by('dialog [name="' + n + '"]:visible').first();
  const submit = () => by('dialog button[type=submit]:visible').first().click();
  await nav('projects');
  await act('go', 'templates').click();
  await act('catalog-show').click();
  await by('dialog')
    .getByText(/Встроенный/)
    .waitFor();
  await act('job-open', 'catalog').click();
  assert.equal(await field('job_action').inputValue(), 'catalog');
  await page.keyboard.press('Escape');
  const match =
    /\/nodes\/local\/(catalog-check|catalog-apply|catalog-status|installed-recipe|projects|package-requirements|backup-[a-z]+|template-(plan|apply))$/;
  const id = 'notes:prod';
  const app = {
    id,
    template: 'n8n',
    version: '1.1.0',
    template_hash: 'a'.repeat(64),
    project: 'notes',
    instance: 'prod',
    method: 'compose',
    service: 'app',
    source: 'templates/n8n/compose.yaml',
    publish: 0,
    port: 5678,
    ports: [],
    domains: ['app.example.org'],
    variables: ['DB_PASSWORD'],
    runtime: {
      release: 'a'.repeat(32),
      lineage: 'a'.repeat(32),
      running: true,
      targets: [],
      changed: 1000,
    },
  };
  const status = {
    executor: true,
    installed: true,
    destination: 'd'.repeat(64),
    data_verification: true,
    backup_protocol: 2,
    local: '/var/backups/arivo',
    settings: null,
    items: [],
    trials: [],
  };
  const catalog = {
    active: {
      label: 'Встроенный · 1.2.3',
      revision: 0,
      labels: { label: { key: 'server.catalog.embedded', args: { version: '1.2.3' } } },
    },
    warning: 'Catalog was not verified',
    labels: { warning: { key: 'server.catalog.fallback', args: {} } },
    checked: 1770000000,
  };
  const archived = 'retired:prod';
  let older = [];
  const pages = [];
  let approved = false;
  let plans = 0,
    blocked = true;
  await page.route(match, (route) => {
    const op = route.request().url().split('/').pop();
    const body = route.request().postDataJSON();
    const send = (json) => route.fulfill({ json });
    if (op === 'projects') return send([app]);
    if (op === 'installed-recipe') {
      assert.equal(body.id, app.id);
      return send({
        id: app.template,
        hash: app.template_hash,
        release: app.runtime.release,
        version: app.version,
      });
    }
    if (op === 'package-requirements') {
      assert.deepEqual(body, { method: 'compose', git: false, ssh: false });
      return send({
        manager: 'apt',
        tools: [{ kind: 'compose', required: true, ready: true, providers: [] }],
      });
    }
    if (op === 'catalog-status') return send(catalog);
    if (op === 'backup-status') {
      if (!older.length) return send(status);
      pages.push(body);
      const start = body.offset || 0;
      const all = body.id === archived ? older : status.items;
      const list = body.snapshot ? all.filter((r) => r.snapshot === body.snapshot) : all;
      const items = list.slice(start, start + body.limit);
      return send({
        ...status,
        items,
        total: list.length,
        offset: start,
        next_offset: start + items.length < list.length ? start + items.length : null,
        instances:
          body.instances_offset === 1
            ? [
                {
                  id: archived,
                  count: 7,
                  latest: older[0].created,
                  checked: older[6].checked,
                  protected: true,
                },
              ]
            : [
                {
                  id,
                  count: 1,
                  latest: status.items[0].created,
                  checked: status.items[0].checked,
                  protected: false,
                },
              ],
        next_instances_offset: body.instances_offset === 1 ? null : 1,
      });
    }
    if (op === 'template-plan') {
      plans++;
      return send({
        id,
        template: 'n8n',
        current: '1.1.0',
        next: '2.0.1',
        installed: 'a'.repeat(64),
        revision: 'b'.repeat(64),
        changed: true,
        blocked: blocked ? ['app · New system permissions are required'] : [],
        blocked_labels: blocked
          ? [{ key: 'server.recipe_update.grants', args: { name: 'app' } }]
          : [],
        services: [
          {
            service: 'app',
            change: 'tag',
            from: 'n8nio/n8n:1.1.0',
            to: 'n8nio/n8n:2.0.1',
            major: true,
            variables: ['DB_PASSWORD'],
            mounts_before: ['database:/db', 'cache:/cache'],
            mounts_after: ['database:/db', 'cache:/cache'],
            was: [],
            needs: [],
          },
        ],
        retained: ['DB_PASSWORD'],
        generated: [],
        added: [],
        domains: app.domains,
        arch: 'x86_64',
        free: 20 * 1024 ** 3,
        disk: 2,
        volumes_before: ['database'],
        volumes_after: ['database'],
        ports: [],
        defaults: [],
        plan: 'fresh',
        expires: Math.floor(Date.now() / 1000) + 900,
        backup: 'b'.repeat(64),
        major: true,
      });
    }
    assert.match(body.request_id, /^[0-9a-f-]{36}$/);
    if (op === 'catalog-check') {
      assert.equal(body.package.payload, 'test');
      catalog.available = { label: 'catalog-demo', hash: 'test-signature' };
      catalog.changes = ['n8n'];
      return send({ available: true });
    }
    if (op === 'catalog-apply') {
      assert.equal(body.hash, catalog.available.hash);
      catalog.active = catalog.available;
      delete catalog.available;
      return send({ version: catalog.active.label });
    }
    if (op === 'backup-save') {
      assert.equal(body.settings.kind, 'local');
      assert.equal(body.stored, true);
      assert(!body.settings.access_key);
      status.settings = { kind: 'local', keep: 7, location: '/var/backups/arivo/sample' };
      return send(status);
    }
    if (op === 'backup-create') {
      assert.equal(body.release, app.runtime.release);
      assert.equal(body.lineage, app.runtime.lineage);
      assert.equal(body.destination, status.destination);
      assert.equal(body.running, app.runtime.running);
      const saved = {
        id,
        snapshot: 'b'.repeat(64),
        keep_allowed: true,
        lineage: app.runtime.lineage,
        created: 1770000000,
        checked: 0,
        volumes: ['data'],
        exports: ['postgres.sql'],
        bytes: 44444,
      };
      status.items = [saved];
      return send(saved);
    }
    if (op === 'backup-verify') {
      assert.equal(body.snapshot, status.items[0].snapshot);
      assert.equal(body.destination, status.destination);
      if (status.items[0].keep_allowed === false) assert.equal(body.keep, false);
      status.items[0].checked = 1770000040;
      return send({
        item: { ...status.items[0], retention_pending: body.keep === false },
        result: { data_verified: true, services: 3, volumes: 1, databases: 1, port: 5678 },
      });
    }
    if (op === 'backup-discard') {
      assert.equal(body.id, archived);
      assert.equal(body.key, status.trials[0].key);
      assert(body.confirm);
      status.trials = [];
      return send({ discarded: true });
    }
    if (op === 'template-apply') {
      assert.equal(body.approval.plan, 'fresh');
      assert.equal(body.approval.major, true);
      assert.deepEqual(body.values, {});
      approved = true;
      app.version = '2.0.1';
      return send({ id, version: '2.0.1', healthy: true, http: true });
    }
    throw new Error('unexpected ' + op);
  });
  try {
    await nav('projects');
    await act('go', 'templates').click();
    await act('catalog-show').click();
    await by('dialog summary').click();
    await by('[data-change=catalog-import]').setInputFiles({
      name: 'arivo-catalog.json',
      mimeType: 'application/json',
      buffer: Buffer.from(JSON.stringify({ payload: 'test', signature: 'fixture' })),
    });
    await act('catalog-use').waitFor();
    for (const [tag, caption] of [
      ['de', 'Katalog übernehmen'],
      ['en', 'Apply catalog'],
      ['ru', 'Принять каталог'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert.equal(await act('catalog-use').innerText(), caption);
      const builtIn = { de: 'Integriert', en: 'Built-in', ru: 'Встроенный' };
      const fallback = {
        de: 'letzten geprüften Katalog',
        en: 'last verified catalog',
        ru: 'последний проверенный каталог',
      };
      const review = await by('dialog').innerText();
      assert(review.includes(builtIn[tag] + ' · 1.2.3') && review.includes(fallback[tag]));
      assert(review.includes('catalog-demo'));
      assert.equal(await act('catalog-use').getAttribute('data-id'), 'test-signature');
      assert.notEqual(catalog.active.label, 'catalog-demo');
    }
    await shot('catalog-status');
    await act('catalog-use').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(catalog.active.label, 'catalog-demo');
    await nav('backups');
    await act('backup-setup').click();
    await field('kind').selectOption('s3');
    await field('s3_endpoint').waitFor();
    await field('kind').selectOption('local');
    await field('password').fill('long-test-passphrase');
    await field('repeat').fill('does-not-match');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'Пароли не совпадают.' }).waitFor();
    await field('repeat').fill('long-test-passphrase');
    await field('stored').check();
    await submit();
    await act('backup-start').click();
    await submit();
    await act('backup-restore').waitFor();
    assert(status.items[0].checked);
    await by('#view')
      .getByText(/Старая версия может показывать неполный список/)
      .waitFor();
    await page.setViewportSize({ width: 375, height: 812 });
    await assertNoOverflow(page);
    await shot('backups-mobile');
    await act('backup-restore').click();
    await field('keep').waitFor();
    await submit();
    await by('dialog')
      .getByText(/Повторите только очистку/)
      .waitFor();
    app.template = 'headscale';
    await act('backup-finish').click();
    // The replacement project does not dictate this archive's mode.
    await act('backup-restore').click();
    await field('keep').waitFor();
    await page.keyboard.press('Escape');
    app.template = 'n8n';
    status.items[0].keep_allowed = false;
    await act('backup-restore').click();
    await by('dialog')
      .getByText(/удалён сразу после проверки/)
      .waitFor();
    assert.equal(await by('dialog [name=keep]').count(), 0);
    await assertNoOverflow(page);
    await submit();
    app.template = 'n8n';
    await act('backup-finish').click();
    await act('backup-schedule').click();
    assert.equal(await field('job_action').inputValue(), 'backup');
    assert.equal(await field('verify').isChecked(), true);
    await page.keyboard.press('Escape');
    status.settings.keep = 6;
    older = Array.from({ length: 7 }, (_, i) => ({
      ...status.items[0],
      id: archived,
      snapshot: String(i + 1).repeat(64),
      created: 1760000000 - i * 3600,
      checked: i === 6 ? 1760000100 : 0,
      protected: i === 6,
    }));
    status.trials = [
      {
        key: 'arivo-check-' + 'c'.repeat(32),
        created: 1760000100,
        id: archived,
        cleanup_pending: true,
      },
    ];
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await act('backup-discard').waitFor();
    assert.match(await act('backup-discard').innerText(), /Повторить очистку/);
    await act('backup-discard').click();
    await act('confirm').click();
    await act('backup-discard').waitFor({ state: 'hidden' });
    await by('[data-change=backup-select]').selectOption(archived);
    await by('#view').getByText('Копии 1–6 из 7').waitFor();
    assert.equal(await act('backup-start').count(), 0);
    await by('#view')
      .getByText(/занимает дополнительное место/)
      .waitFor();
    await act('backup-page', '6').click();
    await by('#view').getByText('Копия 7 из 7').waitFor();
    assert.equal(await by('#backup-page').evaluate((el) => document.activeElement === el), true);
    await by('#view')
      .getByText(/Сохранена сверх лимита/)
      .waitFor();
    await assertNoOverflow(page);
    await shot('backup-archived-mobile');
    await act('backup-restore', older[6].snapshot).click();
    await by('dialog').getByText('retired / prod').waitFor();
    assert.deepEqual(pages.at(-1), { id: archived, snapshot: older[6].snapshot, limit: 1 });
    assert.equal(await by('dialog [name=keep]').count(), 0);
    await page.keyboard.press('Escape');
    delete older[6].keep_allowed;
    await act('backup-restore', older[6].snapshot).click();
    await by('dialog')
      .getByText(/не подтвердил возможность оставить/)
      .waitFor();
    assert.equal(await by('dialog [name=keep]').count(), 0);
    await page.keyboard.press('Escape');
    await act('backup-page', '0').click();
    await by('#view').getByText('Копии 1–6 из 7').waitFor();
    assert(pages.some((q) => q.instances_offset === 1));
    await page.setViewportSize(view);
    await nav('projects');
    await act('project', id).click();
    await act('recipe-review').click();
    await by('#recipe-review').waitFor();
    for (const [tag, warning] of [
      ['de', 'Neue Systemberechtigungen erforderlich'],
      ['en', 'New system permissions are required'],
      ['ru', 'нужны новые системные разрешения'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await by('#recipe-review').innerText()).includes('app · ' + warning));
      assert.equal(await by('[data-form=recipe-approve]').count(), 0);
      assert.equal(plans, 1);
      assert.equal(approved, false);
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    blocked = false;
    await act('recipe-review').click();
    await by('#recipe-review').waitFor();
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'Подтвердите смену' }).waitFor();
    assert.equal(approved, false);
    await field('major').check();
    assert.equal(await by('dialog [role=alert]').innerText(), '');
    const button = by('[data-form=recipe-approve] [type=submit]');
    for (const [tag, caption] of [
      ['de', 'Aktualisieren und prüfen'],
      ['en', 'Update and verify'],
      ['ru', 'Обновить и проверить'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert(await field('major').isChecked());
      assert.equal(await button.innerText(), caption);
      assert.match(await by('#recipe-review').innerText(), /n8nio\/n8n:2\.0\.1/);
      const mounts = await by('#recipe-review .version-row small')
        .filter({ hasText: 'database:/db' })
        .innerText();
      assert.equal(mounts.split('database:/db').length, 2);
      assert(!mounts.includes('→'));
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await assertNoOverflow(page);
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await button.scrollIntoViewIfNeeded();
      assert(
        await button.evaluate((el) => {
          const box = el.getBoundingClientRect();
          return el.contains(
            document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2),
          );
        }),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize(view);
      assert.equal(plans, 2);
      assert.equal(approved, false);
    }
    await shot('template-compare');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(approved, true);
    // Keep this fixture active until the updated project and its component
    // check have settled. The next suite owns a different package fixture.
    await by('#view').getByText('2.0.1', { exact: true }).first().waitFor();
    const recipe = by('#view dl > div').filter({ hasText: 'Версия шаблона' });
    assert.equal(await recipe.locator('dd').innerText(), '2.0.1');
    assert.equal(await by('[data-frozen-version]').innerText(), 'Версия неизвестна');
    await by('#instance-tools').getByText('Компоненты готовы').waitFor();
    await nav('overview');
  } finally {
    await page.unroute(match);
    await page.setViewportSize(view);
  }
  console.log('ok  offline catalog, backup setup, recovery, schedule, explicit major review');
};
