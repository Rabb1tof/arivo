// Read-only controls and emergency cancellation must remain usable after
// a local administrator removes write permissions. No command leaves this page.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function accessSystem(browser) {
  const page = await browser.newPage({
    viewport: { width: 1440, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page),
    finish = await startCoverage(page, 'basic-system');
  const by = (s) => page.locator(s);
  const base = origin + '/api/v1/',
    local = 'nodes/local/';
  const reply = (url, fn) =>
    page.route(base + url, async (r) =>
      r.fulfill({ json: await fn(r.request().postDataJSON() || {}) }),
    );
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
  const go = (hash) => page.goto(origin + '/#' + hash);
  const act = (key) => by('[data-action="' + key + '"]:visible').first();
  const now = Math.floor(Date.now() / 1000);
  const node = {
    id: 'local',
    name: 'Atlas',
    version: '0.19.0-rc.1',
    local: true,
    online: true,
    control: true,
    broker: true,
    snapshot: {
      ts: now,
      host: { name: 'Atlas', total: 1024 ** 3, capacity: 8 * 1024 ** 3, os: 'Linux', cores: 2 },
      services: {},
      free: 4 * 1024 ** 3,
      ram: 1,
      disk: 100,
      uptime: 5200,
      cpu: 8,
      load: [1, 1, 1],
      privileges: {
        enabled: ['app-deploy', 'app-logs', 'app-backups', 'connections', 'monitoring'],
        schema: 4,
      },
    },
  };
  const writes = [];
  let trial = true,
    fw = true,
    busy = true;
  await reply('auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'qa', language: 'ru' },
    server_tools: true,
    access_version: 6,
  }));
  await reply('auth/language', (request) => request);
  await reply('panel/nodes', () => [node]);
  await reply('panel/inbox', () => ({ unread: 0, items: [], decisions: 0 }));
  await reply(local + 'ssh-users', () => ({ users: [], sessions: [] }));
  await reply(local + 'ports', () => ({
    active: true,
    default: 'deny',
    ipv6: true,
    reason: '',
    warnings: [],
    unknown: [],
    listeners: [],
    rules: [],
    apps: {},
    time: now,
    pending: fw ? { kind: 'ports', ticket: 'rule', summary: 'SSH', deadline: now + 150 } : null,
  }));
  await reply(local + 'ports-cancel', (data) => {
    assert.equal(data.ticket, 'rule');
    writes.push('ports-cancel');
    fw = false;
    return { ok: true };
  });
  await reply(local + 'proxy', () => ({
    managed: true,
    engine: 'caddy',
    running: true,
    sites: [],
    routes: [],
    conflicts: [],
    time: now,
    trial: trial ? 'traefik' : null,
    pending: trial ? { kind: 'proxy', ticket: 'gateway', deadline: now + 150 } : null,
  }));
  await reply(local + 'proxy-cancel', (data) => {
    assert.equal(data.ticket, 'gateway');
    writes.push('proxy-cancel');
    trial = false;
    return { summary: 'reverted' };
  });
  await reply(local + 'package-list', () => ({
    available: true,
    manager: 'apt',
    choices: [],
    updates: [],
    refreshed: now,
    system: { kernel: '6.8', checked: now },
    pending: busy ? { packages: ['tool'], start: now + 100, end: now + 400, id: 'window' } : null,
  }));
  await reply(local + 'disk-overview', () => ({ checked: 0, items: [], warnings: [] }));
  for (const name of [
    'proxy-confirm',
    'proxy-apply',
    'ports-apply',
    'ports-confirm',
    'server-reboot',
    'package-refresh',
    'cleanup-run',
    'package-cancel',
  ]) {
    await reply(local + name, () => {
      writes.push(name);
      return { ok: true };
    });
  }
  async function verify(key) {
    // A previous page can still display a different reason during navigation.
    const note = by(
      '#view:not([aria-busy]) [data-reason=policy][data-grant="' + key + '"]',
    ).first();
    await note.waitFor();
    if (!(await note.evaluate((el) => el.open))) await note.locator('summary').press('Enter');
    await note.locator('code').waitFor();
    assert.match(await note.innerText(), /Atlas/);
    assert.equal(await note.locator('code').innerText(), 'sudo arivo settings --enable ' + key);
  }
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await by('.quick-actions summary').click();
    assert(await act('find-linux-key').isDisabled());
    assert(await act('deploy-key').isEnabled());
    await by('[aria-label="Почему недоступно · Ключ пользователя Linux"]').focus();
    await by('#arivo-tooltip').filter({ hasText: '--enable ssh-admin' }).waitFor();
    await go('settings');
    const permissions = by('.server-rights');
    await permissions.locator(':scope > summary').click();
    const blocked = permissions.locator('[data-grant=ssh-admin]');
    await blocked.locator('summary').click();
    for (const [tag, summary, detail] of [
      ['de', 'Basisprofil', 'SSH-Einstellungen'],
      ['en', 'Basic profile', 'SSH settings'],
      ['ru', 'Базовый профиль', 'Настройки SSH'],
    ]) {
      await act('account-language').click();
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      assert((await permissions.locator(':scope > summary').innerText()).includes(summary));
      assert((await blocked.locator('summary').innerText()).includes(detail));
      assert.equal(
        await blocked.locator('code').innerText(),
        'sudo arivo settings --enable ssh-admin',
      );
      assert(await blocked.evaluate((el) => el.open));
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await fit();
      await blocked.evaluate((el) => el.scrollIntoView({ block: 'center' }));
      assert.notEqual(
        await blocked.locator('code').evaluate((el) => getComputedStyle(el).hyphens),
        'auto',
      );
      await captureScreen(page, 'basic-reason-' + tag + '-320');
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 1440, height: 840 });
    }
    assert.deepEqual(writes, []);
    await go('ssh-users');
    await verify('ssh-admin');
    await verify('ssh');
    assert.match(await by('#ssh-page').innerText(), /--enable ssh-protection/);
    assert.equal(await by('[data-action=ssh-policy]').count(), 0);
    await page.setViewportSize({ width: 320, height: 680 });
    await fit();
    await by('#ssh-page [data-grant=ssh-admin]').scrollIntoViewIfNeeded();
    await captureScreen(page, 'basic-ssh-reasons');
    await go('ports');
    await verify('firewall');
    assert(await act('ports-confirm').isDisabled());
    await act('ports-cancel').tap();
    await by('.port-pending').waitFor({ state: 'detached' });
    assert.equal(await act('port-open').count(), 0);
    assert(await act('port-check').isEnabled());
    await verify('firewall');
    await fit();
    await page.setViewportSize({ width: 680, height: 320 });
    await go('proxy');
    await verify('network');
    assert.equal(await act('keep-switch').count(), 0);
    await act('undo-switch').tap();
    await by('.proxy-pending').waitFor({ state: 'detached' });
    await by('.gateway-main').waitFor();
    assert.equal(await by('[data-action=choose-proxy]:enabled').count(), 0);
    await fit();
    await page.setViewportSize({ width: 390, height: 844 });
    await go('updates/system');
    await verify('packages');
    assert(await act('package-sync').isDisabled());
    assert(await act('reboot-review').isDisabled());
    await by('[data-grant=reboot][data-reason=busy] summary').tap();
    assert.match(await by('[data-grant=reboot]').innerText(), /запланированное обновление/);
    await fit();
    await captureScreen(page, 'basic-busy-os');
    busy = false;
    await go('components/install');
    await verify('reboot');
    await go('cleanup');
    await act('preview-clean').tap();
    await by('dialog [data-grant=cleanup]').waitFor();
    assert.equal(await by('dialog [data-action=remove-files]').count(), 0);
    await page.keyboard.press('Escape');
    assert.deepEqual(writes, ['ports-cancel', 'proxy-cancel']);
    await page.setViewportSize({ width: 1440, height: 840 });
    node.online = false;
    await finish(true);
    await page.reload();
    await by('#view [data-reason=offline]').first().waitFor();
    assert.doesNotMatch(await by('#view [data-reason=offline]').first().textContent(), /--enable/);
    await fit();
    api.check();
    console.log(
      'ok  readable plans, blocked system changes, offline and busy causes, network recovery after revoked permission',
    );
    await finish();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('basic_system');
