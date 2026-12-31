const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function diagnostics(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  const api = await fixture(page),
    coverage = await startCoverage(page, 'diagnostics');
  const by = (s) => page.locator(s);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const node = origin + '/api/v1/nodes/local/';
  const reply = (url, fn) =>
    page.route(url, (r) => r.fulfill({ json: fn(r.request().postDataJSON() || {}) }));
  const now = Math.floor(Date.now() / 1000);
  const old = 'b'.repeat(64),
    next = 'c'.repeat(64);
  const endpoint = {
    ts: now - 120,
    host: 'shop.test',
    method: 'GET',
    origin: 'caddy',
    status: 502,
    stage: 'Прокси',
    path: '/…',
    client: '192.0.2.1',
    duration_ms: 52,
    protocol: 'HTTP/2',
    instance: '@http:docker:previous',
    log_target: 'docker:previous',
    log_container: old,
  };
  const items = ['previous', 'today'].map((name, i) => ({
    kind: 'docker',
    name,
    id: 'docker:' + name,
    state: 'running',
    running: true,
    docker: {
      id: i ? next : old,
      service: name,
      engine: 'daemon',
      health: 'none',
      domains: i ? ['shop.test'] : [],
      mounts: [],
    },
    stack: 'shop',
    description: 'demo/shop',
  }));
  const calls = [],
    writes = [];
  let events = [
    endpoint,
    { ...endpoint, ts: now - 121 },
    { ...endpoint, origin: 'traefik', log_container: null, log_target: null },
  ];
  const incident = {
    kind: 'alert',
    id: 'episode-01',
    node: 'local',
    target: 'docker:previous',
    container: old,
    destination: 'workload',
    created: now,
    title: 'Exited with an error · docker:previous',
    presentation: { key: 'server.docker_event.exit_alert', args: { target: 'docker:previous' } },
    first: now - 200,
    repeats: 8,
    times: Array.from({ length: 8 }, (_, i) => now - 200 + i),
    state: 'info',
  };
  await reply(origin + '/api/v1/auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'qa' },
    access_version: 6,
  }));
  await reply(origin + '/api/v1/auth/language', (request) => request);
  await reply(origin + '/api/v1/panel/inbox', (q) => {
    if (q.action === 'read') incident.read = true;
    return {
      items: [
        incident,
        {
          operation_id: 'pending-1',
          id: 'pending-1',
          state: 'pending',
          title: 'Ждёт решения',
          created: now,
          node: 'local',
        },
      ],
      unread: incident.read ? 0 : 1,
      decisions: 0,
    };
  });
  await reply(origin + '/api/v1/panel/release', () => ({
    plan: {
      version: 'test',
      steps: [
        { name: 'a', state: 'done' },
        { name: 'b', state: 'done' },
        { name: 'c', state: 'unknown' },
      ],
    },
  }));
  await reply(origin + '/api/v1/panel/placements', () => []);
  await reply(node + 'deployment-tasks', (d) =>
    d.recent
      ? [
          ...[
            ['kept', { action: 'update', updated: 1, backup_retained: true }],
            ['clean', { action: 'update', updated: 1, backup_retained: false }],
            ['earlier', { action: 'update', updated: 1 }],
            ['compose', { action: 'update', updated: 2, project: true, backup_retained: false }],
            ['query', { action: 'check' }],
          ].map(([id, summary]) => ({
            target: 'docker:previous',
            id,
            operation: 'service-control',
            state: 'done',
            started: now,
            summary,
          })),
          {
            target: 'site:prod',
            id: 'later',
            operation: 'lifecycle',
            state: 'unknown',
            started: now,
          },
        ]
      : [],
  );
  await reply(node + 'access-log-settings', () => ({
    settings: { enabled: true, proxy: true, days: 2, mib: 1 },
  }));
  await reply(node + 'access-log', () => ({ items: events }));
  await reply(node + 'services', () => ({
    items,
    control: true,
    log_history: true,
    free_logs: 4,
    sources: { docker: { complete: true, available: true } },
  }));
  await reply(node + 'service-log-read', (d) => {
    calls.push(d);
    return { from: 1, to: now, lines: ['2026-03-01T10:01:10Z ERROR request timeout'] };
  });
  await reply(node + 'timeline', () => ({
    items: [
      {
        ts: now,
        kind: 'observation',
        actor: 'observed',
        message: 'Docker · Restarted · previous',
        presentation: {
          key: 'server.docker_event.event',
          args: { action: { key: 'server.docker_event.restart', args: {} }, name: 'previous' },
        },
        target: 'docker:previous',
        changes: [{ field: 'container', after: old }],
      },
    ],
  }));
  for (const name of [
    'service-control',
    'cleanup-run',
    'cleanup-preview',
    'lifecycle',
    'disk-scan',
  ])
    await reply(node + name, () => {
      writes.push(name);
      return {};
    });
  page.setDefaultTimeout(7500);
  try {
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await page.goto(origin + '/#requests');
    await by('.request-group summary').waitFor();
    await by('[name=host]').fill('shop.test');
    await by('[data-form=request-filters] [type=submit]').click();
    await by('.request-group summary').click();
    assert.equal(await by('.request-group').count(), 1);
    await by('[data-action=request-detail][data-id="0"]').click();
    await action('request-logs').click();
    await by('#log-window .line').first().waitFor();
    assert.match(await by('#view').innerText(), /На момент запроса.*previous/);
    assert.match(await by('#view').innerText(), /Текущий маршрут.*today/);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].container, old);
    assert.equal(calls[0].at, endpoint.ts);
    assert(!page.url().includes('shop.test'));
    await by('[data-pick="service:today"]').check();
    await page.waitForFunction(() => document.querySelectorAll('#log-window .line').length === 2);
    await action('request-back').click();
    await by('.request-group[open]').waitFor();
    assert.equal(await by('[name=host]').inputValue(), 'shop.test');
    await by('[data-action=request-detail][data-id="2"]').click();
    await action('request-logs').click();
    await by('#log-picker').waitFor();
    assert.equal(calls.length, 2);
    assert.equal(await by('#log-window .line').count(), 0);
    await page.goto(origin + '/#events/docker%3Aprevious');
    await action('audit-logs').waitFor();
    assert.match(await by('#view').innerText(), /Инициатор неизвестен/);
    await page.setViewportSize({ width: 320, height: 740 });
    await action('inbox').tap();
    const episode = by('[data-notice=episode-01]');
    await episode.locator('details summary').first().click();
    for (const [tag, title, action] of [
      ['de', 'Mit Fehler beendet', 'Neu gestartet'],
      ['en', 'Exited with an error', 'Restarted'],
      ['ru', 'Завершение с ошибкой', 'Перезапущен'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await episode.innerText()).includes(title + ' · docker:previous'));
      assert(
        (await by('#timeline-list .audit-row').innerText()).includes(
          'Docker · ' + action + ' · previous',
        ),
      );
      assert.equal(await episode.locator('details[open]').count(), 1);
      assert.equal(
        await by('#timeline-list .audit-raw [lang=en]').textContent(),
        'Docker · Restarted · previous',
      );
      assert(!incident.read);
    }
    assert.match(await by('[data-notice=episode-01]').innerText(), /повторов · 8/);
    await by('[data-notice=episode-01] [data-action=read-notice]').click();
    await by('[data-notice=episode-01]:not(.unread)').waitFor();
    assert.match(await by('[data-notice=episode-01]').innerText(), /продолжается/);
    await by('[data-notice=episode-01] [data-action=notice-open]').tap();
    await by('#service-management').waitFor();
    assert(page.url().endsWith(old));
    await action('operation-center').tap();
    await by('#operation-list:not([aria-busy])').waitFor();
    assert.match(await by('#operation-list').innerText(), /2 из 3.*нужна сверка/);
    assert.match(await by('[data-operation=pending-1]').innerText(), /Ожидает подтверждения/);
    await by('dialog [data-action=operation-center]').tap();
    await by('#operation-list:not([aria-busy])').waitFor();
    const receipt = (id) => by('[data-operation="' + id + '"]').innerText();
    assert.match(await receipt('kept'), /Обновление образа/);
    assert.match(await receipt('kept'), /Docker не подтвердил удаление всех резервных контейнеров/);
    assert.match(await receipt('earlier'), /Неизвестно, остались ли резервные контейнеры/);
    assert.match(await receipt('compose'), /Обновление образов проекта Compose/);
    assert.match(await receipt('query'), /Проверка обновлений/);
    for (const id of ['clean', 'query', 'compose'])
      assert.doesNotMatch(await receipt(id), /резервные контейнеры/i);
    await captureScreen(page, 'operations-mobile');
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    assert.deepEqual(writes, []);
    await page.keyboard.press('Escape');
    await reply(origin + '/api/v1/auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'viewer', member: 'observer', language: 'ru' },
      access_version: 6,
    }));
    const viewer = {
      role: 'viewer',
      groups: [],
      nodes: [{ id: 'local', name: 'Lab', online: true, local: true, control: true }],
      policy: {
        targets: [{ node: 'local' }],
        operations: ['node.access-log'],
        rules: [],
        mode: 'deny',
      },
    };
    await reply(origin + '/api/v1/panel/my-access', () => viewer);
    events = [
      { ...endpoint, instance: '@unknown', log_container: undefined, log_target: undefined },
    ];
    // Open the target directly on reload. A preliminary hashchange would
    // race the observer login against the previous owner's settings read.
    await page.evaluate(() => history.replaceState(null, '', '#requests'));
    await coverage(true);
    await page.reload();
    await action('request-detail').click();
    assert.match(await by('dialog').innerText(), /Нет доступа к журналам/);
    assert.doesNotMatch(await by('dialog').innerText(), /previous|today|timeout/);
    assert.equal(await by('dialog [data-action=request-logs]').count(), 0);
    assert.equal(calls.length, 2);
    // The server masks an external target when the log rule excludes it.
    // A grant for other services cannot restore that historical source.
    viewer.policy.operations.push('node.services', 'node.service-log-read');
    viewer.policy.rules.push({
      node: 'local',
      operation: 'node.service-log-read',
      resource: 'docker:private',
      mode: 'deny',
    });
    const serviceReads = [];
    await reply(node + 'services', () => {
      serviceReads.push(true);
      return { items, control: true, log_history: true };
    });
    await coverage(true);
    await page.reload();
    await action('request-detail').click();
    assert.equal(
      await by('dialog [data-action=request-logs]').count(),
      0,
      'a masked route must not offer a log lookup',
    );
    assert.match(await by('dialog').innerText(), /Нет доступа к журналам/);
    assert.deepEqual(serviceReads, []);
    assert.equal(calls.length, 2);
    events = [endpoint];
    await coverage(true);
    await page.reload();
    await action('request-detail').click();
    await action('request-logs').click();
    await by('#log-window').filter({ hasText: 'request timeout' }).waitFor();
    assert.deepEqual(serviceReads, [true]);
    assert.equal(calls.length, 3);
    assert.equal(calls.at(-1).container, old);
    console.log(
      'ok  502 historical ID, current route, restored filters, event, active episode, partial rollout and read-only recheck',
    );
    api.check();
    await coverage();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('diagnostics_browser');
