// Two controlled owner tabs share a directory but must retain their own
// inspected versions. All network requests are intercepted by the fixture.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const chooseInDialog = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function checkAccessRefresh(page, browser, node) {
  const root = origin + '/api/v1/';
  const tab = await browser.newPage({ viewport: { width: 360, height: 800 }, locale: 'ru-RU' });
  const api = await fixture(tab);
  tab.setDefaultTimeout(7500);
  const act = (p, key) => p.locator('[data-action="' + key + '"]:visible').first();
  const field = (p, k) => p.locator('dialog [name="' + k + '"]');
  const submit = (p) => p.locator('dialog [type=submit]').click();
  const op = (name, zone, title) => ({ scope: 'node', name, zone, right: 'read', title });
  const ops = [
    op('services', 'services', 'Список сервисов'),
    {
      ...op('docker-logs', 'services', 'Check the container log driver and rotation'),
      title_key: 'server.op.node.docker_logs',
    },
    op('projects', 'applications', 'Проекты'),
  ];
  const key = {
    name: 'Existing',
    id: 'reviewed',
    version: 3,
    expires: Math.floor(Date.now() / 1000) + 3600,
    policy: {
      targets: [{ node: 'local', project: '', instance: '' }],
      zones: ['services', 'applications'],
      rights: ['read'],
      mode: 'deny',
      rules: [],
      operations: ['node.services', 'node.projects'],
      full_spec: false,
      packages: [],
      templates: [],
    },
  };
  const calls = [];
  let loseRotation = false;
  const handle = async (r) => {
    const body = r.request().postDataJSON();
    if (body.action === 'list') return r.fulfill({ json: { keys: [key], operations: ops } });
    calls.push(body);
    if (body.version !== key.version)
      return r.fulfill({ status: 400, json: { error: 'Ключ изменён. Обновите список ключей.' } });
    key.version++;
    if (loseRotation && body.action === 'rotate') return r.abort('connectionclosed');
    if (body.policy) {
      key.policy = { ...body.policy, operations: ['node.services'] };
    }
    if (body.add_operations) key.policy.operations.push(...body.add_operations);
    if (body.name) key.name = body.name;
    if (body.expires != null) key.expires = body.expires;
    return r.fulfill({ json: { key, token: body.action === 'rotate' ? 'fixture-only' : null } });
  };
  const choose = (r) => r.fulfill({ json: r.request().postDataJSON() });
  const nodes = (route) => route.fulfill({ json: [node] });
  const edit = async (p) => {
    await act(p, 'grant-edit').click();
    await field(p, 'name').waitFor();
  };
  try {
    await page.route(root + 'auth/language', choose);
    await tab.route(root + 'auth/status', (r) =>
      r.fulfill({
        json: {
          registered: true,
          password: true,
          handoff: true,
          session: { owner: 'qa' },
          server_tools: true,
          access_version: 6,
        },
      }),
    );
    await tab.route(root + 'panel/nodes', nodes);
    await tab.route(root + 'panel/probe-list', (r) => r.fulfill({ json: { items: [] } }));
    await tab.route(root + 'panel/inbox', (r) =>
      r.fulfill({ json: { unread: 0, decisions: 0, items: [] } }),
    );
    await tab.goto(origin + '/#overview');
    await tab.locator('[data-form=handoff] [name=code]').fill('transition');
    await tab.locator('[data-form=handoff] [type=submit]').click();
    await tab.locator('.hero').waitFor();
    for (const p of [tab, page]) {
      await p.route(root + 'panel/api-keys', handle);
      await p.goto(origin + '/#settings');
      await act(p, 'manage-api').click();
      await edit(p);
    }
    await page.locator('dialog [name=zones][value=applications]').uncheck();
    await submit(page);
    await page.locator('#delegation').waitFor();
    assert.deepEqual(calls[0].policy.zones, ['services']);
    assert.equal(calls[0].version, 3);
    assert.equal(calls[0].add_operations, undefined);
    await field(tab, 'name').fill('Stale name');
    await submit(tab);
    await tab.locator('dialog [role=alert]').filter({ hasText: 'Ключ изменён' }).waitFor();
    assert.equal(calls[1].version, 3);
    assert.equal(calls[1].policy, undefined);
    assert.equal(calls[1].expires, undefined);
    assert.equal(key.name, 'Existing');
    await edit(page);
    await field(page, 'expires').fill('2092-01-04T10:21');
    await submit(page);
    await page.locator('#delegation').waitFor();
    assert.equal(calls[2].policy, undefined);
    assert(calls[2].expires > 0);
    await edit(page);
    assert.match(
      await page.locator('dialog').innerText(),
      /Проверить драйвер и ротацию логов контейнера/,
    );
    const additional = field(page, 'add_operations');
    assert(!(await additional.isChecked()));
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, action] of [
      ['de', 'zum Schlüssel hinzufügen'],
      ['en', 'actions to the key'],
      ['ru', 'действия ключу'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await additional.locator('..').innerText()).includes(action));
      const title = {
        de: 'Rotation der Containerprotokolle',
        en: 'container log driver and rotation',
        ru: 'ротацию логов контейнера',
      }[tag];
      assert((await page.locator('dialog').innerText()).includes(title));
      assert(!(await additional.isChecked()));
      assert.equal(await field(page, 'expires').inputValue(), '2092-01-04T10:21');
      assert.equal(await field(page, 'name').inputValue(), 'Existing');
      assert.equal(calls.length, 3);
      assert(
        await page.locator('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'additional actions width ' + tag,
      );
      await additional.scrollIntoViewIfNeeded();
      await captureScreen(page, 'access-scope-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize(viewport);
    await additional.check();
    await submit(page);
    await page.locator('#delegation').waitFor();
    assert.deepEqual(calls[3].add_operations, ['node.docker-logs']);
    assert.equal(calls[3].policy, undefined);
    await edit(page);
    assert.equal(await field(page, 'add_operations').count(), 0);
    await page.keyboard.press('Escape');
    await act(page, 'manage-api').click();
    await act(page, 'grant-rotate').click();
    await act(page, 'confirm').click();
    await page.locator('#new-access').waitFor();
    assert.equal(calls[4].version, 6);
    const current = await page.locator('#new-access').elementHandle();
    for (const tag of ['de', 'en', 'ru']) {
      await chooseInDialog(page, tag);
      assert(await current.evaluate((el) => el.readOnly && el.value === 'fixture-only'));
      await page.evaluate(() => delete document.documentElement.dataset.apiExample);
      await act(page, 'copy-api-example').click();
      assert.equal(await page.locator('html').getAttribute('data-api-example'), 'ok');
      assert.equal(calls.length, 5);
    }
    await page.keyboard.press('Escape');
    loseRotation = true;
    await act(page, 'manage-api').click();
    await act(page, 'grant-rotate').click();
    await act(page, 'confirm').click();
    await page.locator('dialog [role=alert]').filter({ hasText: 'Текущая версия · 8' }).waitFor();
    assert.equal(await act(page, 'confirm').count(), 0);
    assert.equal(await page.locator('#new-access').count(), 0);
    assert.equal(calls.length, 6);
    await page.locator('dialog [data-action=manage-api]').click();
    await act(page, 'grant-revoke').click();
    await act(page, 'confirm').click();
    await page.locator('#delegation').waitFor();
    assert.equal(calls[6].version, 8);
    await page.keyboard.press('Escape');
    await tab.keyboard.press('Escape');
    await require('./late_grant_controls.cjs')(tab, key, ops);
    api.check();
  } finally {
    await page.unroute(root + 'auth/language', choose);
    await page.unroute(root + 'panel/api-keys', handle);
    await tab.close();
  }
  console.log(
    'ok  two owner tabs, stale key edits, snapshot consent, name and date changes, rotation and revocation',
  );

  const entries = Array.from(
    { length: 9 },
    (_, n) => '2026-12-28 16:00:0' + n + ' UTC · Успешный вход · login-' + n + ' · 2001:db8::' + n,
  );
  let release;
  const gate = new Promise((resolve) => (release = resolve));
  const inbox = root + 'panel/inbox';
  const delayed = async (r) => {
    const summary = r.request().postDataJSON().summary;
    if (!summary) await gate;
    await r.fulfill({
      json: {
        latest_event: 51,
        unread: 2,
        decisions: 0,
        items: summary
          ? []
          : [entries.slice(0, 5), entries.slice(5)].map((rows, i) => ({
              id: 'login-' + i,
              kind: 'security',
              node: 'local',
              destination: 'ssh-users',
              title: 'SSH · ' + rows.join('\n'),
              created: Math.floor(Date.now() / 1000),
            })),
      },
    });
  };
  await page.route(inbox, delayed);
  try {
    await act(page, 'inbox').click();
    await page.locator('#inbox[aria-busy=true]').waitFor();
    await page.evaluate(() => {
      for (const hidden of [true, false]) {
        if (hidden) Object.defineProperty(document, 'hidden', { value: true, configurable: true });
        else delete document.hidden;
        document.dispatchEvent(new Event('visibilitychange', { bubbles: true }));
      }
    });
    release();
    await page.locator('#notice-list').waitFor();
    await page.locator('#notice-list details summary').first().click();
    await page.locator('#notice-list details summary').last().click();
    const visible = await page.locator('#notice-list').innerText();
    assert.doesNotMatch(visible, / UTC /);
    for (let i = 0; i < 9; i++) assert(visible.includes('login-' + i));
    await page.keyboard.press('Escape');
  } finally {
    release();
    await page.unroute(inbox, delayed);
  }
  console.log(
    'ok  visibility changes cannot discard a delayed inbox and all SSH login lines are readable',
  );

  const original = node.snapshot.privileges.enabled;
  const active = () => page.locator('#view [data-action=retry]').first();
  await page.route(root + 'nodes/local/ssh-config', (r) =>
    r.fulfill({
      json: { users: [], editable: false, settings: { port: 22, root: 'no', managed_keys: true } },
    }),
  );
  await page.route(root + 'nodes/local/disk-overview', (r) =>
    r.fulfill({ json: { checked: 0, items: [], warnings: [] } }),
  );
  await page.route(root + 'nodes/local/cleanup-policy', (r) =>
    r.fulfill({
      json: {
        server_sources: true,
        events: [],
        policy: {
          mode: 'off',
          weekday: 0,
          hour: 4,
          minute: 0,
          days: [14, 30, 7, 30],
          selected: [true, false, true, false],
        },
      },
    }),
  );
  for (const [route, role, selector] of [
    ['ssh-users', 'ssh-protection', '[data-action=ssh-protection-open]'],
    ['linux-users/groups', 'linux-users', '[data-id=group-create]'],
    ['cleanup', 'host-cleanup', '[data-action=cleanup-config]'],
  ]) {
    if (role === 'ssh-protection')
      await page.route(root + 'nodes/local/ssh-users', (r) =>
        r.fulfill({
          json: {
            users: [{ user: 'fixture', login: true, uid: 20001, shell: '/bin/bash' }],
            sessions: [],
          },
        }),
      );
    if (role === 'linux-users')
      await page.route(root + 'nodes/local/linux-accounts', (r) =>
        r.fulfill({ json: { available: true, users: [], groups: [], sessions: [] } }),
      );
    await page.goto(origin + '/#' + route);
    await active().waitFor();
    if (role === 'ssh-protection') {
      node.snapshot.privileges.enabled = [...original, 'ssh-admin'];
      await Promise.all([page.waitForResponse(root + 'panel/nodes'), active().click()]);
      await act(page, 'ssh-reload').waitFor();
      assert.equal(await page.locator('#view ' + selector).count(), 0);
      await act(page, 'ssh-terminal-picker').click();
      await page.locator('dialog').filter({ hasText: '--enable ssh-terminal' }).waitFor();
      await page.keyboard.press('Escape');
      node.snapshot.privileges.enabled.push('ssh-protection', 'ssh-terminal');
      await act(page, 'ssh-reload').click();
      await page.locator('#view:not([aria-busy]) ' + selector).waitFor();
      assert.equal(new URL(page.url()).hash, '#ssh-users');
      await act(page, 'ssh-terminal-picker').click();
      await page.locator('dialog select[name=user]').waitFor();
      await page.keyboard.press('Escape');
      node.snapshot.privileges.enabled = original;
      await Promise.all([
        page.waitForResponse(root + 'panel/nodes'),
        act(page, 'ssh-reload').click(),
      ]);
      await active().waitFor();
    }
    node.snapshot.privileges.enabled = [...original, role];
    await Promise.all([page.waitForResponse(root + 'panel/nodes'), active().click()]);
    await page
      .locator('#view:not([aria-busy]) ' + selector)
      .first()
      .waitFor();
    assert.equal(new URL(page.url()).hash, '#' + route);
    if (role === 'host-cleanup') {
      await act(page, 'cleanup-config').click();
      await page.locator('[data-form=clean]').waitFor();
      assert.doesNotMatch(await page.locator('dialog').innerText(), /--enable host-cleanup/);
      await page.keyboard.press('Escape');
    }
    node.snapshot.privileges.enabled = original;
    await Promise.all([page.waitForResponse(root + 'panel/nodes'), active().click()]);
    await page.locator('#view[aria-busy]').waitFor({ state: 'detached' });
    if (role !== 'host-cleanup') assert.equal(await page.locator('#view ' + selector).count(), 0);
    else {
      await act(page, 'cleanup-config').click();
      await page.locator('dialog').filter({ hasText: '--enable host-cleanup' }).waitFor();
      await page.keyboard.press('Escape');
    }
    assert.equal(new URL(page.url()).hash, '#' + route);
  }
  console.log(
    'ok  owner retry rereads SSH, Linux and cleanup access without losing the selected page',
  );
};
