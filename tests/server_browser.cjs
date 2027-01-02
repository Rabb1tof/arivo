const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const close = () => page.keyboard.press('Escape');
  const app = {
    id: 'shop:prod',
    project: 'shop',
    instance: 'prod',
    version: '1.0',
    method: 'docker',
    service: 'web',
    source: 'example.invalid/shop:stable',
    port: 8080,
    domains: ['shop.example.test'],
    ports: [],
    variables: [],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: 1770000000 },
  };
  const node = 'local',
    owner = app.id;
  const base = { node, owner, reference: '' };
  const objects = {
    shop: { ...base, kind: 'instance', label: owner, reference: owner },
    site: { ...base, kind: 'domain', label: 'shop.example.test' },
    proxy: { ...base, kind: 'proxy', label: 'Caddy · shop.example.test' },
    port: {
      ...base,
      kind: 'port',
      label: 'TCP 8080 · приложение',
      labels: { label: { key: 'server.map.app', args: { port: '8080' } } },
    },
    web: { ...base, kind: 'service', label: 'web', reference: 'docker:web' },
    job: { ...base, kind: 'service', label: 'mailer', reference: 'docker:mailer' },
    db: { ...base, kind: 'database', label: 'postgres', reference: 'docker:db' },
    volume: {
      ...base,
      kind: 'volume',
      label: 'database-data',
      reference: 'arivo-123_database-data',
    },
    ext: {
      kind: 'service',
      label: 'external-worker',
      owner: '',
      reference: 'systemd:external.service',
      node: 'outside',
    },
  };
  const link = (from, to, reason, evidence = 'confirmed') => ({ from, to, reason, evidence });
  const links = [
    link('site', 'proxy', 'Настроенный маршрут'),
    link('proxy', 'port', 'HTTP-маршрут'),
    link('port', 'web', 'Порт сервиса'),
    link('shop', 'web', 'Сервис инстанса'),
    {
      ...link('web', 'db', 'Зависимость depends_on'),
      labels: { reason: { key: 'server.map.depends', args: {} } },
    },
    link('job', 'db', 'Адрес в настройках подключения', 'inferred'),
    link('db', 'volume', 'Именованный том Compose'),
  ];
  let graphReads = 0;
  const info = {
    objects,
    links,
    nodes: { local: 'Store', outside: 'Reports' },
    partial: false,
    unavailable: [],
  };
  const user = { user: 'develop', uid: 1002, shell: '/bin/bash', login: true, managed: true };
  const sessions = [{ user: 'develop', tty: 'pts/2', time: '2026-09-10 12:00', ip: '192.0.2.1' }];
  const directory = {
    users: [
      user,
      { ...user, user: 'backup', uid: 1001 },
      { ...user, user: 'service', uid: 200, login: false, managed: false },
    ],
    sessions,
    partial: false,
  };
  const detail = {
    ...user,
    grants: [],
    sessions,
    history: [{ ts: 1770000000, ip: '192.0.2.1', method: 'SSH · ключ', outcome: 'accepted' }],
    original: [
      { source: '.ssh/authorized_keys', fingerprint: 'SHA256:' + 'y'.repeat(43), plain: true },
    ],
    audit: [],
  };
  const request = {
    user: 'develop',
    uid: 1002,
    plan: 'hash',
    prepared: 1770000000,
    expires: 1770007200,
    fingerprint: 'SHA256:' + 'z'.repeat(43),
  };
  let calls = [];
  let releaseImpact;
  const pendingImpact = new Promise((resolve) => {
    releaseImpact = resolve;
  });
  const routes =
    /\/(?:panel\/infrastructure(?:-link)?|nodes\/local\/(?:projects|ssh-(users|access|plan|apply)))$/;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    switch (op) {
      case 'projects':
        return send([app]);
      case 'infrastructure':
        if (data.impact) {
          await pendingImpact;
          return send({
            nodes: info.nodes,
            affected: [{ ...objects.ext, evidence: 'manual' }],
            included: [{ label: 'web' }],
            partial: false,
          });
        }
        graphReads++;
        return send({ ...info, selected: data.target === owner ? 'shop' : data.target || 'shop' });
      case 'infrastructure-link':
        calls.push(data);
        if (data.action === 'add')
          links.push(link(data.from, data.to, 'Добавлено вручную', 'manual'));
        else
          links.splice(
            links.findIndex((l) => l.evidence === 'manual'),
            1,
          );
        return send({ ok: true });
      case 'ssh-users':
        return send(directory);
      case 'ssh-access':
        return send(detail);
      case 'ssh-plan':
        return send({ ...request, recovery: data.recovery, action: data.action });
      case 'ssh-apply':
        calls.push(data);
        if (data.action === 'grant')
          detail.grants.push({
            id: 'grant-id',
            fingerprint: request.fingerprint,
            expires: request.expires,
            expired: false,
          });
        else detail.grants = [];
        detail.audit = [
          {
            ts: 1770000000,
            message: 'Выдан временный ключ · срок до 12:00 UTC',
            login: 'admin',
            method: 'Панель',
          },
        ];
        return send({ applied: true });
      default:
        return r.abort();
    }
  });
  try {
    await nav('nodes');
    await act('go', 'infrastructure').click();
    await act('map-choose').click();
    await by('dialog [name=q]').fill('postgres');
    await act('map-pick', 'db').focus();
    await page.keyboard.press('Enter');
    await by('.map-focused h2').filter({ hasText: 'postgres' }).waitFor();
    assert.match(await by('.map-route ol').innerText(), /shop\.example\.test/);
    assert.match(await by('.map-route ol').innerText(), /database-data/);
    await by('.map-neighbour [data-action=map-follow][data-id=web]')
      .getByText(/Подтверждено/)
      .waitFor();
    await act('map-follow', 'job')
      .getByText(/Предположение/)
      .waitFor();
    await act('map-follow', 'volume').waitFor();
    const before = graphReads;
    await act('map-choose').click();
    await by('dialog [name=q]').fill('8080');
    for (const [tag, app, reason] of [
      ['de', 'Anwendung', 'Abhängigkeit über depends_on'],
      ['en', 'application', 'depends_on dependency'],
      ['ru', 'приложение', 'Зависимость depends_on'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await act('map-pick', 'port').innerText()).includes('TCP 8080 · ' + app));
      assert((await by('.map-route ol').innerText()).includes('TCP 8080 · ' + app));
      assert(
        (await by('.map-neighbour [data-action=map-follow][data-id=web]').innerText()).includes(
          reason,
        ),
      );
      assert.equal(await by('dialog [name=q]').inputValue(), '8080');
      assert.equal(graphReads, before);
    }
    // Escape in a focused search field clears the query. Dismiss from a result.
    await act('map-pick', 'port').focus();
    await close();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await shot('infrastructure-db');
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await by('.map-route summary').click();
    await shot('infrastructure-mobile');
    await act('map-follow', 'web').click();
    await act('map-add').click();
    await act('map-save', 'ext').click();
    await by('dialog')
      .getByText(/зависит от Reports/)
      .waitFor();
    assert.equal(calls.length, 0);
    await act('confirm').click();
    await act('map-unlink').waitFor();
    assert.deepEqual(calls[0], {
      node: 'local',
      other_node: 'outside',
      from: 'web',
      to: 'ext',
      action: 'add',
    });
    await act('map-unlink').click();
    await act('confirm').click();
    await act('map-unlink').waitFor({ state: 'hidden' });
    assert.equal(calls.length, 2);
    await page.setViewportSize(wide);
    await nav('projects');
    await act('project', app.id).click();
    await act('stop', app.id).click();
    await act('stop', app.id)
      .getByText(/Проверяем связи/)
      .waitFor();
    assert(await act('stop', app.id).isDisabled());
    assert.equal(await by('dialog[open]').count(), 0);
    const stopping = await act('stop', app.id).elementHandle();
    await by('#side [data-action=account-language]').click();
    for (const [language, label] of [
      ['de', 'Abhängigkeiten werden vor dem Stopp geprüft'],
      ['en', 'Checking dependencies before stopping'],
      ['ru', 'Проверяем зависимости перед остановкой'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + language + ']').click();
      await by(
        'html[lang=' + language + '] dialog [data-language-picker] [aria-busy=false]',
      ).waitFor();
      assert(
        await stopping.evaluate(
          (el, text) =>
            el.disabled &&
            el.isConnected &&
            document.getElementById(el.getAttribute('aria-labelledby'))?.textContent === text,
          label,
        ),
      );
      assert.equal(calls.length, 2);
    }
    await close();
    await page
      .getByRole('button', { name: 'Проверяем зависимости перед остановкой', exact: true })
      .waitFor();
    releaseImpact();
    await by('dialog')
      .getByText(/Reports · external-worker/)
      .waitFor();
    assert.equal(await stopping.evaluate((el) => el.hasAttribute('aria-labelledby')), false);
    assert.equal(calls.length, 2);
    await shot('stop-consumers');
    await close();
    await act('map-instance', app.id).click();
    await by('.map-focused h2').filter({ hasText: app.id }).waitFor();
    await act('map-destination').click();
    await act('stop', app.id).waitFor();
    await nav('overview');
    await by('.quick-actions summary').click();
    await act('ssh-open').click();
    await by('[name=ssh-filter]').fill('develop');
    await act('ssh-user', 'develop').click();
    await by('#ssh-access')
      .getByText(/SHA256:yyy/)
      .waitFor();
    await shot('ssh-access');
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await act('ssh-grant').click();
    await by('dialog [name=key]').fill('-----BEGIN OPENSSH PRIVATE KEY-----');
    await submit('ssh-plan');
    await by('dialog [role=alert]')
      .getByText(/одна строка/)
      .waitFor();
    assert.equal(await by('dialog [name=key]').inputValue(), '');
    await by('dialog [name=key]').fill('ssh-ed25519 example');
    await submit('ssh-plan');
    await by('dialog')
      .getByText(/SHA256:zzz/)
      .waitFor();
    await assertNoOverflow(page);
    await shot('ssh-approval-mobile');
    assert.equal(calls.length, 2);
    await by('dialog [name=verified]').check();
    await submit('ssh-apply');
    await act('ssh-revoke', 'grant-id').waitFor();
    assert.equal(calls.at(-1).prepared, request.prepared);
    assert(calls.at(-1).verified_access && calls.at(-1).confirm);
    await act('ssh-revoke', 'grant-id').click();
    await submit('ssh-plan');
    await by('dialog [name=verified]').check();
    await submit('ssh-apply');
    await act('ssh-revoke').waitFor({ state: 'hidden' });
    assert.equal(calls.at(-1).action, 'revoke');
    assert.equal(calls.at(-1).id, 'grant-id');
    assert(!calls.at(-1).key);
    await page.setViewportSize(wide);
    await nav('overview');
  } finally {
    releaseImpact();
    await page.unroute(routes);
    await page.setViewportSize(wide);
  }
  console.log(
    'ok  infrastructure chain, manual cross-node links, stop impact and temporary public SSH grant review',
  );
};
