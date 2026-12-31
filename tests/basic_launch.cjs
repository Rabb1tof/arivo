// Check individual actions against the selected targets; no real commands.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function accessLaunch(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 850 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page),
    finish = await startCoverage(page, 'basic-launch');
  const by = (s) => page.locator(s);
  const base = origin + '/api/v1/';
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
  const basic = ['app-deploy', 'app-logs', 'app-backups', 'connections', 'monitoring'];
  function server(id, name, enabled, online = true) {
    return {
      id,
      name,
      version: '0.19.0-rc.1',
      local: id === 'local',
      online,
      control: true,
      broker: true,
      snapshot: {
        ts: Math.floor(Date.now() / 1000),
        host: { name, total: 1024 ** 3, capacity: 8 * 1024 ** 3, os: 'Linux', cores: 2 },
        services: {},
        free: 4 * 1024 ** 3,
        ram: 1,
        disk: 100,
        uptime: 5200,
        cpu: 8,
        load: [1, 1, 1],
        privileges: { enabled },
      },
    };
  }
  const local = server('local', 'Atlas', basic);
  const edge = server('edge', 'Vega', undefined);
  const watch = server('watch', 'Polaris', [], false);
  const rights = { local: basic, edge: [] },
    reads = [],
    writes = [];
  let installed = false,
    engine = false,
    waiting = null;
  await reply('auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'qa' },
    server_tools: true,
    access_version: 8,
  }));
  await reply('panel/nodes', () => [local, edge, watch]);
  await reply('panel/inbox', () => ({ unread: 0, items: [], decisions: 0 }));
  for (const id of ['local', 'edge']) {
    const path = 'nodes/' + id + '/';
    await reply(path + 'package-requirements', () => ({
      manager: 'apt',
      tools: [
        {
          kind: 'docker',
          required: true,
          ready: engine,
          providers: ['docker.io'],
          reason: engine ? '' : 'Docker Engine не установлен.',
          labels: engine ? {} : { reason: { key: 'server.prerequisite.docker', args: {} } },
        },
      ],
    }));
    await reply(path + 'server-permissions', async () => {
      reads.push(id);
      if (waiting) await waiting;
      return { enabled: rights[id] };
    });
    for (const name of [
      'deploy',
      'package-install',
      'backup-save',
      'backup-create',
      'backup-discard',
      'backup-verify',
      'package-refresh',
    ])
      await reply(path + name, (data) => {
        writes.push(name);
        return { ok: true };
      });
  }
  const docker = {
    name: 'docker.io',
    arch: 'amd64',
    id: 'docker.io:amd64',
    source: 'Ubuntu',
    version: '29.1',
    trusted: true,
  };
  await reply('nodes/local/package-list', () => ({
    available: true,
    choices: [docker],
    updates: [],
  }));
  await reply('nodes/local/package-install-plan', () => ({
    changes: [docker],
    blocked: [],
    services: [],
    plan: 'preview-only',
    transaction: 'checked',
    system: { kernel: '6.8' },
    download: 1024,
    space: 2048,
    start: 1750000000,
    end: 1750001800,
  }));
  const latest = {
    id: 'site:prod',
    snapshot: 'b'.repeat(64),
    created: 1770000000,
    checked: 0,
    volumes: ['data'],
    exports: [],
    bytes: 1024,
    keep_allowed: true,
  };
  await reply('auth/language', ({ language }) => ({ language }));
  await reply('nodes/local/backup-status', () => ({
    executor: true,
    installed,
    data_verification: true,
    backup_protocol: 2,
    destination: 'd'.repeat(64),
    items: installed ? [latest] : [],
    trials: [],
    instances: installed ? [{ id: latest.id, count: 1, latest: latest.created }] : [],
    total: installed ? 1 : 0,
    settings: installed
      ? { kind: 'local', keep: 3, location: '/fixture/local', namespace: 'ci' }
      : null,
  }));
  const form = by('#deploy-form');
  const field = (name) => form.locator('[name="' + name + '"]');
  const submit = form.locator('button[type=submit]');
  const locked = by('#launch-permissions');
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await go('deploy');
    await field('project').fill('internal-app');
    await field('source').fill('worker:local');
    const required = form.locator('[data-required-tools]');
    await required.waitFor();
    assert.match(await required.innerText(), /Docker Engine.*Atlas/);
    const chooseDraft = require('./draft_language.cjs');
    for (const [tag, text] of [
      ['de', 'Docker Engine ist nicht installiert.'],
      ['en', 'Docker Engine is not installed.'],
      ['ru', 'Docker Engine не установлен.'],
    ]) {
      await chooseDraft(page, tag);
      assert((await form.innerText()).includes(text));
      assert.equal(await field('source').inputValue(), 'worker:local');
      assert.deepEqual(writes, []);
    }
    const pkg = form.locator('[data-grant=packages]');
    await pkg.locator('summary').press('Enter');
    assert.match(await pkg.innerText(), /sudo arivo settings --enable packages/);
    await fit();
    await captureScreen(page, 'basic-tools');
    await form.locator('[data-action=deploy-tool]').click();
    await by('dialog [data-action=deploy-package-plan]').waitFor();
    assert(await by('dialog [data-action=deploy-package-refresh]').isDisabled());
    await by('dialog [data-action=deploy-package-plan]').click();
    await by('dialog [data-grant=packages] code').waitFor();
    assert.match(await by('dialog').innerText(), /docker.io/);
    assert.equal(await by('dialog [data-form=os-approve]').count(), 0);
    await page.keyboard.press('Escape');
    engine = true;
    await form.locator('[data-action=recheck-tools]').click();
    await required.waitFor({ state: 'detached' });
    assert.equal(await field('source').inputValue(), 'worker:local');
    assert(await submit.isEnabled());
    assert(
      await field('destination')
        .locator('[value=watch]')
        .evaluate((el) => el.disabled),
    );
    await field('expose').check();
    await locked.locator('[data-grant=network]').waitFor();
    assert.match(await locked.innerText(), /Atlas[^]*--enable network/);
    assert(await submit.isDisabled());
    await page.setViewportSize({ width: 320, height: 680 });
    await locked.scrollIntoViewIfNeeded();
    await fit();
    await captureScreen(page, 'basic-publication');
    await field('expose').uncheck();
    assert(await submit.isEnabled());
    await form.locator('.also-deploy summary').tap();
    const extra = form.locator('[name=additional][value=edge]');
    await extra.check();
    await locked.locator('[data-grant=app-deploy] code').waitFor();
    assert.deepEqual(reads.splice(0), ['edge']);
    assert.match(await locked.innerText(), /Vega[^]*--enable app-deploy/);
    assert.doesNotMatch(await locked.innerText(), /--profile all|--enable apps\b/);
    assert(await submit.isDisabled());
    await page.setViewportSize({ width: 680, height: 320 });
    await fit();
    assert.equal(await field('project').inputValue(), 'internal-app');
    // A missing second answer cannot partially update the first destination.
    rights.local = [...basic, 'network'];
    rights.edge = null;
    await locked.locator('[data-action=check-launch-rights]').tap();
    await locked
      .locator('[data-rights-result]')
      .filter({ hasText: /Vega.*подтвердить разрешения/ })
      .waitFor();
    assert.deepEqual(reads.splice(0), ['local', 'edge']);
    await extra.uncheck();
    await field('expose').check();
    await locked.locator('[data-grant=network]').waitFor();
    assert(await submit.isDisabled());
    await field('expose').uncheck();
    rights.local = basic;
    rights.edge = [];
    await extra.check();
    // A reply to a former destination must not replace the new draft's decision.
    let release;
    waiting = new Promise((resolve) => {
      release = resolve;
    });
    const sent = page.waitForRequest(base + 'nodes/local/server-permissions');
    await locked.locator('[data-action=check-launch-rights]').tap();
    await sent;
    await extra.uncheck();
    release();
    waiting = null;
    assert(await submit.isEnabled());
    await field('destination').selectOption('edge');
    await locked.locator('[data-grant=app-deploy]').waitFor();
    assert(await submit.isDisabled());
    rights.edge = basic;
    await locked.locator('[data-action=check-launch-rights]').tap();
    await form.locator('button[type=submit]:enabled').waitFor();
    assert.equal(await field('destination').inputValue(), 'edge');
    assert.equal(await field('source').inputValue(), 'worker:local');
    assert.deepEqual(reads, ['local', 'edge']);
    await page.setViewportSize({ width: 360, height: 800 });
    await go('backups/site:prod');
    await by('#view').getByText('Установите restic на этом сервере', { exact: true }).waitFor();
    assert.equal(await by('[data-action=backup-install]').count(), 0);
    await by('#view [data-grant=packages] summary').tap();
    assert.match(await by('#view').innerText(), /restic[^]*--enable packages/);
    await fit();
    installed = true;
    await go('services');
    await by('#service-rows').waitFor();
    await go('backups/site:prod');
    await by('#view [data-action=backup-start]').waitFor();
    assert(await by('#view [data-action=backup-start]').isEnabled());
    assert(await by('#view [data-action=backup-schedule]').isDisabled());
    await by('[aria-label="Почему недоступно · Копия по расписанию"]').tap();
    await by('#arivo-tooltip').filter({ hasText: '--enable backups' }).waitFor();
    await fit();
    await captureScreen(page, 'basic-copies');
    await page.keyboard.press('Escape');
    await by('#view [data-action=backup-restore]').tap();
    const recovery = by('[data-form=backup-recover]');
    await recovery.waitFor();
    for (const [tag, reason] of [
      ['de', 'zusätzliche Berechtigung'],
      ['en', 'additional permission'],
      ['ru', 'дополнительное разрешение'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await recovery.innerText()).includes(reason));
      assert.match(
        await recovery.locator('[data-grant=backups] code').innerText(),
        /--enable backups$/,
      );
      assert.equal(await recovery.locator('[name=keep]').count(), 0);
      assert(await recovery.locator('[type=submit]').isEnabled());
      assert.equal(await recovery.getAttribute('data-id'), latest.snapshot);
      await fit();
    }
    await page.keyboard.press('Escape');
    await go('project/site%3Aprod');
    await by('[data-action=backup-select-page][data-id="site:prod"]').click();
    await by('[data-backup-row][data-instance="site:prod"]').waitFor();
    assert.equal(await by('[data-change=backup-select]').inputValue(), 'site:prod');
    assert.deepEqual(writes, []);
    api.check();
    console.log(
      'ok  internal deploy, selected-server permissions, stale responses, missing component, public ports, manual vs scheduled copies',
    );
    await finish();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('basic_launch');
