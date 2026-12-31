const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function composeLink(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page),
    coverage = await startCoverage(page, 'compose-link');
  const by = (s) => page.locator(s);
  const act = (a) => by('[data-action="' + a + '"]:visible').first();
  const submit = (a) => by('[data-form="' + a + '"] [type=submit]');
  const next = (hash) => page.goto(origin + '/#' + hash);
  const base = origin + '/api/v1/',
    node = base + 'nodes/local/';
  const project = 'shop',
    engine = 'a'.repeat(64),
    token = 'f'.repeat(64);
  const synthetic = 'secret-check-must-never-be-shown';
  const items = ['api', 'api', 'done'].map((role, i) => ({
    name: role + '-' + (i + 1),
    id: 'docker:' + role + '-' + (i + 1),
    kind: 'docker',
    running: i !== 2,
    state: i === 2 ? 'exited' : 'running',
    stack: project,
    description: 'local/example:1',
    docker: { id: String(i + 1).repeat(64), engine, service: role, health: 'none', ports: [] },
    manage: false,
    monitor: false,
  }));
  const ids = items.map((v) => v.docker.id);
  const source = {
    directory: '/srv/arivo/sources/shop',
    files: ['base.yaml', 'override.yml'],
    environment: ['defaults.env', 'prod.env'],
    commit: '',
    profiles: [],
  };
  const members = items.map((v) => ({
    id: v.docker.id,
    name: v.name,
    service: v.docker.service,
    state: v.state,
    image: v.description,
    image_id: 'sha256:' + token,
    ports: [],
    networks: ['shop_default'],
    mounts: ['volume shop_files → /data rw'],
    command: 'параметры скрыты',
  }));
  members[0].ports = ['внутри 443/tcp'];
  members[0].command = 'npm start … (часть аргументов скрыта)';
  members[0].display = {
    parts: {
      command: [{ key: 'server.launch.partial', args: { command: 'npm start …' } }],
      ports: [{ key: 'server.compose.internal', args: { port: '443/tcp' } }],
    },
  };
  const report = {
    members,
    source,
    service_files: { api: ['side.env'] },
    variables: { api: ['API_KEY'] },
    raw: synthetic,
  };
  let link,
    mode = 'delayed',
    release,
    rights = true,
    snapshotReady = false,
    broker = true,
    direct = 0;
  const calls = [],
    writes = [],
    unexpected = [];
  const observed = new Promise((resolve) => {
    release = resolve;
  });
  let waiting;
  const entered = new Promise((resolve) => {
    waiting = resolve;
  });
  await page.route(base + 'auth/status', (r) =>
    r.fulfill({
      json: {
        registered: true,
        password: true,
        handoff: true,
        session: { owner: 'qa', language: 'ru' },
        server_tools: true,
        access_version: 8,
      },
    }),
  );
  await page.route(base + 'panel/inbox', (r) =>
    r.fulfill({ json: { items: [], unread: 0, decisions: 0 } }),
  );
  await page.route(base + 'panel/nodes', (r) =>
    r.fulfill({
      json: [
        {
          id: 'local',
          name: 'Lab',
          local: true,
          version: '0.19.0-rc.1',
          broker,
          online: true,
          control: true,
          snapshot: {
            host: { name: 'Lab', total: 1024 ** 3, cores: 2 },
            ts: Math.floor(Date.now() / 1000),
            privileges: snapshotReady ? { enabled: rights ? ['compose-link'] : [] } : undefined,
          },
        },
        {
          id: 'watch',
          name: 'Observer',
          control: false,
          online: true,
          snapshot: {
            host: { name: 'Observer', total: 1024 ** 3, cores: 2 },
            ts: Math.floor(Date.now() / 1000),
          },
        },
        {
          id: 'edge',
          name: 'Earlier',
          control: true,
          version: '0.18.1-rc.2',
          online: true,
          snapshot: {
            host: { name: 'Earlier', total: 1024 ** 3, cores: 2 },
            privileges: { enabled: ['services'] },
            ts: Math.floor(Date.now() / 1000),
          },
        },
      ],
    }),
  );
  await page.route(/\/nodes\/(local|edge|watch)\/services$/, (r) =>
    r.fulfill({
      json: {
        version: 1,
        docker_guard: true,
        warning: '',
        control: true,
        items,
        sources: { docker: { at: 1700000000, complete: true, available: true } },
      },
    }),
  );
  await page.route(node + 'server-permissions', (r) => {
    direct++;
    return r.fulfill({ json: { enabled: rights ? ['compose-link'] : [] } });
  });
  await page.route(node + 'projects', (r) => r.fulfill({ json: [] }));
  await page.route(node + 'compose-*', async (r) => {
    const op = r.request().url().split('/').pop(),
      body = r.request().postDataJSON();
    calls.push(op);
    const send = (json) => r.fulfill({ json });
    if (op === 'compose-links' && mode === 'no-status') return r.abort('failed');
    if (op === 'compose-links') return send({ links: link ? [link] : [] });
    assert.equal(body.project, project);
    if (op === 'compose-review' || op === 'compose-plan') {
      if (mode === 'plan-lost' && op === 'compose-plan') return r.abort('failed');
      if (mode === 'delayed') {
        waiting();
        await observed;
      }
      if (link) assert.equal(body.version, link.version);
      const issues =
        mode === 'volume'
          ? [{ service: 'api', field: 'volumes', current: 'shop_files', proposed: 'shop_empty' }]
          : mode === 'changed'
            ? [{ field: 'drift', current: 'unknown', proposed: 'unknown' }]
            : [];
      const plan =
        op === 'compose-plan'
          ? {
              current: !issues.length,
              draft: link.draft,
              affected: ids.slice(0, 2),
              can_apply: false,
            }
          : null;
      return send({
        project,
        engine,
        version: link?.version || 'zero',
        linked: !!link,
        ready: !issues.length,
        review: { ...report, issues },
        token,
        plan,
      });
    }
    writes.push(op);
    if (op === 'compose-link') {
      assert.deepEqual(body.selection.ids, ids);
      assert.equal(body.token, token);
      assert.equal(body.confirm, true);
      assert.deepEqual(body.selection.source.files, source.files);
      assert.deepEqual(body.selection.source.environment, source.environment);
      assert.equal(body.selection.source.replicas.api, 2);
      link = {
        project,
        engine,
        version: 'first',
        ids,
        created: 1700000000,
        source,
        operation: body.request_id,
      };
      // The node committed the record, then the response disappeared.
      return r.abort('failed');
    }
    assert.equal(body.version, link.version);
    if (op === 'compose-draft') {
      assert.equal(body.token, token);
      link = { ...link, version: 'next', draft: body.draft, operation: body.request_id };
      return send({ project, version: link.version, linked: true });
    }
    assert.equal(op, 'compose-unlink');
    assert.equal(body.confirm, true);
    if (mode === 'no-status') return r.abort('failed');
    link = null;
    return r.abort('failed');
  });
  page.on('request', (r) => {
    if (/\/nodes\/(edge|watch)\/compose-/.test(r.url())) unexpected.push('cross-node read');
    if (
      /\/(service-control|service-config|save-rule|deploy|lifecycle|bind-domains|backup-create|remove-instance)$/.test(
        r.url(),
      )
    )
      unexpected.push(r.url().split('/').pop());
  });
  const fits = async () =>
    assert(
      await page.evaluate(() =>
        [document.documentElement, document.querySelector('dialog[open]')].every(
          (e) => !e || e.scrollWidth <= e.clientWidth + 1,
        ),
      ),
    );
  await page.route(base + 'auth/language', (r) => r.fulfill({ json: r.request().postDataJSON() }));
  const dialog = by('dialog[open]');
  const changeLanguage = async (tag) => {
    const selector = dialog.locator('[data-action=dialog-language]');
    await selector.click();
    await dialog.locator('[data-action=choose-language][data-id=' + tag + ']').click();
    await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
    await selector.click();
    assert.equal(
      await page.evaluate(async () => (await import('/language.js')).languageDiagnostics().missing),
      0,
    );
    await fits();
  };
  const group = by('.dockerGroup');
  const open = async () => {
    await group.waitFor();
    if (!(await group.evaluate((v) => v.open)))
      await group.locator('summary').first().press('Enter');
  };
  try {
    await next('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await next('services/docker/groups');
    await open();
    assert(direct > 0);
    snapshotReady = true;
    assert(!calls.includes('compose-review'));
    await act('compose-inspect').press('Enter');
    await submit('compose-source').click();
    await entered;
    const changeNode = async (id) => {
      await by('.nodeSelect').selectOption(id, { force: true });
      await by('dialog[open]').waitFor({ state: 'detached' });
      await by('#view[aria-busy]').waitFor({ state: 'detached' });
      await next('services/docker/groups');
      await open();
    };
    await changeNode('watch');
    release();
    assert(await act('compose-inspect').isDisabled());
    assert.match(await group.innerText(), /режиме наблюдения/);
    await changeNode('edge');
    assert(await act('compose-inspect').isDisabled());
    assert.match(await group.innerText(), /Обновите агент/);
    await changeNode('local');
    assert.equal(await dialog.count(), 0);
    assert.deepEqual(writes, []);
    mode = 'volume';
    await act('compose-inspect').click();
    await submit('compose-source').press('Enter');
    await dialog.getByText(/Новый том/).waitFor();
    assert(!(await by('[data-action=compose-accept]').count()));
    assert.match(await dialog.innerText(), /shop_empty/);
    await page.setViewportSize({ width: 360, height: 800 });
    await fits();
    await captureScreen(page, 'compose-volume-mismatch');
    await act('compose-choose').tap();
    assert.equal(await dialog.locator('[name=files]').inputValue(), source.files.join('\n'));
    assert.equal(
      await dialog.locator('[name=environment]').inputValue(),
      source.environment.join('\n'),
    );
    for (const [k, v] of Object.entries({
      directory: source.directory,
      files: source.files.join('\n'),
      environment: source.environment.join('\n'),
      replicas: 'api=2',
    }))
      await dialog.locator('[name=' + k + ']').fill(v);
    await page.setViewportSize({ width: 800, height: 360 });
    assert.equal(await dialog.locator('[name=files]').inputValue(), source.files.join('\n'));
    const draft = by('dialog [data-form=compose-source]');
    const before = await draft.evaluate((f) => Array.from(new FormData(f)));
    const checked = calls.filter((name) => name === 'compose-review').length;
    await changeLanguage('en');
    assert.deepEqual(await draft.evaluate((f) => Array.from(new FormData(f))), before);
    assert.equal(calls.filter((name) => name === 'compose-review').length, checked);
    mode = 'ok';
    await submit('compose-source').tap();
    await act('compose-accept').waitFor();
    const original = await act('compose-accept').elementHandle();
    const first = dialog.locator('details').filter({ hasText: 'api-1' }).last();
    await first.locator('summary').first().press('Enter');
    for (const [tag, caption, button] of [
      ['en', 'Containers match', 'Link without restarting'],
      ['de', 'Container stimmen überein', 'Ohne Neustart verknüpfen'],
      ['ru', 'Состав совпадает', 'Связать без перезапуска'],
    ]) {
      await changeLanguage(tag);
      assert.equal(await original.innerText(), button);
      assert(
        (await first.innerText()).includes(
          { en: 'internal 443/tcp', de: 'intern 443/tcp', ru: 'внутри 443/tcp' }[tag],
        ),
      );
      assert(
        (await first.innerText()).includes(
          {
            en: 'some arguments hidden',
            de: 'einige Argumente ausgeblendet',
            ru: 'часть аргументов скрыта',
          }[tag],
        ),
      );
      await act('compose-copy').tap();
      const summary = await by('html').getAttribute('data-copy-field');
      assert.ok(summary.includes(caption));
      assert.match(summary, /shop/);
      assert.doesNotMatch(summary, /API_KEY|example:1|base\.yaml|secret-check/);
      assert.deepEqual(writes, []);
      assert.equal(calls.filter((name) => name === 'compose-review').length, checked + 1);
    }
    assert(!(await page.content()).includes(synthetic));
    await fits();
    await act('compose-accept').evaluate((el) => {
      el.click();
      el.click();
    });
    await by('[data-linked-card]').waitFor();
    assert.match(await by('#view').innerText(), /Связан, запуск внешний/);
    assert.deepEqual(writes, ['compose-link']);
    await page.setViewportSize({ width: 360, height: 800 });
    await fits();
    await captureScreen(page, 'linked-project');
    await act('compose-list').tap();
    await by('[data-linked-project]').waitFor();
    assert.equal(await by('[data-linked-project]').count(), 1);
    await act('compose-card').tap();
    await act('compose-recheck').tap();
    await dialog.locator('[name=image]').fill('local/example:2');
    await submit('compose-draft').tap();
    mode = 'plan-lost';
    await act('compose-first-plan').tap();
    await act('compose-again').waitFor();
    mode = 'ok';
    await act('compose-again').tap();
    await dialog.getByText(/Замена контейнеров/).waitFor();
    assert.equal(calls.filter((op) => op === 'compose-plan').length, 2);
    assert.match(await dialog.innerText(), /local\/example:2/);
    assert(!(await dialog.locator('[data-action=compose-accept]').count()));
    await fits();
    await captureScreen(page, 'linked-plan');
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await changeLanguage('de');
    assert.match(await dialog.innerText(), /Ausfallzeiten/);
    const cancel = dialog.locator('[data-compose-screen] [data-action=close]');
    await cancel.focus();
    await cancel.scrollIntoViewIfNeeded();
    assert(
      await cancel.evaluate((el) => {
        const r = el.getBoundingClientRect();
        return (
          el === document.activeElement &&
          el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2))
        );
      }),
    );
    assert.equal(await dialog.locator('[data-action=compose-accept]').count(), 0);
    assert.deepEqual(writes, ['compose-link', 'compose-draft']);
    await captureScreen(page, 'linked-plan-de-320');
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 360, height: 800 });
    await changeLanguage('ru');
    await page.keyboard.press('Escape');
    assert(link);
    mode = 'changed';
    await act('compose-first-plan').tap();
    await dialog
      .getByText(/План недействителен/)
      .first()
      .waitFor();
    assert.equal(await dialog.locator('form').count(), 0);
    await page.keyboard.press('Escape');
    await act('compose-groups').tap();
    await open();
    await act('compose-card').tap();
    assert.equal(new URL(page.url()).hash, '#compose-link/shop');
    await act('compose-unlink').tap();
    await page.keyboard.press('Escape');
    assert(link);
    mode = 'no-status';
    await act('compose-unlink').tap();
    await act('compose-detach').tap();
    await dialog.getByText(/Изменение не подтверждено/).waitFor();
    assert(link);
    assert.deepEqual(writes, ['compose-link', 'compose-draft', 'compose-unlink']);
    await page.keyboard.press('Escape');
    mode = 'ok';
    await act('compose-unlink').tap();
    await act('compose-detach').tap();
    await by('[data-linked-card]').waitFor({ state: 'detached' });
    assert.equal(link, null);
    assert.deepEqual(writes, ['compose-link', 'compose-draft', 'compose-unlink', 'compose-unlink']);
    assert.deepEqual(unexpected, []);
    const readCount = direct;
    rights = false;
    await next('services/docker/groups');
    await coverage(true);
    await page.reload();
    await open();
    assert(await act('compose-inspect').isDisabled());
    assert.match(await group.innerText(), /--enable compose-link/);
    assert.equal(direct, readCount);
    broker = false;
    snapshotReady = false;
    await coverage(true);
    await page.reload();
    await open();
    assert(await act('compose-inspect').isDisabled());
    assert.match(await group.innerText(), /Исполнитель команд.*отключён/);
    assert.equal(direct, readCount);
    api.check();
    await coverage();
    console.log(
      'ok  external Compose conflict, ordered sources, lost receipts, reversible link and cancelled draft',
    );
  } finally {
    release();
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('compose_link');
