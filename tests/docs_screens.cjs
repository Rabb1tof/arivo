// Optional, reproducible documentation images. The UI is served from this
// checkout. All server data, activity and application names are local examples.
const { chromium } = require('playwright');
const { fixture, origin } = require('./control_fixture.cjs');
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const release = fs
  .readFileSync(path.join(__dirname, '../Cargo.toml'), 'utf8')
  .match(/^version = "([^"]+)"\r?$/m)?.[1];
assert.ok(release, 'Expected the package version in Cargo.toml');
const out = process.env.ARIVO_TEST_SCREENS;
if (!out) throw Error('Set ARIVO_TEST_SCREENS to a temporary output directory');
fs.mkdirSync(out, { recursive: true });

async function capture(browser, dpr) {
  const page = await browser.newPage({
    viewport: { width: 1440, height: 1090 },
    deviceScaleFactor: dpr,
    locale: 'ru-RU',
    timezoneId: 'Europe/Moscow',
  });
  page.setDefaultTimeout(11000);
  const api = await fixture(page);
  api.upgrade(release);
  const now = Math.floor(Date.now() / 1000);
  const GiB = 1024 ** 3;
  const host = {
    name: 'atlas.example',
    os: 'Ubuntu 24.04 LTS',
    cores: 4,
    total: 8 * GiB,
    capacity: 120 * GiB,
    interface: 'ens3',
  };
  const snapshot = {
    host,
    ts: now,
    cpu: 12.7,
    uptime: 1321088,
    ram: 2.86 * GiB,
    disk: 36.4 * GiB,
    free: 83.6 * GiB,
    load: [0.32, 0.37, 0.45],
    rx: 4.7 * 125000,
    tx: 1.9 * 125000,
    services: {},
    privileges: {
      enabled: [
        'apps',
        'ssh',
        'ssh-admin',
        'linux-users',
        'services',
        'updates',
        'logs',
        'packages',
        'backups',
        'network',
        'clients',
        'connections',
      ],
    },
  };
  const server = {
    id: 'local',
    name: host.name,
    online: true,
    control: true,
    local: true,
    updates: true,
    version: release,
    snapshot,
  };
  const services = [
    ['portal', 'v2.4.0', 'www.example.com'],
    ['api', 'v1.6.1', 'api.example.com'],
    ['status', 'v1.2.0', 'status.example.com'],
  ];
  const apps = services.map(([project, version, domain], index) => {
    const target = 'docker:' + project;
    snapshot.services[target] = {
      cpu: [3.8, 2.4, 0.4][index],
      ram: [312, 196, 85][index] * 1024 ** 2,
    };
    return {
      project,
      version,
      domains: [domain],
      port: 8080,
      instance: 'prod',
      id: project + ':prod',
      method: index ? 'docker' : 'compose',
      paths: [],
      variables: [],
      runtime: { targets: [target], running: true, changed: now - 600, primary: target },
    };
  });
  const samples = Array.from({ length: 180 }, (_, i) => ({
    ts: now - 3600 + i * 20,
    step: 20,
    cpu:
      10 +
      Math.sin(i / 8) * 4 +
      Math.cos(i / 2) * 2 +
      Math.abs(Math.sin(i * 0.65)) * 4 +
      (i % 43 < 3 ? 13 : 0),
    ram: (2.65 + i / 850 + 0.09 * Math.sin(i / 5) + 0.07 * Math.cos(i / 3)) * GiB,
    disk: (35.9 + i / 380 + Math.floor(i / 35) * 0.015) * GiB,
    rx: (3 + Math.sin(i / 3) + 1.4 * Math.cos(i / 13) + 2 * Math.abs(Math.sin(i / 9))) * 125000,
    tx: (1.8 + Math.cos(i / 12) + 0.4 * Math.sin(i / 2)) * 125000,
  }));
  function response(name, json) {
    return page.route(origin + '/api/v1/' + name, (route) => route.fulfill({ json }));
  }
  await response('auth/status', {
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'alex', language: 'ru' },
    server_tools: true,
    access_version: 8,
  });
  await response('auth/handoff', {
    owner: 'alex',
    language: 'ru',
    token: 'a'.repeat(43),
    server_tools: true,
    access_version: 8,
  });
  await response('panel/nodes', [server]);
  await response('panel/probe-list', { items: [] });
  await response('panel/inbox', { messages: [], items: [], count: 0 });
  await response('panel/fleet-status', {
    listening: false,
    port: null,
    local_only: false,
    servers: 0,
    invitations: 0,
    online: 0,
    revision: 'demo',
  });
  await response('nodes/local/overview', snapshot);
  await response('nodes/local/history', samples);
  await response('nodes/local/projects', apps);
  await response('nodes/local/security-summary', { accepted: 3, denied: 0 });
  await response('nodes/local/events', [
    { kind: 'deploy', ts: now - 600, message: 'Приложение portal обновлено' },
  ]);
  await page.route(origin + '/api/v1/nodes/local/stream*', (r) =>
    r.fulfill({
      contentType: 'text/event-stream',
      body: 'data: ' + JSON.stringify(snapshot) + '\n\n',
    }),
  );
  await page.addInitScript(() =>
    localStorage.setItem(
      'arivo-appearance',
      JSON.stringify({ images: { local: { image: 8, fit: 'cover' } } }),
    ),
  );
  await page.goto(origin + '/#overview');
  await page.locator('[data-form=handoff] [name=code]').fill('transition');
  await page.locator('[data-form=handoff] [type=submit]').click();
  await page.locator('img#scene.landscape').waitFor();
  await page.locator('#home-projects tr[data-id="portal:prod"]').waitFor();
  const shot = async (name) => {
    assert.equal(await page.locator('html').getAttribute('lang'), 'ru');
    await page.mouse.move(1, 1);
    await page.evaluate(() => document.fonts.ready);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    await page.screenshot({ path: path.join(out, name + '.png'), animations: 'disabled' });
  };
  if (dpr === 1) await shot('overview');
  await page.setViewportSize({ width: 2560, height: 1440 });
  const metrics = await page.locator('img#scene.landscape').evaluate((img) => ({
    width: img.clientWidth,
    natural: img.naturalWidth,
    frame: img.parentElement.clientWidth,
  }));
  assert.equal(metrics.natural, 1254);
  assert.equal(metrics.width, 1254);
  assert.ok(metrics.frame > 2100);
  await page.locator('.hero').screenshot({ path: path.join(out, 'panorama-2k-' + dpr + '.png') });
  if (dpr === 1) {
    await page.setViewportSize({ width: 390, height: 844 });
    await shot('overview-mobile');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator('#side [data-id=nodes]').click();
    await page.locator('#agent-connection summary').click();
    await page.locator('#agent-connection dd').filter({ hasText: 'Приём выключен' }).waitFor();
    await shot('servers');
  }
  api.check();
  console.log('ok  documentation assets, DPR ' + dpr, metrics);
  await page.close();
}
(async () => {
  const browser = await chromium.launch();
  try {
    for (const dpr of [1, 1.5]) await capture(browser, dpr);
  } finally {
    await browser.close();
  }
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
