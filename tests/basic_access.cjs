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

    // The full-node policy can deny reading and exporting independently,
    // including for an individual managed project or an external service.
    const grant = {
      targets: [{ node: 'local' }],
      operations: ['node.services', 'node.service-log-read', 'node.service-log-export'],
      rules: [
        ['read', 'hidden:prod'],
        ['export', 'site:prod'],
        ['read', 'docker:private'],
        ['export', 'docker:worker'],
      ].map(([right, resource]) => ({
        node: 'local',
        operation: 'node.service-log-' + right,
        mode: 'deny',
        resource,
      })),
    };
    const restrictedServices = [
      own,
      {
        kind: 'systemd',
        id: 'systemd:worker.service',
        name: 'worker.service',
        running: true,
        state: 'running',
      },
      { ...service('hidden', 'c'), managed_by: 'hidden:prod' },
      ...['public', 'worker', 'private'].map((name, i) => {
        const item = service(name, ['d', 'e', 'f'][i]);
        item.docker.service = name;
        item.stack = 'demo';
        return item;
      }),
    ];
    const apiReads = [],
      streams = [];
    const itemsUrl = base + 'nodes/local/services';
    const listLogs = (route) =>
      route.fulfill({
        json: {
          items: restrictedServices,
          control: true,
          log_history: true,
          docker_guard: true,
          sources: { docker: { complete: true, available: true, at: now() } },
        },
      });
    await page.route(itemsUrl, listLogs);
    await reply('panel/my-access', () => ({
      role: 'viewer',
      nodes: [{ id: 'local', name: 'Atlas', local: true, online: true, control: true }],
      policy: grant,
    }));
    await reply('nodes/local/service-log-read', (data) => {
      apiReads.push(data.id);
      return { from: 1, lines: ['2026-03-01T10:01:00Z INFO ' + data.id] };
    });
    await page.route(base + 'nodes/local/logs/**', (r) => {
      streams.push(new URL(r.request().url()).searchParams.get('container'));
      return r.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"text":"INFO single\\n"}\n\ndata: {"end":true}\n\n',
      });
    });
    await finish(true);
    await page.reload();
    const openLogs = (id) => row(id).locator('[data-action=row-logs]');
    await openLogs('hidden').waitFor();
    // Only Docker downloads carry a selected container ID.
    for (const [target, container] of [
      ['systemd:worker.service', undefined],
      ['docker:hidden', 'c'.repeat(64)],
    ]) {
      await go(target.startsWith('systemd:') ? 'services/systemd' : 'services/docker');
      const url = base + 'nodes/local/service-log-export';
      await page.route(
        url,
        (route) =>
          route.fulfill({
            json: {
              gzip: require('node:zlib').gzipSync('service fixture').toString('base64'),
              truncated: false,
            },
          }),
        { times: 1 },
      );
      await by('[data-service="' + target + '"] [data-action=service-menu]').click();
      await inside('[data-action=download-source]').click();
      const [request, file] = await Promise.all([
        page.waitForRequest(url),
        page.waitForEvent('download'),
        inside('[data-form=download-logs] [type=submit]').click(),
      ]);
      assert.deepEqual(request.postDataJSON(), {
        target,
        lines: 2000,
        ...(container ? { container } : {}),
      });
      assert.equal(await file.failure(), null);
      await by('dialog[open]').waitFor({ state: 'hidden' });
    }
    assert(
      await openLogs('hidden').isDisabled(),
      'a separate export grant does not authorize reading',
    );
    await menu('hidden').click();
    assert(await inside('[data-action=show-logs]').isDisabled());
    await inside('[data-action=download-source]').waitFor();
    await close();
    await menu('front').click();
    assert.equal(await inside('[data-action=download-source]').count(), 0);
    await close();
    assert.deepEqual(apiReads, []);
    assert.deepEqual(streams, []);
    await openLogs('front').click();
    await by('#log-window').filter({ hasText: 'single' }).waitFor();
    assert.deepEqual(streams, ['b'.repeat(64)]);
    assert.equal(
      await by('#save-logs').count(),
      0,
      'a direct managed log keeps its project restriction',
    );
    await by('[data-action=services-back]').click();
    await openLogs('public').click();
    await by('#log-window').filter({ hasText: 'docker:public' }).waitFor();
    assert.deepEqual(apiReads, ['docker:public']);
    const pickLog = (name) => by('[data-pick="service:' + name + '"]');
    assert.equal(await pickLog('private').count(), 0);
    assert(await by('#save-logs').isEnabled());
    await pickLog('worker').check();
    await by('#log-window').filter({ hasText: 'docker:worker' }).waitFor();
    assert(await by('#save-logs').isDisabled());
    assert.match(
      await by('#log-gaps').innerText(),
      /Скачать логи.*worker.*Недостаточно прав.*владельца панели/,
    );
    await pickLog('worker').uncheck();
    assert.doesNotMatch(await by('#log-gaps').innerText(), /worker/);
    assert(await by('#save-logs').isEnabled());
    await by('#save-logs').click();
    assert.equal(await inside('[data-form=download-logs] strong').innerText(), 'docker:public');
    await close();
    assert.deepEqual(apiReads, ['docker:public', 'docker:worker']);
    assert.equal(api.commands('service-log-export').length, 0);
    await by('[data-action=services-back]').click();
    await openLogs('hidden').waitFor();
    // An older agent only supports live streams. Two replicas in the same
    // Docker role can still be subject to different export rules.
    const mixed = ['allowed:prod', 'site:prod'].map((project, i) => ({
      ...service('replica-' + i, i ? '5' : '4'),
      managed_by: project,
      stack: 'mixed',
      docker: { id: (i ? '5' : '4').repeat(64), engine: 'engine', service: 'web', ports: [] },
    }));
    const olderInventory = (r) =>
      r.fulfill({
        json: {
          items: mixed,
          control: true,
          sources: { docker: { complete: true, available: true, at: now() } },
        },
      });
    await page.route(itemsUrl, olderInventory);
    await by('[data-action=sync-services]').click();
    await row('replica-0').waitFor();
    await by('[data-action=docker-mode][data-id=groups]').click();
    const group = by('.dockerGroup');
    if (!(await group.evaluate((g) => g.open))) await group.locator('summary').first().click();
    await group.locator('[data-action=role-logs]').click();
    await by('#live').filter({ hasText: 'Поток остановлен' }).waitFor();
    assert.deepEqual(streams.splice(1).sort(), ['4'.repeat(64), '5'.repeat(64)]);
    assert.equal(await by('#save-logs').count(), 0, 'legacy role export must check both projects');
    await page.unroute(itemsUrl, olderInventory);
    await by('[data-action=services-back]').click();
    await by('[data-action=docker-mode][data-id=flat]').click();
    await openLogs('hidden').waitFor();
    // An older assignment without the split read permission still allows a live stream.
    grant.operations = ['node.services', 'node.service-log-export'];
    grant.rules = [];
    await finish(true);
    await page.reload();
    await openLogs('hidden').click();
    await by('#log-window').filter({ hasText: 'single' }).waitFor();
    assert.deepEqual(streams, ['b'.repeat(64), 'c'.repeat(64)]);
    assert(await by('#save-logs').isEnabled());
    await by('[data-action=services-back]').click();
    await openLogs('hidden').waitFor();
    await page.unroute(itemsUrl, listLogs);

    // A project-scoped member gets the source list from the project's targets.
    // The per-service metadata contains no owner or project name.
    const targets = [{ node: 'local', project: 'shop', instance: 'prod' }];
    const scoped = {
      role: 'viewer',
      nodes: [{ id: 'local', name: 'Atlas', local: true, online: true, control: true }],
      policy: { targets, operations: ['node.projects', 'node.service-log-read'] },
      groups: [],
    };
    await reply('panel/my-access', () => scoped);
    await reply('nodes/local/projects', () => [
      {
        id: 'shop:prod',
        method: 'compose',
        version: 'release-a',
        runtime: { running: true, targets: ['docker:web', 'docker:jobs'] },
      },
    ]);
    const metadata = [],
      historyReads = [],
      wideReads = [];
    const watchInventory = (req) => {
      if (req.url() === itemsUrl) wideReads.push(req.url());
    };
    page.on('request', watchInventory);
    await reply('nodes/local/service-log-read', (data) => {
      if (!data.period) {
        metadata.push(data.id);
        const name = data.id.split(':')[1];
        return {
          target: data.id,
          name,
          running: true,
          docker: { id: (name === 'web' ? '2' : '3').repeat(64), service: name },
        };
      }
      historyReads.push([data.id, data.container]);
      return { from: 1, lines: ['2026-03-01T10:01:00Z INFO ' + data.id] };
    });
    for (const grouped of [false, true]) {
      if (grouped) {
        scoped.policy.operations = ['node.projects'];
        scoped.groups = [
          {
            id: 'operators',
            name: 'Operators',
            policy: { targets, operations: ['node.service-log-read', 'node.service-log-export'] },
          },
        ];
      }
      await page.evaluate(() => window.history.replaceState(null, '', '#overview'));
      await finish(true);
      await page.reload();
      await by('[data-action=member-logs][data-id="shop:prod"]').click();
      await by('#log-picker').waitFor();
      assert.deepEqual(metadata.splice(0).sort(), ['docker:jobs', 'docker:web']);
      assert.equal(
        await pickLog('web').count(),
        1,
        'a project-scoped read must keep its Compose sources',
      );
      assert.equal(await pickLog('jobs').count(), 1);
      assert.deepEqual(historyReads, []);
      await pickLog('web').check();
      await by('#log-window').filter({ hasText: 'docker:web' }).waitFor();
      assert.deepEqual(historyReads.splice(0), [['docker:web', '2'.repeat(64)]]);
      if (!grouped) {
        assert.equal(await by('#save-logs').count(), 0);
        continue;
      }
      await by('#save-logs').click();
      const [download] = await Promise.all([
        page.waitForEvent('download'),
        inside('[data-form=download-logs] [type=submit]').click(),
      ]);
      assert.match(
        require('node:fs').readFileSync(await download.path(), 'utf8'),
        /fixture · docker:web/,
      );
      assert.deepEqual(
        api.commands('service-log-export').map((d) => [d.target, d.container]),
        [['docker:web', '2'.repeat(64)]],
      );
    }
    assert.deepEqual(wideReads, []);
    // The user's service inventory excludes shop. Its group still grants
    // access to this project and its logs, independent of the list.
    scoped.policy = {
      targets: [{ node: 'local' }],
      operations: ['node.services'],
      rules: [{ node: 'local', operation: 'node.services', resource: 'shop:prod', mode: 'deny' }],
    };
    scoped.groups[0].policy.operations.push('node.projects');
    const withoutProject = (r) =>
      r.fulfill({ json: { items: [external], log_history: true, control: true, limited: true } });
    await page.route(itemsUrl, withoutProject);
    await finish(true);
    await page.reload();
    await by('#log-picker').waitFor();
    assert.equal(
      await pickLog('web').count(),
      1,
      'project log access survives a restricted inventory',
    );
    assert.deepEqual(metadata.splice(0).sort(), ['docker:jobs', 'docker:web']);
    assert.equal(await pickLog('worker').count(), 0);
    await pickLog('jobs').check();
    await by('#log-window').filter({ hasText: 'docker:jobs' }).waitFor();
    assert.deepEqual(historyReads.splice(0), [['docker:jobs', '3'.repeat(64)]]);
    assert(await by('#save-logs').isEnabled());
    await page.unroute(itemsUrl, withoutProject);
    page.off('request', watchInventory);
    assert.deepEqual(wideReads, []);
    // A service-level exception may hide one replica from inventory while
    // a separate project grant still allows its log metadata.
    scoped.policy.rules[0].resource = 'docker:jobs';
    const webSource = { ...service('web', '2'), managed_by: 'shop:prod' };
    webSource.docker.service = 'web';
    const filtered = (r) =>
      r.fulfill({
        json: { items: [external, webSource], log_history: true, control: true, limited: true },
      });
    await page.route(itemsUrl, filtered);
    await finish(true);
    await page.reload();
    await by('#log-picker').waitFor();
    assert.equal(
      await pickLog('jobs').count(),
      1,
      'one visible replica must not hide a second authorized source',
    );
    assert.equal(await pickLog('web').count(), 1);
    assert.deepEqual(metadata.splice(0), ['docker:jobs']);
    assert.deepEqual(historyReads, []);
    const missing = (r) =>
      r.request().postDataJSON().id === 'docker:jobs'
        ? r.fulfill({ status: 404, json: { error: 'No longer available' } })
        : r.fallback();
    const metaUrl = base + 'nodes/local/service-log-read';
    await page.route(metaUrl, missing);
    await by('#log-rescan').click();
    await pickLog('jobs').waitFor({ state: 'detached' });
    assert.equal(await pickLog('web').count(), 1);
    assert.match(await by('#log-gaps').innerText(), /Некоторые источники недоступны/);
    assert.deepEqual(historyReads, []);
    await page.unroute(itemsUrl, filtered);
    await page.unroute(metaUrl, missing);
    // Host journals use node.log-export for both the stream and the download.
    // The delegate has a normal logs grant but explicitly lacks service exports.
    const hostPolicy = {
      targets: ['local', 'edge', 'watch'].map((node) => ({ node })),
      zones: ['logs'],
      rights: ['read'],
      mode: 'deny',
      operations: ['node.log-export', 'node.service-log-read', 'node.service-log-export'],
      rules: [{ node: 'local', operation: 'node.service-log-export', mode: 'deny' }],
    };
    const hostNodes = [local, { ...edge, control: true }, observer].map(
      ({ id, name, local, online, control, version }) => ({
        id,
        name,
        local: !!local,
        online,
        control,
        version,
      }),
    );
    await reply('panel/my-access', () => ({
      role: 'viewer',
      policy: hostPolicy,
      nodes: hostNodes,
      groups: [],
    }));
    const genericReads = [];
    const channelUrl = /\/api\/v1\/nodes\/(local|edge|watch)\/logs\/(server|panel)(%3A|:)/;
    const channel = (r) => {
      const path = decodeURIComponent(new URL(r.request().url()).pathname);
      genericReads.push(path.split('/nodes/')[1]);
      return r.fulfill({
        contentType: 'text/event-stream',
        body:
          'data: ' +
          JSON.stringify({ text: 'INFO journal record\n' }) +
          '\n\ndata: {"end":true}\n\n',
      });
    };
    await page.route(channelUrl, channel);
    const openJournal = async (target, allowed) => {
      await go('logs/' + encodeURIComponent(target));
      if (!allowed) {
        if (target === 'panel:arivo')
          await by('#view').getByText('Сменить сервер · Локальный сервер').waitFor();
        else await by('#view:not([aria-busy]) [data-grant=logs]').waitFor();
        assert.equal(await by('#save-logs,#log-window').count(), 0);
        return;
      }
      await by('#view:not([aria-busy]) .logCard').filter({ hasText: target }).waitFor();
      await by('#log-window').filter({ hasText: 'journal record' }).waitFor();
      assert.equal(
        await by('#save-logs').count(),
        1,
        'a separate service export denial does not revoke host logs',
      );
      await by('#save-logs').click();
      const [download] = await Promise.all([
        page.waitForEvent('download'),
        inside('[data-form=download-logs] [type=submit]').click(),
      ]);
      assert(
        require('node:fs')
          .readFileSync(await download.path(), 'utf8')
          .includes('fixture · ' + target),
      );
      await by('dialog[open]').waitFor({ state: 'hidden' });
    };
    await page.evaluate(() => window.history.replaceState(null, '', '#overview'));
    await finish(true);
    await page.reload();
    await by('[name=member-node]').waitFor({ state: 'attached' });
    await openJournal('server:journal', true);
    await openJournal('panel:arivo', true);
    hostPolicy.rules = [{ node: 'local', operation: 'node.log-export', mode: 'deny' }];
    await finish(true);
    await page.reload();
    await by('#view:not([aria-busy]) [data-grant=logs]').waitFor();
    assert.equal(await by('#save-logs,#log-window').count(), 0);
    await openJournal('server:journal', false);
    assert.match(await by('[data-grant=logs]').innerText(), /Недостаточно прав/);
    hostPolicy.rules = [];
    hostPolicy.targets[0] = { node: 'local', project: 'shop', instance: 'prod' };
    await finish(true);
    await page.reload();
    await by('#view:not([aria-busy]) [data-grant=logs]').waitFor();
    assert.equal(
      await by('#save-logs,#log-window').count(),
      0,
      'one project never grants the host journal',
    );
    for (const node of ['edge', 'watch', 'local']) {
      await go('overview');
      await by('[name=member-node]').selectOption(node, { force: true });
      await by('[name=member-node] option:checked[value="' + node + '"]').waitFor({
        state: 'attached',
      });
      if (node === 'local') break;
      await openJournal('panel:arivo', false);
      await openJournal('server:journal', node === 'edge');
      if (node === 'watch')
        assert.match(await by('[data-grant=logs]').innerText(), /только для наблюдения/);
    }
    assert.deepEqual(genericReads, [
      'local/logs/server:journal',
      'local/logs/panel:arivo',
      'edge/logs/server:journal',
    ]);
    assert.deepEqual(
      api.commands('log-export').map((d) => d.target),
      ['server:journal', 'panel:arivo', 'server:journal'],
    );
    await page.unroute(channelUrl, channel);
    await page.evaluate(() => window.history.replaceState(null, '', '#services/docker'));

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
      [true, 'Docker не подтвердил удаление всех резервных контейнеров'],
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
      .filter({ hasText: 'Docker не подтвердил удаление резервных контейнеров для private-worker' })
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
      /Docker не подтвердил удаление всех резервных контейнеров/,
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
    assert.match(
      await card(archived[1].operation_id).innerText(),
      /Docker did not confirm removal of all backup containers/,
    );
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
