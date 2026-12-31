// Exercise the actual controls. Fixtures never touch a host, agent, or real permissions.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function accessControls(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const finish = await startCoverage(page, 'basic-access');
  const by = (s) => page.locator(s);
  const base = origin + '/api/v1/';
  const go = (hash) => page.goto(origin + '/#' + hash);
  const reply = async (url, value) =>
    page.route(base + url, (r) => r.fulfill({ json: value(r.request().postDataJSON() || {}) }));
  const fit = async () =>
    assert(
      await page.evaluate(() =>
        [
          document.documentElement,
          ...document.querySelectorAll('dialog[open],.grant-note[open]'),
        ].every((e) => e.scrollWidth <= e.clientWidth + 1),
      ),
      page.url(),
    );
  const basic = ['app-deploy', 'app-logs', 'app-backups', 'connections', 'monitoring'];
  let actual = basic,
    member = false;
  const now = () => Math.floor(Date.now() / 1000);
  const snapshot = (host, enabled) => ({
    ts: now(),
    host: { name: host, cores: 2, os: 'Linux', total: 1024 ** 3, capacity: 8 * 1024 ** 3 },
    ram: 1,
    disk: 100,
    cpu: 1,
    uptime: 3600,
    load: [1, 1, 1],
    services: {},
    privileges: { enabled },
  });
  const local = {
    id: 'local',
    name: 'Atlas',
    version: '0.19.0-rc.1',
    local: true,
    online: true,
    control: true,
    broker: true,
    snapshot: snapshot('Atlas', undefined),
  };
  const edge = {
    id: 'edge',
    name: 'Vega',
    online: true,
    control: true,
    // Older fleet data disagrees with the fresh inventory. The executor
    // is reachable, but missing local rights and observation mode still apply.
    broker: false,
    version: '0.18.1-rc.2',
    snapshot: snapshot('Vega', []),
  };
  const observer = { ...edge, id: 'watch', name: 'Orion', control: false };
  const service = (name, letter) => ({
    kind: 'docker',
    name,
    id: 'docker:' + name,
    running: true,
    state: 'running',
    description: 'demo/worker:1',
    monitor: false,
    restart: false,
    manage: false,
    docker: { id: letter.repeat(64), engine: 'engine', health: 'none', ports: [] },
  });
  const external = service('worker', 'a');
  const own = { ...service('front', 'b'), managed_by: 'site:prod', monitor: true };
  const changes = [],
    reads = [];
  await reply('auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: member
      ? { owner: 'viewer', member: 'reader', language: 'ru' }
      : { owner: 'qa', language: 'ru' },
    access_version: 8,
    server_tools: true,
  }));
  await reply('panel/inbox', () => ({ items: [], unread: 0, decisions: 0 }));
  await reply('panel/nodes', () => [local, edge, observer]);
  await reply('panel/my-access', () => ({
    role: 'viewer',
    groups: [],
    nodes: [{ id: 'local', name: 'Atlas', online: true, local: true, control: true }],
    policy: {
      targets: [{ node: 'local' }],
      operations: ['node.services'],
      rules: [],
      mode: 'deny',
    },
  }));
  for (const node of ['local', 'edge', 'watch']) {
    await reply('nodes/' + node + '/services', () => ({
      items: node === 'local' && !member ? [external, own] : [external],
      control: true,
      docker_guard: true,
      version: 1,
      log_history: true,
      warning: '',
      sources: { docker: { at: now(), complete: true, available: true } },
    }));
    await page.route(base + 'nodes/' + node + '/stream?services=1', (r) =>
      r.fulfill({ contentType: 'text/event-stream', body: ': keepalive\n\n' }),
    );
    await reply('nodes/' + node + '/server-permissions', () => {
      reads.push(node);
      return { enabled: actual };
    });
    await reply('nodes/' + node + '/service-config', (body) => {
      changes.push({ node, body });
      external.monitor = body.monitor;
      return { ok: true };
    });
  }
  const row = (name) => by('[data-service="docker:' + name + '"]');
  const menu = (name) => row(name).locator('[data-action=service-menu]');
  const inside = (selector) => by('dialog[open] ' + selector);
  const toggle = inside('[name=monitor]');
  const close = () => page.keyboard.press('Escape');
  const reason = (key) => inside('[data-grant="' + key + '"]');
  const setNode = async (id) => {
    await by('.nodeSelect').selectOption(id, { force: true });
    await by('.nodeSelect option:checked[value="' + id + '"]').waitFor({ state: 'attached' });
    assert.equal(page.url(), origin + '/#services/docker');
    await menu('worker').waitFor();
  };
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    // Broker grants can arrive after the initial host measurements.
    assert.deepEqual(reads.splice(0), ['local']);
    local.snapshot.privileges = { enabled: basic };
    await go('services/docker');
    await menu('worker').waitFor();
    assert(await row('front').locator('[data-action=row-logs]').isEnabled());
    assert(await row('worker').locator('[data-action=row-logs]').isDisabled());
    await row('worker').locator('[data-action=help]').focus();
    await by('#arivo-tooltip').filter({ hasText: '--enable logs' }).waitFor();
    await close();
    await menu('front').click();
    assert(await inside('[data-action=show-logs]').isEnabled());
    assert(await inside('[data-action=remove-instance]').isDisabled());
    await close();
    await menu('worker').click();
    assert.equal(
      await inside('[data-action=restart-service],[data-action=service-power]').count(),
      0,
    );
    await reason('logs').locator('summary').focus();
    await page.keyboard.press('Enter');
    assert.match(
      await reason('logs').innerText(),
      /Atlas.*\n[\s\S]*sudo arivo settings --enable logs/,
    );
    await inside('[data-action=service-config]').click();
    assert.equal(await inside('[name=access]').count(), 0);
    await reason('services').locator('code').waitFor();
    assert.equal(
      await reason('services').locator('code').innerText(),
      'sudo arivo settings --enable services',
    );
    await toggle.focus();
    await page.keyboard.press('Space');
    assert(await toggle.isChecked());
    await captureScreen(page, 'basic-monitor-desktop');
    await page.setViewportSize({ width: 320, height: 680 });
    await fit();
    await captureScreen(page, 'basic-monitor-mobile');
    await page.setViewportSize({ width: 680, height: 320 });
    await fit();
    assert(await toggle.isChecked());
    await inside('[type=submit]').tap();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await row('worker').locator('[aria-label="Запись истории включена"]').waitFor();
    assert.equal(changes.length, 1);
    const { request_id, ...payload } = changes[0].body;
    assert.ok(request_id);
    assert.deepEqual(payload, {
      id: external.id,
      container: 'a'.repeat(64),
      phase: 'running',
      monitor: true,
    });
    assert.equal(changes[0].node, 'local');
    await page.setViewportSize({ width: 360, height: 800 });
    await menu('worker').tap();
    await reason('logs').locator('summary').tap();
    await reason('logs').locator('code').waitFor();
    await fit();
    await captureScreen(page, 'basic-log-reason');
    // The old metrics snapshot still advertises basic. Rechecking must read
    // current local permissions rather than waiting for the next sample.
    actual = ['logs', 'services'];
    await reason('logs').locator('[data-action=refresh-limits]').tap();
    await row('worker').locator('[data-action=row-logs]:enabled').waitFor();
    assert.deepEqual(reads, ['local']);
    await menu('worker').tap();
    await inside('[data-action=service-config]').tap();
    await inside('[name=access]').waitFor();
    await toggle.uncheck();
    await inside('[type=submit]').tap();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await row('worker')
      .locator('[aria-label="Запись истории включена"]')
      .waitFor({ state: 'detached' });
    assert.equal(changes.length, 2);
    assert.deepEqual(Object.keys(changes[1].body).sort(), [
      'container',
      'id',
      'monitor',
      'phase',
      'request_id',
    ]);
    assert.equal(changes[1].body.monitor, false);
    await page.setViewportSize({ width: 1366, height: 840 });
    await setNode('edge');
    await menu('worker').click();
    await reason('monitoring').locator('summary').click();
    assert.match(await reason('monitoring').innerText(), /Vega[^]*0\.19/);
    assert.doesNotMatch(await reason('monitoring').innerText(), /--enable/);
    await close();
    await setNode('watch');
    await menu('worker').click();
    await reason('monitoring').locator('summary').click();
    assert.match(await reason('monitoring').innerText(), /Orion.*наблюдения/);
    assert.doesNotMatch(await reason('monitoring').innerText(), /--enable|Vega/);
    await close();
    await setNode('local');
    member = true;
    await finish(true);
    await page.reload();
    await menu('worker').click();
    await reason('monitoring').locator('summary').click();
    assert.match(await reason('monitoring').innerText(), /владельца панели/);
    assert.doesNotMatch(
      await by('body').innerText(),
      /site:prod|docker:front|sudo arivo|Vega|Orion/,
    );
    assert.equal(await inside('[data-action=service-config]').count(), 0);
    assert.equal(changes.length, 2);
    assert.deepEqual(reads, ['local']);
    await close();

    // A delegate receives an operation receipt, even on immediate completion.
    // No action has reached the executor while the owner is deciding.
    const commands = [];
    const archived = [];
    let receipt,
      wrongAction = false,
      savedBackup,
      outcome = 'pending',
      lost = false,
      mismatch = false;
    await reply('auth/language', (input) => input);
    await reply('panel/my-access', () => ({
      role: 'operator',
      nodes: [local],
      policy: {
        targets: [{ node: 'local' }],
        operations: ['node.services', 'node.service-restart', 'node.service-control'],
        rights: ['read', 'change', 'install'],
        rules: [],
        mode: outcome === 'done' ? 'allow' : 'ask',
      },
    }));
    await reply('panel/inbox', () => ({
      items: receipt ? [receipt, ...archived] : [],
      unread: 0,
      decisions: 0,
    }));
    for (const op of ['service-restart', 'service-control'])
      await page.route(base + 'nodes/local/' + op, (route) => {
        const body = route.request().postDataJSON();
        commands.push([op, body]);
        receipt = {
          operation_id: body.request_id,
          operation: 'node.' + op,
          title: 'Service command',
          title_key: 'server.op.node.' + op.replace('-', '_'),
          node: 'local',
          resource: mismatch ? 'docker:other' : external.id,
          summary: { action: wrongAction ? 'stop' : body.action, project: body.project },
          state: outcome,
          created: now(),
          result:
            outcome !== 'done'
              ? null
              : body.action === 'check'
                ? {
                    items: [
                      {
                        name: 'worker',
                        image: external.description,
                        current: 'a',
                        latest: 'b',
                        available: true,
                      },
                    ],
                    available: true,
                    check: 'checked',
                  }
                : body.action === 'update'
                  ? { updated: 1, retained: savedBackup ? ['private-worker'] : [] }
                  : { ok: true },
        };
        if (lost) {
          // A persisted receipt excludes the review token, images and container names.
          if (body.action === 'check') receipt.result = { available: true };
          if (body.action === 'update')
            receipt.result = { updated: 1, backup_retained: savedBackup };
          return route.abort();
        }
        return route.fulfill({
          status: ['pending', 'running'].includes(outcome) ? 202 : 200,
          json: receipt,
        });
      });
    external.restart = true;
    local.snapshot.privileges = { enabled: ['services'] };
    await finish(true);
    await page.reload();
    const restart = async () => {
      await menu('worker').click();
      await inside('[data-action=restart-service]').click();
      await inside('[data-action=confirm]').click();
    };
    const status = inside('[data-operation]');
    await restart();
    await status.filter({ hasText: 'Ожидает подтверждения' }).waitFor();
    assert.equal(await status.getAttribute('data-operation'), commands[0][1].request_id);
    assert.doesNotMatch(await by('body').innerText(), /Сервис перезапущен|Изменения применены/);
    await require('./dialog_language.cjs')(page, 'en');
    assert.match(await status.innerText(), /Restart a permitted service[^]*Awaiting approval/);
    await require('./dialog_language.cjs')(page, 'ru');
    assert.equal(await status.getAttribute('data-operation'), commands[0][1].request_id);
    receipt.state = 'rejected';
    await inside('[data-action=operation-center]').click();
    await status.filter({ hasText: 'Отклонено' }).waitFor();
    await close();
    assert.equal(commands.length, 1);
    external.restart = false;
    external.manage = true;
    await by('[data-action=sync-services]').click();
    await by('[data-action=sync-services]:not([data-pending])').waitFor();
    const checks = [
      ['pending', 'Ожидает подтверждения'],
      ['running', 'Выполняется'],
      ['unknown', 'Нужна сверка'],
      ['failed', 'Ошибка'],
      ['expired', 'Срок истёк'],
    ];
    for (const [state, label] of checks) {
      outcome = state;
      lost = state === 'running';
      await restart();
      await status.filter({ hasText: label }).waitFor();
      assert.equal(await status.getAttribute('data-operation'), commands.at(-1)[1].request_id);
      assert.equal(await status.locator('b').innerText(), 'Перезапуск');
      assert.equal(await by('#deploy-dock [data-state=done]').count(), 0);
      assert.doesNotMatch(await by('body').innerText(), /Сервис перезапущен|Изменения применены/);
      await close();
    }
    outcome = 'done';
    mismatch = true;
    await restart();
    await by('#toast.visible').filter({ hasText: 'Подтверждение потеряно' }).waitFor();
    mismatch = false;
    lost = false;
    await finish(true);
    await page.reload();
    await restart();
    await by('#toast.visible').filter({ hasText: 'Сервис перезапущен' }).waitFor();
    await menu('worker').click();
    await inside('[data-action=check-container]').click();
    await inside('[data-action=apply-version]').click();
    await by('#toast.visible').filter({ hasText: 'Обновлено контейнеров · 1' }).waitFor();
    assert.deepEqual(
      commands.map(([op, body]) => [op, body.action]),
      [
        ['service-restart', undefined],
        ...Array.from({ length: checks.length + 2 }, () => ['service-control', 'restart']),
        ['service-control', 'check'],
        ['service-control', 'update'],
      ],
    );
    assert.equal(commands.at(-1)[1].check, 'checked');
    assert(
      commands.every(
        ([, body]) =>
          body.id === external.id &&
          body.container === external.docker.id &&
          body.phase === 'running',
      ),
    );
    // A reply for another action on this exact service is still a mismatch.
    wrongAction = true;
    lost = true;
    await restart();
    await by('#toast.visible').filter({ hasText: 'Подтверждение потеряно' }).waitFor();
    wrongAction = false;
    const check = async () => {
      await menu('worker').click();
      await inside('[data-action=check-container]').click();
    };
    await check();
    await inside('.bad').filter({ hasText: 'Подтверждение потеряно' }).waitFor();
    assert.equal(await inside('[data-action=apply-version]').count(), 0);
    await close();
    const before = commands.length;
    for (const [saved, message] of [
      [true, 'Резервные контейнеры сохранены'],
      [false, 'Обновлено контейнеров · 1'],
      [undefined, 'Неизвестно, остались ли резервные контейнеры'],
    ]) {
      savedBackup = saved;
      lost = false;
      await check();
      await inside('[data-action=apply-version]').waitFor();
      archived.push({ ...receipt, result: { available: true } });
      lost = true;
      await inside('[data-action=apply-version]').click();
      await by('#toast.visible').filter({ hasText: message }).waitFor();
      assert.doesNotMatch(await by('#toast').innerText(), /private-worker/);
      if (saved !== undefined) archived.push(receipt);
    }
    const writes = commands.slice(before).map(([, body]) => body.action);
    assert.deepEqual(writes, ['check', 'update', 'check', 'update', 'check', 'update']);
    const legacy = receipt;
    savedBackup = true;
    lost = false;
    await check();
    await inside('[data-action=apply-version]').click();
    await by('#toast.visible')
      .filter({ hasText: 'Сохранены резервные контейнеры для private-worker' })
      .waitFor();
    receipt = legacy;
    for (const action of ['start', 'stop', 'restart', 'constructor'])
      archived.push({
        ...receipt,
        operation_id: action,
        summary: { action },
        result: { ok: true },
      });
    archived.push({
      ...receipt,
      operation_id: 'compose-update',
      summary: { action: 'update', project: true },
    });
    await finish(true);
    await page.reload();
    await page.getByRole('button', { name: 'Операции', exact: true }).press('Enter');
    const card = (id) => inside('[data-operation="' + id + '"]');
    await card('restart').waitFor();
    assert.equal(await card('start').locator('b').innerText(), 'Запуск');
    assert.equal(await card('stop').locator('b').innerText(), 'Остановка');
    assert.equal(await card('restart').locator('b').innerText(), 'Перезапуск');
    assert.equal(
      await card('compose-update').locator('b').innerText(),
      'Обновление образов проекта Compose',
    );
    assert.equal(
      await card('constructor').locator('b').innerText(),
      'Действие с выбранной службой',
    );
    assert.equal(
      await card(archived[0].operation_id).locator('b').innerText(),
      'Проверка обновлений',
    );
    assert.equal(await card(receipt.operation_id).locator('b').innerText(), 'Обновление образа');
    assert.match(
      await card(archived[1].operation_id).innerText(),
      /Резервные контейнеры сохранены/,
    );
    assert.doesNotMatch(await card(archived[3].operation_id).innerText(), /резервные контейнеры/i);
    assert.match(await card(receipt.operation_id).innerText(), /Неизвестно, остались ли/);
    assert.doesNotMatch(await inside('#operation-list').innerText(), /private-worker|checked/);
    await require('./dialog_language.cjs')(page, 'de');
    assert.equal(await card('restart').locator('b').innerText(), 'Neustart');
    assert.match(await card(receipt.operation_id).innerText(), /Sicherungscontainer/);
    await page.setViewportSize({ width: 320, height: 640 });
    await fit();
    await require('./dialog_language.cjs')(page, 'en');
    assert.equal(await card('restart').locator('b').innerText(), 'Restart');
    assert.match(await card(archived[1].operation_id).innerText(), /Backup containers/);
    await fit();
    assert.equal(commands.length, before + writes.length + 2);
    api.check();
    console.log(
      'ok  basic application logs, scoped monitoring, keyboard, touch, rotation, rights refresh, legacy agent, observer and operator service receipts',
    );
    await finish();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('basic_access');
