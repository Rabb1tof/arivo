// No external Git checkout, Docker daemon or bot provider. All write replies
// are deterministic, scoped to this page, and retained only within the test.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize(),
    mobile = { width: 360, height: 800 };
  const by = (s) => page.locator(s);
  const act = (name, id = '') =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const secret = 'new-value-only';
  const app = {
    id: 'shop:prod',
    version: '1.0',
    project: 'shop',
    instance: 'prod',
    method: 'compose',
    service: 'web',
    source: 'compose.yaml',
    inline_compose: true,
    port: 8080,
    domains: ['private.example.test'],
    ports: [],
    variables: ['TOKEN'],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: 1770000000 },
  };
  const config = {
    method: 'compose',
    project: 'shop-copy',
    instance: 'prod',
    repo: '',
    source: 'compose.yaml',
    port: 8080,
    service: 'web',
    memory: 128,
    cpu: 1,
    restart: 'on-failure',
    env: {},
    domains: [],
    publish: 0,
    bind: 0,
    compose_yaml:
      'services:\n  web:\n    image: app:local\n    environment:\n      TOKEN: ${TOKEN:?}\n    volumes: [store:/data]\nvolumes:\n  store: {}\n',
  };
  const recipe = {
    config,
    format: 'arivo.personal.v1',
    fields: { TOKEN: 'Токен' },
    services: ['web'],
    volumes: ['store'],
    registries: [],
    derived: [],
  };
  const field_labels = { TOKEN: { key: 'server.personal.token', args: {} } };
  const draft = { id: app.id, release: app.runtime.release, plan: 'checked', recipe, field_labels };
  const entry = {
    id: 'sample',
    name: 'Копия магазина',
    node: 'local',
    method: 'compose',
    git: false,
    fields: {},
    secrets: ['TOKEN'],
    volumes: 1,
    created: 1770000000,
    origin: app.id,
    plan: draft.plan,
    field_labels,
  };
  const apps = [app],
    writes = [],
    deploys = [];
  const toolChecks = [];
  let saved = false;
  const routes =
    /\/(?:nodes\/local\/(?:projects|package-requirements|personal-preview|detect|preview|deploy)|panel\/personal-[a-z-]+)$/;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop(),
      d = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'projects') return send(apps);
    if (op === 'package-requirements') {
      toolChecks.push(d);
      return send({
        manager: 'apt',
        tools: d.runtime
          ? [
              { kind: 'python', ready: true, required: true, providers: ['python3'] },
              ...(d.runtime === 'python-venv'
                ? [{ kind: 'venv', ready: true, required: true, providers: ['python3-venv'] }]
                : []),
            ]
          : [],
      });
    }
    if (op === 'personal-preview') {
      assert.deepEqual(d, { id: app.id, release: app.runtime.release });
      return send(draft);
    }
    if (op === 'personal-save') {
      assert.deepEqual(d, {
        node: 'local',
        id: app.id,
        release: app.runtime.release,
        name: entry.name,
        confirm: true,
        plan: draft.plan,
      });
      saved = true;
      writes.push(d);
      return send(entry);
    }
    if (op === 'personal-delete') {
      assert.deepEqual(d, { id: entry.id, confirm: true, plan: draft.plan });
      saved = false;
      writes.push(d);
      return send({ removed: true });
    }
    if (op === 'personal-templates') return send({ items: saved ? [entry] : [] });
    if (op === 'personal-template') return send({ ...entry, recipe });
    if (op === 'preview' && d.config.repo)
      return send({ changes: [], revision: '2'.repeat(40), service: d.config.source });
    if (op === 'preview')
      return send({
        hash: 'previewed',
        services: ['web'],
        changes: [],
        service: 'web',
        port: 8080,
        compose: {
          services: { web: [8080] },
          primary: 'web',
          required: { TOKEN: true },
          inputs: ['TOKEN'],
        },
        missing: [],
      });
    if (op === 'detect')
      return send({
        files: ['requirements.txt'],
        commit: '2'.repeat(40),
        profiles: [
          {
            id: 'python-bot',
            label: 'Бот Telegram или Discord · Python',
            reason: 'bot.py',
            build: 'python3 -m venv .venv',
            start: 'exec python3 bot.py',
            mode: 'bot',
            port: 0,
          },
          {
            id: 'python-worker',
            label: 'Фоновый обработчик · Python',
            reason: 'worker.py',
            build: '',
            start: 'exec python3 worker.py',
            mode: 'worker',
            port: 0,
          },
          {
            id: 'fastapi',
            label: 'Python · FastAPI',
            reason: 'main.py',
            build: '',
            start: 'exec python3 -m uvicorn main:app',
            mode: 'web',
            port: 8080,
          },
        ],
      });
    if (op === 'deploy') {
      deploys.push(d);
      const { env, compose_yaml, ...cfg } = d.config;
      const next = {
        ...app,
        ...cfg,
        id: cfg.project + ':' + cfg.instance,
        variables: Object.keys(env),
        inline_compose: !!compose_yaml,
        runtime: { ...app.runtime, release: 'f'.repeat(32) },
      };
      apps.push(next);
      return send(next);
    }
    return r.abort();
  });
  try {
    await nav('projects');
    await act('project', app.id).click();
    await act('personal-preview').click();
    await by('dialog [name=name]').fill(entry.name);
    assert.equal(writes.length, 0);
    for (const [tag, caption] of [
      ['de', 'Vorlage speichern'],
      ['en', 'Save template'],
      ['ru', 'Сохранить шаблон'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert.equal(await by('[data-form=personal-save] [name=name]').inputValue(), entry.name);
      assert.equal(await by('[data-form=personal-save] [type=submit]').innerText(), caption);
      const label = tag === 'ru' ? 'Токен' : 'Token';
      assert(await by('dialog').getByText(label, { exact: true }).isVisible());
      assert.equal(recipe.fields.TOKEN, 'Токен');
      assert.equal(writes.length, 0);
      assert(!(await by('dialog').innerText()).includes(secret));
    }
    assert.equal(
      await by('dialog')
        .getByText(/private\.example/)
        .count(),
      0,
    );
    await by('dialog').getByText('Токен').waitFor();
    await shot('personal-preview');
    await submit('personal-save');
    await act('personal-templates').click();
    await act('personal-detail').waitFor();
    assert.equal(writes.length, 1);
    await page.setViewportSize(mobile);
    await assertNoOverflow(page);
    await shot('personal-catalog-mobile');
    await act('personal-new').click();
    const value = by('#deploy-form [name="personal.TOKEN"]');
    await value.waitFor();
    assert.equal(await value.inputValue(), '');
    assert.equal(await value.getAttribute('type'), 'password');
    assert.equal(await by('#deploy-form [name=project]').inputValue(), 'shop-copy');
    assert.equal(await by('#deploy-form [name=domains]').inputValue(), '');
    assert.equal(await by('#deploy-form [name=memory]').inputValue(), '128');
    assert.equal(await by('#deploy-form [name=yaml]').inputValue(), config.compose_yaml);
    await assertNoOverflow(page);
    await shot('personal-new-mobile');
    await submit('deploy');
    assert.equal(deploys.length, 0);
    await value.fill(secret);
    await submit('deploy');
    await by('#map-preview')
      .getByText(/Изменения при деплое/)
      .waitFor();
    assert.equal(await by('[name="compose.TOKEN"]').count(), 0);
    assert.equal(deploys.length, 0);
    await submit('deploy');
    await act('dependency-open', 'shop-copy:prod').waitFor();
    const notice = by('#deploy-dock [data-action=dismiss-task]').first();
    if (await notice.isVisible()) await notice.click();
    assert.equal(deploys.length, 1);
    assert.equal(deploys[0].config.env.TOKEN, secret);
    assert(!deploys[0].config.template && !deploys[0].edit && !deploys[0].config.publish);
    assert.deepEqual(deploys[0].config.domains, []);
    assert.equal(deploys[0].preview, 'previewed');
    assert(!JSON.stringify(writes).includes(secret));
    assert(
      !(await page.evaluate(
        (value) => JSON.stringify([localStorage, sessionStorage]).includes(value),
        secret,
      )),
    );
    await page.setViewportSize(wide);
    await nav('projects');
    await act('go', 'templates').click();
    await act('personal-templates').click();
    const delayed = Promise.withResolvers();
    const detailRoute = /\/panel\/personal-template$/;
    await page.route(
      detailRoute,
      async (r) => {
        await delayed.promise;
        return r.fallback();
      },
      { times: 1 },
    );
    await Promise.all([page.waitForRequest(detailRoute), act('personal-detail').click()]);
    await act('account').click();
    await by('dialog [data-action=sign-out]').first().waitFor();
    delayed.resolve();
    await by('[data-action=personal-detail]:not([data-pending])').first().waitFor();
    assert(await by('dialog [data-action=sign-out]').first().isVisible());
    assert.equal(await by('[data-action=personal-remove]').count(), 0);
    await page.keyboard.press('Escape');
    await act('personal-detail').click();
    await act('personal-remove').click();
    assert.equal(writes.length, 1);
    await act('confirm').click();
    await by('#view')
      .getByText(/Откройте готовый инстанс/)
      .waitFor();
    assert.equal(writes.length, 2);
    assert.equal(apps.length, 2);
    await nav('projects');
    await act('go', 'deploy').click();
    await act('source-kind', 'git').click();
    await by('#deploy-form [name=project]').fill('polling');
    await by('#deploy-form [name=repo]').fill('https://git.example.test/team/bot.git');
    await act('detect').click();
    await act('apply-profile', 'fastapi').click();
    assert.equal(await by('[name=port]').inputValue(), '8080');
    await act('apply-profile', 'python-worker').click();
    assert.equal(await by('#domain-fields').isVisible(), false);
    await act('apply-profile', 'python-bot').click();
    await by('[data-deploy-tools] summary').filter({ hasText: 'Компоненты готовы' }).waitFor();
    assert.deepEqual(toolChecks.at(-1), {
      method: 'systemd',
      git: true,
      ssh: false,
      runtime: 'python-venv',
    });
    await by('#command-hint').getByText('exec python3 bot.py').waitFor();
    assert.equal(await by('[name=port]').isVisible(), false);
    const checks = toolChecks.length;
    for (const [tag, title] of [
      ['de', 'Telegram- oder Discord-Bot · Python'],
      ['en', 'Telegram or Discord bot · Python'],
      ['ru', 'Бот Telegram или Discord · Python'],
    ]) {
      await require('./draft_language.cjs')(page, tag);
      assert.equal(await by('#code-profile b').first().innerText(), title);
      assert.equal(await act('apply-profile', 'python-bot').getAttribute('aria-pressed'), 'true');
      assert.equal(await by('[name=start]').inputValue(), 'exec python3 bot.py');
      assert.equal(await by('[name=build]').inputValue(), 'python3 -m venv .venv');
      assert.equal(toolChecks.length, checks);
      assert.equal(deploys.length, 1);
    }
    await shot('code-profile-bot');
    await page.setViewportSize(mobile);
    await act('bot-delivery', 'webhook').click();
    await by('[name=domains]').waitFor();
    assert(await by('[name=domains]').evaluate((e) => e.required));
    await submit('deploy');
    assert.equal(deploys.length, 1);
    await by('[name=domains]').fill('hook.example.test');
    await by('#code-profile').scrollIntoViewIfNeeded();
    await assertNoOverflow(page);
    await shot('code-profile-webhook-mobile');
    await act('bot-delivery', 'polling').click();
    await by('#code-profile')
      .getByText(/Бот сам получает сообщения/)
      .waitFor();
    await assertNoOverflow(page);
    await shot('code-profile-polling-mobile');
    await act('code-profile-edit').click();
    await by('[name=start]').fill('exec python3 bot.py --local');
    await act('editor-mode', 'simple').click();
    await by('#command-hint')
      .getByText(/--local/)
      .waitFor();
    await submit('deploy');
    await by('#map-preview [data-reviewed-commit] summary').waitFor();
    assert.equal(deploys.length, 1);
    await submit('deploy');
    await act('dependency-open', 'polling:prod').waitFor();
    assert.equal(deploys.length, 2);
    const bot = deploys.at(-1);
    assert.equal(bot.placement_revision, '2'.repeat(40));
    assert.equal(bot.manual_create, true);
    assert.equal(bot.delivery, 'polling');
    assert.equal(bot.config.method, 'systemd');
    assert.equal(bot.config.start, 'exec python3 bot.py --local');
    assert.equal(bot.config.port, 0);
    assert.equal(bot.config.publish, 0);
    assert.deepEqual(bot.config.domains, []);
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  personal preview, independent template copy, fresh credentials, bot polling, webhook, worker and editable commands',
  );
};
