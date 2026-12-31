// Isolated client records. No management credentials are loaded by the fixture.
const assert = require('node:assert/strict');
const chooseInDialog = require('./dialog_language.cjs');
const { randomBytes } = require('node:crypto');
module.exports = async ({ page, browser, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const wide = page.viewportSize();
  const target = (letter) => letter.repeat(64);
  const secret = 'temporary-test-value';
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const fit = async () => {
    await assertNoOverflow(page);
    assert(
      await by('dialog[open]').evaluate((v) => v.scrollWidth <= v.clientWidth + 1),
      'Client modal overflow',
    );
  };
  // Exercise simultaneous blockers on a detached card. No service is
  // queried, and the original node collection is restored synchronously.
  const reasonOrder = await page.evaluate(async () => {
    const { state } = await import('/client.js');
    const { clientButton } = await import('/client-access.js');
    const { paint } = await import('/components.js');
    const { translated } = await import('/language.js');
    const original = state.nodes;
    try {
      const current = {
        id: state.node,
        online: false,
        control: false,
        version: '0.16.0',
        clients_enabled: false,
      };
      state.nodes = [current];
      const runtime = { running: false, recovery: 'pending', unknown: true };
      const app = { template: 'outline', id: 'example:prod', runtime };
      const read = (name, args) => {
        const card = document.createElement('div');
        paint(card, clientButton(app));
        return (
          card.querySelector('[data-client-block] small')?.textContent === translated(name, args)
        );
      };
      const results = [read('clients.no_agent')];
      current.online = true;
      results.push(read('clients.observer'));
      current.control = true;
      results.push(read('clients.enable', { command: 'sudo arivo settings --enable clients' }));
      current.clients_enabled = true;
      results.push(read('clients.upgrade'));
      current.version = '0.18.1';
      results.push(read('clients.recover'));
      runtime.recovery = '';
      results.push(read('clients.running_unknown'));
      runtime.unknown = false;
      results.push(read('clients.start', { provider: 'Outline' }));
      return results;
    } finally {
      state.nodes = original;
    }
  });
  assert.deepEqual(reasonOrder, Array(7).fill(true));
  const apps = ['outline', 'headscale', 'wg-easy'].map((template) => ({
    id: template + ':prod',
    project: template,
    instance: 'prod',
    version: 'release',
    method: 'compose',
    service: 'app',
    repo: '',
    source: 'templates/' + template + '/compose.yaml',
    template,
    port: template === 'outline' ? 0 : 8080,
    domains: template === 'headscale' ? ['hs.example.test'] : [],
    variables: [],
    paths: [],
    ports:
      template === 'outline'
        ? [
            { protocol: 'tcp', host: 18388, target: 18388 },
            { protocol: 'udp', host: 18388, target: 18388 },
            { protocol: 'tcp', host: 19091, target: 9091 },
          ]
        : [],
    runtime: {
      release: 'a'.repeat(32),
      running: true,
      targets: [],
      changed: 1770000000,
      outline_fingerprint: 'demo',
    },
  }));
  const invitation = {
    key: 'server.client.single',
    args: { owner: { key: 'server.value.literal', args: { value: 'ops' } } },
  };
  const entries = {
    outline: [
      ...['0', '1', '2', '3', '4'].map((id) => ({
        kind: 'key',
        title: 'Device ' + id,
        reference: '№ ' + id,
        subject: '',
        target: target(id),
        action: 'revoke-key',
        state: 'active',
      })),
      {
        kind: 'key',
        title: 'Private tablet',
        subject: '',
        target: target('a'),
        reference: '№ 7',
        action: 'revoke-key',
        state: 'active',
      },
    ],
    headscale: [
      {
        kind: 'user',
        title: 'ops',
        subject: '',
        target: target('b'),
        reference: '№ 2',
        action: 'invite',
        state: 'active',
      },
      {
        kind: 'invite',
        title: '№ 11',
        subject: 'ops · Одно устройство',
        labels: { subject: invitation },
        target: target('c'),
        reference: '№ 11',
        action: 'expire-invite',
        state: 'active',
        expires: Math.floor(Date.now() / 1000) + 600,
      },
      {
        kind: 'node',
        title: 'office-laptop',
        subject: 'ops',
        target: target('d'),
        reference: '№ 24',
        action: 'disconnect',
        state: 'online',
      },
    ],
  };
  const changes = [];
  let full = false,
    lists = 0,
    plans = 0;
  let stale = false,
    drop = false;
  const dropped = [];
  let unavailable = true;
  let approved = false;
  const route =
    /\/(?:nodes\/local\/(?:projects|installed-recipe|client-(?:list|plan|issue|revoke|user))|panel\/(?:decision|inbox))$/;
  await page.route(route, async (r) => {
    const op = r.request().url().split('/').pop(),
      d = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'inbox')
      return send({
        unread: 0,
        decisions: approved ? 0 : 1,
        items: approved
          ? []
          : [
              {
                id: 'pending-review',
                operation_id: 'clients-test',
                kind: 'key',
                actor: 'Office agent',
                node: 'local',
                operation: 'node.client-issue',
                title: 'Выдать ключ Outline',
                can_decide: true,
                resource: 'outline:prod',
                read: false,
                created: Math.floor(Date.now() / 1000),
                expires: Math.floor(Date.now() / 1000) + 900,
                state: 'pending',
                summary: {
                  Получатель: 'Support tablet',
                  Адрес: 'office.example.test:18388',
                  Подключение: 'Только на сервере',
                },
              },
            ],
      });
    if (op === 'decision') {
      assert(d.approve && d.id === 'clients-test');
      approved = true;
      return send({
        node: 'local',
        one_time: {
          provider: 'outline',
          id: 'outline:prod',
          recipient: 'Support tablet',
          credential: secret,
        },
      });
    }
    if (op === 'projects') return send(apps);
    if (op === 'installed-recipe') {
      const current = apps.find((a) => a.id === d.id);
      return send({ id: current.template, release: current.runtime.release });
    }
    assert(!JSON.stringify(d).includes(secret));
    const { id, action } = d,
      provider = id.split(':')[0];
    const info = {
      id,
      provider,
      endpoint: provider === 'outline' ? 'office.example.test:18388' : 'https://hs.example.test',
      local: provider === 'outline',
    };
    if (op === 'client-list') {
      if (unavailable) {
        unavailable = false;
        return send({ ...info, entries: null });
      }
      lists++;
      return send({
        ...info,
        entries: entries[provider],
        ...(full
          ? {
              capacity_reached: true,
              issue_allowed: false,
              issue_blocked: 'Maximum entries reached',
              labels: { issue_blocked: { key: 'server.client.full', args: {} } },
            }
          : {}),
      });
    }
    const selected = entries[provider].find((v) => v.target === d.target);
    const recipient = selected?.title || d.name;
    const issuing = ['issue-key', 'invite'].includes(action);
    const operation = issuing
      ? 'client-issue'
      : action === 'add-user'
        ? 'client-user'
        : 'client-revoke';
    if (op === 'client-plan') {
      plans++;
      return send({
        ...info,
        ...(stale ? { endpoint: 'changed.example.test:18388' } : {}),
        action,
        operation,
        recipient: action === 'expire-invite' ? '№ 11 · ops · Одно устройство' : recipient,
        labels:
          action === 'expire-invite'
            ? {
                title: { key: 'server.client.expire', args: {} },
                recipient: {
                  key: 'server.client.recipient',
                  args: { target: '№ 11', subject: invitation },
                },
                impact: { key: 'server.client.expire_effect', args: {} },
              }
            : undefined,
        title: issuing ? 'Выдать доступ' : 'Изменить доступ',
        impact:
          action === 'expire-invite'
            ? 'Привязанные узлы останутся подключёнными.'
            : action === 'disconnect'
              ? 'Устройству понадобится новый вход.'
              : 'Проверьте получателя.',
        prepared: Math.floor(Date.now() / 1000),
        plan: target('f'),
      });
    }
    assert.equal(op, operation);
    assert(d.request_id && d.confirm && d.plan === target('f'));
    if (drop) {
      dropped.push(d.request_id);
      // Truncated reply after sending a request. The client cannot know
      // whether the provider accepted it.
      return r.fulfill({ status: 200, contentType: 'application/json', body: '{"applied":' });
    }
    changes.push(action);
    if (issuing)
      return send({
        ...info,
        applied: true,
        one_time: { ...info, credential: secret, recipient, expires: 1780000000 },
      });
    if (action === 'add-user')
      entries.headscale.push({
        kind: 'user',
        title: d.name,
        subject: '',
        target: target('e'),
        action: 'invite',
        state: 'active',
      });
    else entries[provider] = entries[provider].filter((v) => v.target !== d.target);
    return send({ ...info, applied: true });
  });
  const open = async (provider) => {
    await nav('projects');
    await act('project', provider + ':prod').click();
    await act('release-history').waitFor();
    if (provider === 'wg-easy') {
      assert.equal(await by('[data-action=client-open]').count(), 0);
      return;
    }
    await act('client-open').click();
  };
  const issue = async (viaInbox = false) => {
    if (viaInbox) await act('decide-yes').click();
    else await submit('client-apply');
    const shown = by('#client-secret');
    await shown.waitFor();
    assert((await shown.inputValue()) === secret);
    assert(await shown.evaluate((el) => el.readOnly && !el.getAttribute('value')));
    // Exercise copying without touching the workstation clipboard.
    await page.evaluate(() => {
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: {
          writeText: async (value) => {
            const el = document.querySelector('#client-secret');
            el.dataset.copied = String(value === el.value);
          },
        },
      });
    });
    try {
      await act('client-copy').click();
      assert.equal(await shown.getAttribute('data-copied'), 'true');
    } finally {
      await page.evaluate(() => delete navigator.clipboard);
    }
    assert(
      !(
        await page.evaluate(() => JSON.stringify([localStorage, sessionStorage, location.href]))
      ).includes(secret),
    );
    await fit();
    await close();
    await shown.waitFor({ state: 'detached' });
    assert.equal(await shown.count(), 0);
  };
  const revoke = async (letter, impact) => {
    const count = changes.length;
    await act('client-command', target(letter)).click();
    await by('dialog [name=verified]').waitFor();
    if (impact) await by('dialog').getByText(impact).waitFor();
    await submit('client-apply');
    assert.equal(changes.length, count);
    await by('dialog [name=verified]').check();
    await fit();
    if (letter === 'c') {
      const prepared = plans;
      for (const [tag, title, scope, effect] of [
        ['de', 'Headscale-Einladung widerrufen', 'Ein Gerät', 'bleiben verbunden'],
        ['en', 'Revoke a Headscale invitation', 'One device', 'stay connected'],
        ['ru', 'Отозвать приглашение Headscale', 'Одно устройство', 'останутся подключёнными'],
      ]) {
        await chooseInDialog(page, tag);
        const text = await by('dialog .grant-review').innerText();
        assert(
          text.includes(title) && text.includes('№ 11 · ops · ' + scope) && text.includes(effect),
          text,
        );
        assert(await by('dialog [name=verified]').isChecked());
        assert.equal(plans, prepared);
        assert.equal(changes.length, count);
        await fit();
        await shot('headscale-revoke-' + tag + '-mobile');
      }
      await shot('headscale-revoke-mobile');
    }
    await submit('client-apply');
    await by('dialog [role=status]').waitFor();
    await by('dialog [data-action=client-open]').click();
    await by('#client-entries').waitFor();
    assert.equal(await act('client-command', target(letter)).count(), 0);
  };
  try {
    await open('wg-easy');
    await open('outline');
    await by('.client-failure').getByText('Не удалось получить клиентов').waitFor();
    assert.equal(await by('#client-entries').count(), 0);
    await by('dialog [data-action=client-open]').click();
    await by('#client-entries').getByText('Private tablet').waitFor();
    await by('[name=client-filter]').fill('tablet');
    assert.equal(await by('.client-row').count(), 1);
    await shot('outline-clients');
    await act('client-command', 'issue-key').click();
    await by('dialog [name=name]').fill('Mobile');
    await submit('client-editor');
    await by('[data-form=client-apply]').getByText('Mobile').waitFor();
    await issue();
    await act('client-open').click();
    await revoke('a');
    await close();
    full = true;
    await open('headscale');
    await by('#client-entries').getByText('office-laptop').waitFor();
    await page.setViewportSize({ width: 360, height: 800 });
    await fit();
    const beforeLists = lists;
    for (const [tag, reason, scope] of [
      ['de', '1.024 Einträgen', 'Ein Gerät'],
      ['en', '1,024 entries', 'One device'],
      ['ru', '1 024 записей', 'Одно устройство'],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('#client-directory').innerText();
      assert(text.includes('ops · ' + scope) && text.includes(reason), text);
      assert.equal(await act('client-command', 'add-user').count(), 0);
      assert.equal(await act('client-command', target('b')).count(), 0);
      assert(await act('client-command', target('c')).isVisible());
      assert.equal(lists, beforeLists);
      await fit();
    }
    full = false;
    await by('dialog [data-action=client-open]').click();
    await act('client-command', 'add-user').waitFor();
    await shot('headscale-clients-mobile');
    await act('client-command', 'add-user').click();
    await by('dialog [name=name]').fill('support');
    await submit('client-editor');
    await submit('client-apply');
    await by('dialog [role=status]')
      .getByText(/Пользователь создан/)
      .waitFor();
    await by('dialog [data-action=client-open]').click();
    await act('client-command', target('e')).click();
    await issue();
    await act('client-open').click();
    await revoke('c', /Уже привязанные узлы/);
    await by('#client-entries').getByText('office-laptop').waitFor();
    await revoke('d', /понадобится новый вход/);
    await close();
    await act('inbox').click();
    await act('review-op').click();
    await by('dialog').getByText('Support tablet', { exact: true }).waitFor();
    await by('dialog').getByText('outline:prod', { exact: true }).waitFor();
    await by('dialog').getByText('office.example.test:18388', { exact: true }).waitFor();
    await issue(true);
    await act('inbox').click();
    await by('#inbox').waitFor();
    assert.equal(await by('[data-action=review-op]').count(), 0);
    assert(!(await by('#inbox').innerText()).includes(secret));
    await close();
    assert.deepEqual(changes, [
      'issue-key',
      'revoke-key',
      'add-user',
      'invite',
      'expire-invite',
      'disconnect',
    ]);
    await page.setViewportSize(wide);
    await open('outline');
    await act('client-command', 'issue-key').click();
    await by('dialog [name=name]').fill('changed');
    stale = true;
    await submit('client-editor');
    await by('dialog [role=alert]')
      .getByText(/Обновите список/)
      .waitFor();
    assert.equal(await by('[data-form=client-apply]').count(), 0);
    stale = false;
    await by('dialog [data-action=client-open]').click();
    await act('client-command', 'issue-key').click();
    await by('dialog [name=name]').fill('lost');
    await submit('client-editor');
    drop = true;
    await submit('client-apply');
    await by('dialog')
      .getByText(/отзовите его перед новой выдачей/)
      .waitFor();
    assert.equal(await by('[data-form=client-apply]').count(), 0);
    assert.equal(dropped.length, 1);
    await close();
    drop = false;
  } finally {
    await page.unroute(route);
    await page.setViewportSize(wide);
  }
  // A separate browser with real, read-only panel permissions must never
  // offer issuance or revocation controls.
  await nav('settings');
  await act('members').click();
  await act('grant-new').click();
  await by('dialog [name=name]').fill('clientviewer');
  await by('dialog [name=project]').fill('outline');
  await by('dialog [name=zones][value=clients]').check();
  await submit('access-policy');
  const code = await by('#new-access').inputValue();
  await close();
  const visitor = await browser.newPage({ viewport: { width: 375, height: 815 } });
  visitor.setDefaultTimeout(7500);
  try {
    await visitor.route(/\/nodes\/local\/(?:projects|client-list)$/, (r) =>
      r.fulfill({
        json: r.request().url().endsWith('/projects')
          ? [apps[0]]
          : {
              id: 'outline:prod',
              provider: 'outline',
              entries: entries.outline,
              endpoint: 'office.example.test:18388',
            },
      }),
    );
    await visitor.goto(new URL('/', page.url()).href);
    await visitor.locator('[data-action=join-team]').click();
    const password = randomBytes(16).toString('hex');
    for (const [name, value] of Object.entries({
      name: 'clientviewer',
      code,
      password,
      repeat: password,
    }))
      await visitor.locator('[data-form=member-signin] [name="' + name + '"]').fill(value);
    // Account creation waits for the real password worker (up to 30 s).
    // Start the UI deadline only after this one join request has succeeded.
    const [joined] = await Promise.all([
      visitor.waitForResponse(
        (response) =>
          response.request().method() === 'POST' && response.url().endsWith('/auth/join'),
        { timeout: 35000 },
      ),
      visitor.locator('[data-form=member-signin] [type=submit]').click(),
    ]);
    assert.equal(joined.status(), 200);
    await visitor.locator('[data-action=client-open]').click();
    await visitor.locator('.client-row').first().waitFor();
    assert.equal(await visitor.locator('[data-action=client-command]').count(), 0);
    await assertNoOverflow(visitor);
  } finally {
    await visitor.close();
  }
  await act('members').click();
  await by('#delegation article')
    .filter({ hasText: 'clientviewer' })
    .locator('[data-action=grant-revoke]')
    .click();
  await act('confirm').click();
  await by('#delegation').waitFor();
  await close();
  await nav('overview');
  console.log('ok  outline_and_headscale_user_invitation_node_and_one_time_result_mobile');
};
