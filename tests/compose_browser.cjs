// Called from the isolated Docker browser test with its real routing and view lifecycle.
const assert = require('node:assert/strict');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function composeBrowser(page, base, view, logs) {
  const before = view.items;
  const by = (s) => page.locator(s);
  const act = (name) => by('[data-action="' + name + '"]:visible').first();
  const row = (name) => by('[data-service="docker:' + name + '"]');
  const group = by('.dockerGroup');
  const ports = [
    { host: 8080, port: 53, address: '127.0.0.1', protocol: 'udp' },
    { port: 53, protocol: 'tcp' },
  ];
  const mount = {
    source: 'store',
    destination: '/db',
    write: true,
    kind: 'volume',
    key: 'a'.repeat(64),
  };
  const list = ['edge-custom', 'backend-1', 'backend-2', 'db', 'worker', 'job', 'shop-fake-1'].map(
    (name, i) => ({
      ...before[0],
      name,
      id: 'docker:' + name,
      description: 'example/app:1',
      stack: i === 6 ? '' : 'shop',
      state: i === 4 ? 'restarting' : i === 5 ? 'exited' : 'running',
      running: ![4, 5].includes(i),
      docker: {
        id: (i + 2).toString().repeat(64),
        engine: 'daemon',
        service: ['frontend', 'backend', 'backend', 'db', 'worker', 'job', ''][i],
        health: i === 2 || i === 4 ? 'unhealthy' : 'none',
        restarts: i === 4 ? 8 : 0,
        ports: i === 0 ? ports : [],
        domains: i === 0 ? ['shop.test'] : [],
        routes: i === 0 ? [{ host: 'shop.test', protocol: 'HTTPS', port: 53 }] : [],
        completion: i === 5 ? { code: 137, oom: false, at: '2026-01-01T10:00:00Z' } : null,
        mounts: [3, 5].includes(i) ? [mount] : [],
      },
    }),
  );
  const listener = {
    container_id: list[0].docker.id,
    container: 'edge-custom',
    target: 53,
    port: 8080,
    address: '127.0.0.1',
    protocol: 'udp',
    rules: [],
    local: true,
    family: 0,
  };
  await page.route(base + 'ports', (r) =>
    r.fulfill({
      json: {
        active: false,
        unknown: [],
        warnings: [],
        rules: [],
        apps: {},
        listeners: [
          listener,
          { ...listener, protocol: 'tcp' },
          { ...listener, container_id: 'b'.repeat(64), container: 'other' },
        ],
      },
    }),
  );
  await page.route(base + 'disk-overview', (r) =>
    r.fulfill({
      json: {
        checked: 1700000000,
        items: [
          { kind: 'volume', key: mount.key, used: 18 * 1024 ** 3 },
          { kind: 'volume', key: 'other-snapshot', used: 42 * 1024 ** 3 },
        ],
      },
    }),
  );
  view.items = list;
  await act('sync-services').click();
  await row('edge-custom').waitFor();
  await by('[data-action=docker-mode][data-id=groups]').click();
  const summary = group.locator(':scope > summary');
  assert.match(await summary.innerText(), /Сервисов · 5.*контейнеров · 6/);
  assert.match(await summary.innerText(), /3 из 5/);
  await summary.press('Enter');
  await row('backend-2').waitFor();
  assert.equal(await by('.dockerGroup [data-service]').count(), 6);
  assert.equal(await group.locator('[data-service="docker:shop-fake-1"]').count(), 0);
  await by('#service-query').fill('backend-2');
  assert.match(await summary.innerText(), /совпадений · 1/);
  assert.match(await summary.innerText(), /3 из 5/);
  await by('#service-query').clear();
  assert(await group.evaluate((d) => d.open));
  // No event-loop turn between expanding and searching the same group.
  await summary.evaluate((label) => {
    const box = document.querySelector('#service-query');
    const change = (text) => {
      box.value = text;
      box.dispatchEvent(new Event('input', { bubbles: true }));
    };
    label.click();
    change('backend-2');
    change('');
  });
  assert.equal(await group.evaluate((d) => d.open), false);
  await summary.evaluate((label) => {
    const box = document.querySelector('#service-query');
    label.click();
    for (const text of ['backend-2', '']) {
      box.value = text;
      box.dispatchEvent(new Event('input', { bubbles: true }));
    }
  });
  assert(await group.evaluate((d) => d.open));
  for (const [width, height] of [
    [320, 740],
    [740, 320],
    [1366, 800],
  ]) {
    await page.setViewportSize({ width, height });
    assert(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
      'width ' + width,
    );
    await captureScreen(page, 'compose-group-' + width);
    logs.length = 0;
    const target = group.locator('[data-action=role-logs][data-id="docker:backend-1"]');
    if (width === 320) await target.tap();
    else await target.click();
    await by('#live').filter({ hasText: 'Поток остановлен' }).waitFor();
    assert.deepEqual(logs.map((v) => v[0]).sort(), ['docker:backend-1', 'docker:backend-2']);
    await act('services-back').click();
    await row('backend-1').waitFor();
  }
  logs.length = 0;
  await group.locator('[data-action=role-logs][data-id="docker:edge-custom"]').click();
  await by('#log-window .line').first().waitFor();
  assert.deepEqual(logs, [['docker:edge-custom', list[0].docker.id]]);
  await act('services-back').click();
  await row('edge-custom').locator('.svcName').click();
  await act('docker-port').waitFor();
  assert.match(await by('#view').innerText(), /Внутри сети Docker/);
  assert.match(await by('#view').innerText(), /HTTPS · shop.test/);
  assert.match(await by('#view').innerText(), /127.0.0.1:8080/);
  await act('docker-port').click();
  await by('#port-rows .port-row').first().waitFor();
  assert.equal(await by('#port-rows .port-row').count(), 1);
  assert.match(await by('#port-rows').innerText(), /UDP/);
  await act('docker-return').click();
  await act('services-back').click();
  await row('job').locator('.svcName').click();
  await act('exit-logs').waitFor();
  assert.match(await by('#view').innerText(), /Причина не подтверждена/);
  await by('.dockerMount summary').click();
  assert.match(await by('#view').innerText(), /учтено томов · 1 · 18 ГиБ/);
  assert.doesNotMatch(await by('#view').innerText(), /42 ГиБ/);
  assert.match(await by('.dockerMount').innerText(), /db.*job.*завершён/);
  const window = page.waitForRequest((r) => r.url().includes('/logs/') && r.url().includes('at='));
  await act('exit-logs').click();
  const url = new URL((await window).url());
  assert.equal(url.searchParams.get('container'), list[5].docker.id);
  assert.equal(Number(url.searchParams.get('at')), Date.parse(list[5].docker.completion.at) / 1000);
  await act('services-back').click();
  await by('[data-action=docker-mode][data-id=flat]').click();
  await row('shop-fake-1').waitFor();
  await page.route(new URL('/api/v1/panel/trigger-list', base).href, (r) =>
    r.fulfill({
      json: { items: [{ name: 'watch-front', rule: { service: list[0].id, action: 'restart' } }] },
    }),
  );
  await row('edge-custom').locator('[data-action=service-menu]').click();
  await act('service-config').click();
  const access = by('dialog select[name=access]');
  assert.equal(await access.inputValue(), 'manage');
  assert.equal(await by('dialog [name=manage], dialog [name=restart]').count(), 0);
  await access.selectOption('restart');
  await by('[data-impact]').filter({ hasText: 'watch-front' }).waitFor();
  assert.match(await by('[data-impact]').innerText(), /shop.test/);
  await page.keyboard.press('Escape');
  Object.assign(list[0], { manage: false, restart: true });
  await act('sync-services').click();
  await by('[data-action=sync-services]:not([data-pending])').waitFor();
  await row('edge-custom').locator('[data-action=service-menu]').click();
  await by('dialog [data-action=restart-service]').waitFor();
  assert.equal(
    await by('dialog [data-action=service-power],dialog [data-action=check-container]').count(),
    0,
  );
  await page.keyboard.press('Escape');
  view.items = before;
  await act('sync-services').click();
  await row('frontend').waitFor();
  console.log(
    'ok  Compose roles, counts, pinned logs, mount consumers, exit and exact UDP listener',
  );
};
