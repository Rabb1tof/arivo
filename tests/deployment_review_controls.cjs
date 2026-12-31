// Isolated UI contract. All requests are intercepted by the panel fixture.
const assert = require('node:assert/strict');
const path = require('node:path');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseInDialog = require('./dialog_language.cjs');

module.exports = async function deploymentReview(browser) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'deployment-review-controls');
  const app = (project, template, domains) => ({
    id: project + ':prod',
    project,
    instance: 'prod',
    template,
    method: 'compose',
    version: 'release-a',
    repo: template ? '' : 'https://code.example.test/team/site.git',
    branch: 'main',
    source: 'compose.yaml',
    service: 'web',
    directory: '',
    port: 8080,
    domains,
    variables: [],
    paths: [],
    runtime: {
      running: true,
      targets: ['docker:front'],
      primary: 'docker:front',
      endpoint: '127.0.0.1:8080',
      changed: 100,
    },
  });
  const projects = [
    app('vault', 'vaultwarden', ['vault.example.test', 'alias.example.test']),
    app('local', 'adminer', []),
    app('dns', 'adguard-home', []),
    app('network', 'headscale', ['vpn.example.test']),
    app('site', '', ['app.example.test']),
  ];
  const edited = projects.find((p) => p.id === 'site:prod');
  edited.config_version = '1'.repeat(64);
  edited.runtime.release = '9'.repeat(32);
  const by = (s) => page.locator(s);
  const click = async (name) =>
    by('[data-action="' + name + '"]')
      .first()
      .click();
  const submit = async () => by('dialog [type=submit]').click();
  const aliases = (kind) =>
    by('dialog [name="' + kind + '"] option').evaluateAll((opts) => opts.map((x) => x.value));
  const saved = () => api.commands('panel/domain-catalog').filter((q) => q.action === 'add');
  const shot = async (name) => {
    if (process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, name + '.png') });
  };
  page.setDefaultTimeout(7500);
  try {
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
    await page.route(origin + '/api/v1/nodes/local/projects', (r) => r.fulfill({ json: projects }));
    await page.route(origin + '/api/v1/nodes/local/project-version', (r) =>
      r.fulfill({
        json: {
          kind: 'settings',
          available: false,
          deployment_display: {
            'Тома · web': {
              parts: {
                name: [
                  { key: 'server.launch.volumes', args: {} },
                  { key: 'server.value.literal', args: { value: ' · web' } },
                ],
              },
            },
          },
          deployment_review: {
            'Тома · web': 'data:/data → fresh:/data',
            'Запуск · web': 'npm start → npm run serve',
          },
        },
      }),
    );
    await page.goto(origin + '/#settings');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await require('./navigate.cjs')(page, 'domains');
    const headscale = by('[data-host="vpn.example.test"]');
    await headscale.waitFor();
    assert.equal(
      await headscale.locator('[data-action=unlink],[data-action=edit-domain]').count(),
      0,
    );
    assert.ok(await headscale.locator('[data-action=redeploy]').isVisible());
    await click('add-domains');
    const available = await aliases('target');
    assert.ok(available.includes('vault:prod') && available.includes('site:prod'));
    assert.ok(
      !available.includes('local:prod') &&
        !available.includes('dns:prod') &&
        !available.includes('network:prod'),
    );
    await by('dialog [name=names]').fill('later.example.test');
    await by('dialog [name=target]').selectOption('vault:prod');
    projects[0].template = 'headscale';
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'изменились' }).waitFor();
    assert.equal(saved().length, 0);
    assert.equal(api.commands('bind-domains').length, 0);
    projects[0].template = 'vaultwarden';
    await page.keyboard.press('Escape');
    await click('bind');
    assert.deepEqual(await aliases('id'), ['vault:prod', 'site:prod']);
    await by('dialog [name=id]').selectOption('vault:prod');
    assert.ok(await by('dialog [name=host]').evaluate((el) => el.readOnly));
    assert.equal(await by('dialog [data-action=primary-name]').count(), 0);
    await by('dialog [name=alias]').first().fill('new.example.test');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(api.commands('bind-domains')[0].domains, [
      'vault.example.test',
      'new.example.test',
    ]);
    console.log(
      'ok  domains exclude private and single-host apps, guard the catalog before save and allow a valid alias',
    );

    await page.goto(origin + '/#project/site%3Aprod');
    await by('[data-action=update-git]').waitFor();
    for (const action of ['check-project', 'update-git']) {
      if (action === 'update-git') await page.setViewportSize({ width: 360, height: 800 });
      await click(action);
      await by('#version-review').filter({ hasText: 'fresh:/data' }).waitFor();
      assert.match(await by('#version-review').innerText(), /npm run serve/);
      if (action === 'check-project') {
        for (const [tag, label] of [
          ['de', 'Volumes · web'],
          ['en', 'Volumes · web'],
          ['ru', 'Тома · web'],
        ]) {
          await chooseInDialog(page, tag);
          const value = await by('#version-review').innerText();
          assert(value.includes(label));
          assert(value.includes('data:/data → fresh:/data'));
          assert.equal(await by('#version-review [data-action=apply-version]').count(), 0);
        }
      }
      assert.equal(await by('#version-review [data-action=apply-version]').count(), 0);
      assert.equal(api.commands('deploy').length, 0);
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      await shot('review-settings-' + action);
      if (action === 'check-project') await page.keyboard.press('Escape');
    }
    await click('review-settings');
    await by('#deploy-form [name=project]').waitFor();
    assert.equal(await by('#deploy-form [name=project]').inputValue(), 'site');
    assert.equal(api.commands('deploy').length, 0);
    api.check();
    console.log(
      'ok  both quick update paths show changed commands and volumes before opening the launch editor',
    );
    await page.setViewportSize({ width: 1280, height: 900 });
    const checkedImage = 'a'.repeat(64),
      checkedBuild = 'b'.repeat(64);
    let stamp = 'e'.repeat(64);
    await page.route(origin + '/api/v1/nodes/local/preview', (r) =>
      r.fulfill({
        json: {
          changes: [
            {
              service: 'web',
              removed_ports: ['параметры скрыты', '127.0.0.1:8080:80'],
              hidden_ports: [0],
            },
          ],
          service: 'web',
          services: ['web'],
          hash: checkedImage,
          build_review: stamp,
          revision: 'd'.repeat(40),
          deployment_review: { 'Сборка · web': 'Dockerfile · RUN npm ci' },
          deployment_display: {
            'Сборка · web': {
              parts: {
                name: [
                  { key: 'server.launch.build', args: {} },
                  { key: 'server.value.literal', args: { value: ' · web' } },
                ],
              },
            },
          },
        },
      }),
    );
    const editor = by('#deploy-form');
    await editor.locator('[data-action=preview]').click();
    await by('#map-preview').filter({ hasText: 'RUN npm ci' }).waitFor();
    assert.equal(await editor.getAttribute('data-build-review'), stamp);
    const change = require('./draft_language.cjs');
    for (const [tag, title] of [
      ['de', 'Build'],
      ['en', 'Build'],
      ['ru', 'Сборка'],
    ]) {
      await change(page, tag);
      const current = await by('#map-preview').innerText();
      assert(current.includes(title + ' · web'));
      assert(current.includes('127.0.0.1:8080:80'));
      assert(
        current.includes(
          { en: 'settings hidden', de: 'Einstellungen ausgeblendet', ru: 'параметры скрыты' }[tag],
        ),
      );
      assert.equal(await editor.getAttribute('data-build-review'), stamp);
      assert.equal(await editor.getAttribute('data-hash'), checkedImage);
      assert.equal(api.commands('deploy').length, 0);
    }
    await editor.locator('[name=version]').fill('changed-settings');
    assert.equal(await editor.getAttribute('data-build-review'), null);
    stamp = checkedBuild;
    const deployUrl = origin + '/api/v1/nodes/local/deploy';
    let submitted;
    await page.route(
      deployUrl,
      (r) => {
        submitted = r.request().postDataJSON();
        return r.fulfill({
          json: {
            id: 'site:prod',
            version: 'release-b',
            publish: 0,
            domains: [],
            runtime: { running: true },
          },
        });
      },
      { times: 1 },
    );
    await editor.locator('button[type=submit]').click();
    await editor.locator('button[type=submit]').filter({ hasText: 'Подтвердить запуск' }).waitFor();
    assert.equal(submitted, undefined);
    // A second tab removes the publication without deploying another release.
    edited.domains = [];
    edited.config_version = '2'.repeat(64);
    await editor.locator('button[type=submit]').click();
    await editor
      .locator('[role=alert]')
      .filter({ hasText: 'Настройки инстанса изменились' })
      .waitFor();
    assert.equal(submitted, undefined);
    assert.equal(await editor.locator('[name=version]').inputValue(), 'changed-settings');
    assert.equal(await editor.getAttribute('data-build-review'), null);
    await page.goto(origin + '/#project/site%3Aprod');
    await click('redeploy');
    await editor.locator('[name=version]').fill('changed-settings');
    await editor.locator('button[type=submit]').click();
    await editor.locator('button[type=submit]').filter({ hasText: 'Подтвердить запуск' }).click();
    await by('[data-action=update-git]').waitFor();
    assert.equal(submitted.expected_config, edited.config_version);
    assert.deepEqual(submitted.config.domains, []);
    assert.equal(submitted.reviewed_builds, checkedBuild);
    console.log('ok  a stale Compose draft cannot republish a detached domain on the same release');
    assert.equal(submitted.preview, checkedImage);
    assert.equal(submitted.reviewed_revision, 'd'.repeat(40));
    console.log(
      'ok  a draft change invalidates the build approval and deploy submits only the reviewed inputs',
    );
    const reconciles = [];
    await page.route(origin + '/api/v1/nodes/local/lifecycle', async (route) => {
      const request = route.request().postDataJSON();
      reconciles.push(request);
      edited.runtime.running = false;
      delete edited.runtime.unknown;
      delete edited.runtime.publication_pending;
      delete edited.runtime.recovery;
      await route.fulfill({ json: edited });
    });
    for (const [width, reason, description] of [
      [360, 'start', 'Первый запуск прерван'],
      [360, 'replace', 'Смена релиза прервана'],
      [1280, 'replace', 'Смена релиза прервана'],
      [1280, 'stop', 'Публикация снята, остановка не подтверждена'],
    ]) {
      await page.setViewportSize({ width, height: 800 });
      edited.domains = ['app.example.test'];
      Object.assign(edited.runtime, {
        publication_pending: true,
        running: true,
        recovery: reason,
        unknown: reason === 'start' || reason === 'replace',
      });
      const count = reconciles.length;
      const dismiss = by('#deploy-dock [data-action=dismiss-task]:visible').first();
      for (let i = 0; i < 10 && (await dismiss.isVisible()); i++) await dismiss.click();
      await page.goto(origin + '/#projects');
      await by('#view').filter({ hasText: 'Запущено 4 из 5' }).waitFor();
      await page.goto(origin + '/#project/site%3Aprod');
      await by('#view [role=status]').filter({ hasText: description }).waitFor();
      assert.equal(await by('#view [data-action=stop]').count(), 1);
      assert.equal(await by('#view [data-action=transfer]').count(), 0);
      if (reason === 'replace') {
        await by('#view').filter({ hasText: 'Версия не подтверждена' }).waitFor();
        assert.doesNotMatch(await by('#view').innerText(), /release-a/);
      }
      assert.equal(
        await by(
          '#view [data-action=start], #view [data-action=restart], #view .service-link, #view a[href="https://app.example.test"]',
        ).count(),
        0,
      );
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      await shot('reconcile-' + reason + '-' + width);
      await click('reconcile');
      await by('dialog')
        .filter({ hasText: 'Остановленный инстанс останется выключенным' })
        .waitFor();
      await page.keyboard.press('Escape');
      assert.equal(reconciles.length, count);
      await click('reconcile');
      await click('confirm');
      await by('#view [data-action=start]').waitFor();
      assert.equal(reconciles.length, count + 1);
      assert.equal(reconciles[count].action, 'reconcile');
      assert.equal(reconciles[count].id, edited.id);
      assert.match(reconciles[count].request_id, /^[a-f0-9-]{36}$/);
    }
    edited.domains = [];
    edited.runtime.running = true;
    console.log(
      'ok  interrupted start and stop are not live links, reconcile requires confirmation on phone and desktop',
    );
    const priorAgent = {
      ...edited,
      runtime: { ...edited.runtime, publication_pending: true },
      domains: ['app.example.test'],
    };
    delete priorAgent.config_version;
    await page.route(origin + '/api/v1/nodes/edge/projects', (r) =>
      r.fulfill({ json: [priorAgent] }),
    );
    await by('.nodeSelect').selectOption('edge', { force: true });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await page.goto(origin + '/#project/site%3Aprod');
    await by('#view [role=status]').filter({ hasText: 'обновите агент' }).waitFor();
    assert.equal(await by('#view [data-action=reconcile], #view .service-link').count(), 0);
    assert.equal(await by('#view [data-action=stop]').count(), 1);
    await by('.nodeSelect').selectOption('local', { force: true });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    console.log('ok  legacy agents retain Stop and explain the upgrade needed to reconcile');
    await require('./navigate.cjs')(page, 'services');
    const syncUrl = origin + '/api/v1/nodes/local/services';
    let resume;
    const delayed = new Promise((resolve) => (resume = resolve));
    let finished;
    const done = new Promise((resolve) => (finished = resolve));
    await page.route(syncUrl, async (route) => {
      if (!route.request().postDataJSON().refresh) return route.fallback();
      await delayed;
      try {
        await route.fulfill({ json: { version: 99, items: [], warning: '' } });
      } finally {
        finished();
      }
    });
    await Promise.all([
      page.waitForRequest((req) => req.url() === syncUrl && req.postDataJSON().refresh),
      click('sync-services'),
    ]);
    await require('./navigate.cjs')(page, 'projects');
    await by('[data-action=go][data-id=deploy]').first().click();
    const draft = by('#deploy-form [name=project]');
    await draft.fill('release-notes');
    const original = await draft.elementHandle();
    resume();
    await done;
    await page.evaluate(
      () =>
        new Promise((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );
    assert.ok(await original.evaluate((el) => el.isConnected && el.value === 'release-notes'));
    assert.equal(api.commands('deploy').length, 0);
    console.log('ok  a late service refresh cannot replace an unrelated deployment draft');

    for (const dismiss of (await by('#deploy-dock [data-action=dismiss-task]').all()).reverse()) {
      await dismiss.click();
    }
    const ruleUrl = origin + '/api/v1/nodes/local/git-rule';
    const saveUrl = origin + '/api/v1/nodes/local/save-rule';
    let hook = 'initial';
    await page.route(ruleUrl, (r) =>
      r.fulfill({
        json: {
          id: hook,
          rule: { mode: 'existing', watch: ['prod'], branches: [], max: 0, pattern: '' },
        },
      }),
    );
    let respond;
    const waiting = new Promise((resolve) => (respond = resolve));
    await page.route(
      saveUrl,
      async (r) => {
        assert(r.request().postDataJSON().rotate);
        const value = await waiting;
        hook = value.id;
        return r.fulfill({ json: value });
      },
      { times: 1 },
    );
    const git = origin + '/#branches/site%3Aprod';
    await page.goto(git);
    const form = by('[data-form=rule]');
    await form.locator('[name=rotate]').check();
    await Promise.all([page.waitForRequest(saveUrl), form.locator('[type=submit]').click()]);
    await by('.nodeSelect').selectOption('edge', { force: true });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await click('account');
    await by('#modal [data-action=sign-out]').first().waitFor();
    respond({ id: 'updated-local', secret: 'synthetic-late-credential' });
    await by('#toast').filter({ hasText: 'Правило Git сохранено' }).waitFor();
    assert.ok(await by('#modal [data-action=sign-out]').first().isVisible());
    assert.doesNotMatch(
      await page.content(),
      /synthetic-late-credential|hooks\/edge\/updated-local/,
    );
    await page.keyboard.press('Escape');
    await by('.nodeSelect').selectOption('local', { force: true });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await page.goto(git);
    await form
      .locator('[data-rule-result]')
      .filter({ hasText: 'Выпустить новый секрет' })
      .waitFor();
    assert.match(await form.locator('code').innerText(), /hooks\/local\/updated-local/);
    await page.route(
      saveUrl,
      (r) => r.fulfill({ json: { id: 'another-local', secret: 'synthetic-current-credential' } }),
      { times: 1 },
    );
    await form.locator('[name=rotate]').check();
    await form.locator('[type=submit]').click();
    await by('dialog .domainExample code').nth(1).waitFor();
    for (const [tag, caption] of [
      ['de', 'nur einmal'],
      ['en', 'only once'],
      ['ru', 'один раз'],
    ]) {
      await chooseInDialog(page, tag);
      const hookInfo = by('dialog .domainExample');
      assert((await hookInfo.innerText()).includes(caption));
      assert(
        (await hookInfo.locator('code').nth(1).textContent()) === 'synthetic-current-credential',
      );
      assert(
        (await hookInfo.locator('code').first().textContent()).endsWith(
          '/hooks/local/another-local',
        ),
      );
    }
    assert.match(await by('dialog .domainExample').innerText(), /hooks\/local\/another-local/);
    await page.keyboard.press('Escape');
    await by('#modal:not([open]):empty').waitFor({ state: 'attached' });
    assert.doesNotMatch(await page.content(), /synthetic-(late|current)-credential/);
    assert.match(await form.locator('code').innerText(), /hooks\/local\/another-local/);
    console.log(
      'ok  late Git token stays hidden after a server switch and can be reissued on the original node',
    );
    api.check();
    const remaining = [
      {
        id: 'batch:prod',
        stage: 'Ресурсы сервиса',
        available: true,
        legacy: false,
        expected: 'first',
        delete_data: true,
      },
      {
        id: 'old:test',
        stage: 'Старая запись',
        available: false,
        legacy: true,
        expected: 'second',
        delete_data: false,
      },
    ];
    const completion = [];
    await page.route(origin + '/api/v1/panel/removal-pending', (r) =>
      r.fulfill({ json: { items: remaining } }),
    );
    await page.route(origin + '/api/v1/panel/finish-removal', (r) => {
      completion.push(r.request().postDataJSON());
      remaining.shift();
      return r.fulfill({ json: { ok: true, id: 'batch:prod' } });
    });
    await require('./navigate.cjs')(page, 'projects');
    await by('#pending-removals').filter({ hasText: 'batch:prod' }).waitFor();
    assert.equal(await by('#pending-removals [data-action=removal-review]').count(), 1);
    await page.setViewportSize({ width: 360, height: 800 });
    await click('removal-review');
    await by('[data-form=finish-removal]').filter({ hasText: 'безвозвратно' }).waitFor();
    await shot('review-pending-removal');
    await by('[name=confirmation]').fill('other:prod');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'точное имя' }).waitFor();
    assert.equal(completion.length, 0);
    await by('[name=confirmation]').fill('batch:prod');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('#pending-removals').filter({ hasText: 'batch:prod' }).waitFor({ state: 'detached' });
    assert.equal(completion.length, 1);
    const [{ request_id, ...answer }] = completion;
    assert.ok(request_id);
    assert.deepEqual(answer, {
      id: 'batch:prod',
      confirmation: 'batch:prod',
      delete_data: true,
      expected: 'first',
    });
    assert.ok(await by('#pending-removals').filter({ hasText: 'old:test' }).isVisible());
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    api.check();
    console.log(
      'ok  a detached instance requires fresh owner consent and old ambiguous receipts remain listed',
    );
    {
      const count = api.commands('bind-domains').length;
      const openSite = async () => {
        await page.goto(origin + '/#projects');
        await by('#view [data-action=go][data-id=deploy]').first().waitFor();
        await page.goto(origin + '/#project/site%3Aprod');
        await by('#view [data-action=publish-port]').waitFor();
      };
      Object.assign(edited, {
        publish: 18666,
        domains: ['app.example.test', 'www.example.test'],
        redirect_aliases: false,
        config_version: '3'.repeat(64),
      });
      await openSite();
      await click('publish-port');
      await by('dialog [name=publish]').fill('18667');
      edited.publish = 0;
      edited.config_version = '4'.repeat(64);
      await submit();
      await by('dialog [role=alert]').filter({ hasText: 'Адреса инстанса изменились' }).waitFor();
      assert.equal(await by('dialog [name=publish]').inputValue(), '18667');
      await page.keyboard.press('Escape');
      await openSite();
      await click('instance-domains');
      await by('dialog [name=host]').waitFor();
      edited.redirect_aliases = true;
      edited.config_version = '5'.repeat(64);
      await submit();
      await by('dialog [role=alert]')
        .filter({ hasText: 'Настройки инстанса изменились' })
        .waitFor();
      await page.keyboard.press('Escape');
      delete edited.config_version;
      await openSite();
      await click('instance-domains');
      await by('dialog [name=host]').waitFor();
      edited.redirect_aliases = false;
      await submit();
      await by('dialog [role=alert]')
        .filter({ hasText: 'Настройки инстанса изменились' })
        .waitFor();
      await page.keyboard.press('Escape');
      assert.equal(api.commands('bind-domains').length, count);
      edited.config_version = '6'.repeat(64);
      edited.publish = 18666;
      await openSite();
      await click('unpublish-port');
      await click('confirm');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      const sent = api.commands('bind-domains').at(-1);
      assert.equal(sent.expected_config, edited.config_version);
      assert.equal(sent.publish, 0);
      assert.equal(api.commands('bind-domains').length, count + 1);
      console.log(
        'ok  a stale port dialog or changed redirect policy never overwrites newer bindings, including on legacy agents',
      );
    }
    {
      const trial = {
        id: 'review-move',
        instance: edited.id,
        mode: 'move',
        method: 'compose',
        created: Math.floor(Date.now() / 1000),
        source: 'local',
        state: 'done',
        domains: ['app.example.test'],
        targets: [{ node: 'edge', name: 'Edge', state: 'done', message: 'Запуск проверен' }],
      };
      const stops = [];
      let checks = 0;
      await page.route(origin + '/api/v1/panel/placements', (r) => {
        const q = r.request().postDataJSON();
        return r.fulfill({
          json: q.review_stop
            ? {
                ...trial,
                stop_check: {
                  external: trial.domains,
                  ticket: 'owner-' + ++checks,
                  expires: trial.created + 180,
                },
              }
            : trial,
        });
      });
      await page.route(origin + '/api/v1/panel/placement-stop', (r) => {
        stops.push(r.request().postDataJSON());
        trial.state = 'stopped';
        return r.fulfill({ json: trial });
      });
      await page.goto(origin + '/#placement/' + trial.id);
      await click('stop-source');
      await by('dialog [name=confirm_external]').waitFor();
      assert.equal(await by('dialog [data-action=confirm]').isEnabled(), false);
      assert.match(await by('dialog').innerText(), /app\.example\.test/);
      assert.ok(await by('dialog').evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
      for (const [tag, action] of [
        ['de', 'Prüfen und stoppen'],
        ['en', 'Check and stop'],
        ['ru', 'Проверить и остановить'],
      ]) {
        await chooseInDialog(page, tag);
        assert.equal(await by('dialog [data-action=confirm]').innerText(), action);
        assert(await by('dialog [data-action=confirm]').isDisabled());
        assert(!(await by('dialog [name=confirm_external]').isChecked()));
        assert.equal(stops.length, 0);
        assert.equal(checks, 1);
        assert.match(await by('dialog').innerText(), /app\.example\.test/);
      }
      await shot('review-external-route-mobile');
      await page.keyboard.press('Escape');
      assert.equal(stops.length, 0);
      await page.setViewportSize({ width: 1280, height: 840 });
      await click('stop-source');
      await by('dialog [name=confirm_external]').check();
      await click('confirm');
      await by('#placement-state').filter({ hasText: 'Исходный инстанс остановлен' }).waitFor();
      assert.deepEqual(stops, [
        { id: trial.id, confirm_stop: true, confirm_external: true, external_ticket: 'owner-2' },
      ]);
      console.log(
        'ok  external proxy addresses require fresh owner confirmation before stopping the source',
      );
    }
    {
      const url = origin + '/api/v1/nodes/local/';
      const single = {
        ...app('rotation', '', []),
        repo: '',
        source: 'image:stable',
        branch: '',
        service: '',
        method: 'docker',
        config_version: 'a'.repeat(64),
        restart: '',
        log_rotation: { size_mib: 7, files: 4 },
      };
      const stack = {
        ...app('stack', '', []),
        runtime: { running: true, primary: 'docker:web', targets: ['docker:web', 'docker:helper'] },
      };
      const unit = {
        ...single,
        project: 'weather',
        id: 'weather:direct',
        instance: 'direct',
        method: 'systemd',
        runtime: {
          running: true,
          primary: 'systemd:weather.service',
          targets: ['systemd:weather.service'],
        },
      };
      await page.route(url + 'projects', (r) => r.fulfill({ json: [single, stack, unit] }));
      await page.route(url + 'services', (r) =>
        r.fulfill({
          json: {
            control: true,
            items: [
              {
                id: 'docker:external',
                name: 'external',
                kind: 'docker',
                state: 'running',
                running: true,
                manage: false,
              },
              {
                id: 'docker:arivo-0000000000001234-api-1',
                kind: 'docker',
                name: 'arivo-0000000000001234-api-1',
                stack: 'arivo-0000000000001234',
                managed_by: stack.id,
                state: 'running',
                running: true,
              },
            ],
            version: 200,
            warning: '',
          },
        }),
      );
      const reads = [],
        previews = [],
        deployments = [];
      await page.route(url + 'docker-logs', (r) => {
        const { id } = r.request().postDataJSON();
        reads.push(id);
        const info = {
          id,
          driver: 'json-file',
          files: 4,
          size_bytes: 7 * 1024 ** 2,
          instance: single.id,
          source: 'arivo',
        };
        if (id === 'docker:helper')
          Object.assign(info, { driver: 'local', instance: stack.id, source: 'compose' });
        if (id === 'docker:external')
          Object.assign(info, { driver: 'journald', instance: null, source: 'external' });
        return r.fulfill({ json: info });
      });
      await page.route(url + 'preview', (r) => {
        const args = r.request().postDataJSON();
        previews.push(args);
        return r.fulfill({
          json: {
            changes: [],
            deployment_review: { 'Ротация логов Docker': '7 МиБ × 4 → 12 МиБ × 2' },
          },
        });
      });
      await page.route(url + 'deploy', (r) => {
        deployments.push(r.request().postDataJSON());
        return r.fulfill({ json: single });
      });
      const slot = by('dialog [data-log-limits]');
      await page.setViewportSize({ width: 360, height: 800 });
      await page.goto(origin + '/#services/docker');
      const search = by('#service-query');
      await search.fill('stack:prod');
      const service = by('[data-service="docker:arivo-0000000000001234-api-1"]');
      await service.waitFor();
      assert.equal(await by('[data-service]').count(), 1);
      assert.match(await service.locator('.svcName b').innerText(), /stack:prod.*api-1/);
      assert.match(await service.innerText(), /arivo-0000000000001234-api-1/);
      await search.clear();
      await page.goto(origin + '/#project/weather%3Adirect');
      await by('#view:not([aria-busy]) .projectHeader').filter({ hasText: 'weather' }).waitFor();
      await click('system-log-storage');
      const native = by('dialog[open]');
      assert.match(await native.innerText(), /всех служб/);
      assert.match(await native.innerText(), /Папки приложений/);
      assert.equal(await native.locator('[data-action=go][data-id=cleanup]').count(), 1);
      assert.equal(await native.locator('form,[data-action=confirm]').count(), 0);
      assert(await native.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await page.keyboard.press('Escape');
      assert.deepEqual(reads, []);
      console.log(
        'ok  search linked containers by project and explain shared systemd retention before any action',
      );
      await page.goto(origin + '/#workload/docker%3Aexternal');
      await click('docker-storage');
      await slot.filter({ hasText: 'системный журнал' }).waitFor();
      assert.equal(await by('dialog [data-action=edit-log-rotation]').count(), 0);
      assert.equal(await slot.locator('[data-action=go][data-id=cleanup]').count(), 1);
      await page.keyboard.press('Escape');
      await page.setViewportSize({ width: 360, height: 800 });
      await page.goto(origin + '/#project/stack%3Aprod');
      await by('#view:not([aria-busy]) .projectHeader').filter({ hasText: 'stack' }).waitFor();
      await click('docker-storage');
      const picker = by('dialog [name=log-container]');
      await picker.waitFor({ state: 'attached' });
      await slot.filter({ hasText: 'json-file' }).waitFor();
      await picker.selectOption('docker:helper', { force: true });
      await slot.filter({ hasText: 'из Compose' }).waitFor();
      assert.match(await slot.innerText(), /local/);
      assert.ok(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await page.keyboard.press('Escape');
      await page.goto(origin + '/#project/rotation%3Aprod');
      await by('#view:not([aria-busy]) .projectHeader').filter({ hasText: 'rotation' }).waitFor();
      await click('docker-storage');
      await slot.filter({ hasText: 'json-file' }).waitFor();
      assert.match(await slot.innerText(), /28/);
      assert.match(await slot.innerText(), /rotation:prod/);
      await click('edit-log-rotation');
      const size = by('#deploy-form [name=log_size_mib]');
      const amount = by('#deploy-form [name=log_files]');
      await size.waitFor();
      assert.equal(await size.inputValue(), '7');
      assert.equal(await amount.inputValue(), '4');
      assert.equal(await by('#deploy-form [name=restart]').inputValue(), '');
      await size.fill('12');
      await amount.fill('2');
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      const deploy = by('#deploy-form [type=submit]');
      await deploy.click();
      await deploy.filter({ hasText: 'Подтвердить запуск' }).waitFor();
      assert.equal(deployments.length, 0);
      assert.deepEqual(previews.at(-1).config.log_rotation, { size_mib: 12, files: 2 });
      assert.equal(previews.at(-1).config.restart, '');
      assert.match(await by('#map-preview').innerText(), /Старые логи/);
      await page.setViewportSize({ width: 1280, height: 840 });
      await deploy.evaluate((button) => (button.textContent = 'Confirm deployment'));
      await amount.fill('3');
      assert.equal((await deploy.innerText()).trim(), 'Обновить инстанс');
      assert.equal(deployments.length, 0);
      await deploy.click();
      await deploy.filter({ hasText: 'Подтвердить запуск' }).waitFor();
      assert.equal(deployments.length, 0);
      await Promise.all([page.waitForRequest(url + 'deploy'), deploy.click()]);
      await by('#deploy-form').waitFor({ state: 'detached' });
      await by('#view:not([aria-busy]) .projectHeader').waitFor();
      assert.equal(deployments.length, 1);
      assert.deepEqual(deployments[0].config.log_rotation, { size_mib: 12, files: 3 });
      assert.equal(deployments[0].config.restart, '');
      await page.route(
        origin + '/api/v1/panel/nodes',
        (r) =>
          r.fulfill({
            json: [
              { id: 'local', name: 'Local', local: true, control: true, online: true },
              { id: 'edge', name: 'Edge', control: true, online: true, version: '0.18.0-rc.1' },
            ],
          }),
        { times: 2 },
      );
      await click('transfer');
      const transfer = by('[data-form=transfer]');
      await transfer.locator('[name=additional][value=edge]').check();
      const copy = transfer.locator('[name=copy_only]');
      await copy.waitFor();
      assert.equal(await copy.isChecked(), false);
      await copy.check();
      await transfer.locator('[name=data_ready]').check();
      const reviews = api.commands('panel/placement-review').length;
      const starts = api.commands('panel/placement-start').length;
      for (const tag of ['en', 'de', 'ru']) {
        await chooseInDialog(page, tag);
        assert(await transfer.locator('[name=additional][value=edge]').isChecked());
        assert(await copy.isChecked());
        assert(await transfer.locator('[name=data_ready]').isChecked());
        await page.setViewportSize({ width: 320, height: 680 });
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        assert(
          await page.evaluate(() =>
            [
              document.documentElement,
              document.querySelector('dialog[open]'),
              document.querySelector('dialog .placement-list'),
            ].every((e) => e.scrollWidth <= e.clientWidth + 1),
          ),
        );
        assert(
          await transfer
            .locator('[name=additional][value=edge]')
            .evaluate((el) => el.getBoundingClientRect().width >= 16),
        );
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await page.setViewportSize({ width: 1280, height: 840 });
        assert.equal(api.commands('panel/placement-review').length, reviews);
        assert.equal(api.commands('panel/placement-start').length, starts);
      }
      await transfer.locator('[type=submit]').click();
      await by('[data-form=start-placement]').filter({ hasText: 'Независимая копия' }).waitFor();
      assert.equal(api.commands('panel/placement-review').at(-1).mode, 'copy');
      await page.keyboard.press('Escape');
      single.ports = [{ host: 19053, target: 5053, protocol: 'udp', public: true }];
      single.port = 0;
      await click('transfer');
      await transfer.locator('[name=additional][value=edge]').check();
      await copy.waitFor();
      assert.equal(await copy.isChecked(), false);
      await page.keyboard.press('Escape');
      console.log(
        'ok  independent copies are available for private apps and workers with a public UDP port',
      );
      assert.deepEqual(reads, ['docker:external', 'docker:web', 'docker:helper', 'docker:front']);
      console.log(
        'ok  Docker and Compose retention displays actual settings and applies only a fresh reviewed deployment',
      );
    }
    {
      const commits = [],
        launches = [];
      const url = origin + '/api/v1/nodes/local/';
      await page.route(url + 'preview', (r) => {
        const revision =
          commits.length === 0 ? '' : commits.length === 1 ? 'a'.repeat(40) : 'b'.repeat(64);
        commits.push(revision);
        return r.fulfill({
          json: {
            revision,
            changes: [],
            service: 'Dockerfile',
            build_review: '7'.repeat(64),
            deployment_review: { Сборка: 'Dockerfile' },
          },
        });
      });
      await page.route(url + 'deploy', (r) => {
        launches.push(r.request().postDataJSON());
        return r.fulfill({
          json: {
            id: 'fresh:prod',
            version: 'fresh',
            publish: 0,
            domains: [],
            runtime: { running: true },
          },
        });
      });
      await page.goto(origin + '/#deploy');
      await by('[data-action=source-kind][data-id=git]').click();
      const f = by('#deploy-form');
      await f.locator('[name=project]').fill('fresh');
      await f.locator('[name=repo]').fill('https://code.example.test/team/worker.git');
      let detections = 0;
      await page.route(url + 'detect', (r) => {
        detections++;
        return r.fulfill({
          json: {
            files: ['compose.yaml', 'Dockerfile'],
            compose: {
              'compose.yaml': {
                services: { web: [8080] },
                required: { TOKEN: true },
                issue: 'Legacy description',
                labels: { issue: { key: 'server.compose.env_file', args: {} } },
              },
            },
          },
        });
      });
      await f.locator('[data-action=detect]').click();
      const detected = f.locator('[data-id="compose:compose.yaml"]');
      await detected.click();
      const draft = f.locator('[name="compose.TOKEN"]');
      await draft.fill('synthetic-private-draft');
      for (const [tag, caption] of [
        ['de', 'Diese Datei verwendet env_file'],
        ['en', 'This file uses env_file'],
        ['ru', 'Этот файл использует env_file'],
      ]) {
        await change(page, tag);
        assert((await detected.getAttribute('aria-label')).includes('compose.yaml · ' + caption));
        assert((await f.locator('#compose-error').textContent()).includes(caption));
        assert.equal(await draft.inputValue(), 'synthetic-private-draft');
        assert.equal(await draft.getAttribute('type'), 'password');
        assert.equal(detections, 1);
        assert.equal(commits.length, 0);
        assert.equal(launches.length, 0);
      }
      await f.locator('[data-id="docker:Dockerfile"]').click();
      await f.locator('[name=method]').selectOption('docker', { force: true });
      await f.locator('[name=source]').fill('Dockerfile');
      const launch = f.locator('[type=submit]');
      await launch.click();
      await f.locator('[role=alert]').filter({ hasText: 'не подтвердил коммит' }).waitFor();
      assert.equal(launches.length, 0);
      assert.equal(await f.getAttribute('data-preview'), null);
      await launch.click();
      const revision = by('#map-preview [data-reviewed-commit]');
      await revision.locator('summary').waitFor();
      await revision.locator('summary').click();
      assert.equal(await revision.locator('code').textContent(), commits[1]);
      await by('[data-action=editor-mode][data-id=pro]').click();
      await f.locator('[name=branch]').fill('stable');
      assert.equal(await revision.count(), 0);
      await launch.click();
      await revision.locator('summary').waitFor();
      assert.equal(launches.length, 0);
      await Promise.all([page.waitForRequest(url + 'deploy'), launch.click()]);
      await f.waitFor({ state: 'detached' });
      assert.equal(launches.length, 1);
      assert.equal(launches[0].placement_revision, 'b'.repeat(64));
      assert.equal(launches[0].manual_create, true);
      assert(!JSON.stringify(launches).includes('synthetic-private-draft'));
      assert.equal(launches[0].reviewed_builds, '7'.repeat(64));
      assert.equal(launches[0].reviewed_revision, undefined);
      console.log('ok  a new Git deployment shows and sends only the latest reviewed SHA');
    }
    await require('./private_git_languages.cjs')(page);
    {
      // The owner can inspect Docker retention on an observation-only
      // connection. Do not offer redeployment or server-wide cleanup.
      await page.route(origin + '/api/v1/panel/nodes', (r) =>
        r.fulfill({
          json: [
            { id: 'local', name: 'Local', local: true, control: true, online: true },
            {
              id: 'watch',
              name: 'Read only',
              control: false,
              online: true,
              version: '0.18.0-rc.2',
            },
          ],
        }),
      );
      await page.goto(origin + '/#services/docker');
      await by('#view:not([aria-busy]) #service-query').waitFor();
      await page.evaluate(() => window.dispatchEvent(new Event('signed-in')));
      await by('.nodeSelect option[value=watch]')
        .filter({ hasText: 'Read only' })
        .waitFor({ state: 'attached' });
      await by('.nodeSelect').selectOption('watch', { force: true });
      const prefix = origin + '/api/v1/nodes/watch/';
      for (const driver of ['json-file', 'journald']) {
        await page.route(
          prefix + 'docker-logs',
          (r) =>
            r.fulfill({
              json: {
                id: 'docker:weather',
                driver,
                source: 'arivo',
                instance: 'weather:prod',
                size_bytes: 7 * 1024 ** 2,
                files: 4,
              },
            }),
          { times: 1 },
        );
        await page.goto(origin + '/#workload/docker%3Aweather');
        await by('#view:not([aria-busy]) [data-action=docker-storage]').click();
        await by('dialog [data-log-limits]').filter({ hasText: driver }).waitFor();
        assert.equal(
          await by('dialog [data-action=edit-log-rotation],dialog [data-id=cleanup]').count(),
          0,
        );
        await page.keyboard.press('Escape');
      }
      console.log('ok  observer-mode owner reads container limits without being offered changes');
    }
    api.check();
    await hits();
  } finally {
    await page.close();
  }
};
