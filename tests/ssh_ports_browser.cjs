// Controlled API responses for both port workflows. The real systemd and
// Fail2ban transitions run in the separate offline Ubuntu guest scripts.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const chooseInDialog = require('./dialog_language.cjs');

module.exports = async function sshPorts(browser) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 980 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'ssh-ports');
  page.setDefaultTimeout(7500);
  const by = (s) => page.locator(s);
  const act = (key) => by('[data-action="' + key + '"]:visible').first();
  const field = (key) => by('dialog [name="' + key + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const fit = () =>
    page.evaluate(() =>
      [document.documentElement, document.querySelector('dialog[open]')]
        .filter(Boolean)
        .every((e) => e.scrollWidth <= e.clientWidth + 1),
    );
  const now = Math.floor(Date.now() / 1000);
  const send = (r, json) => r.fulfill({ json });
  const source = '/etc/fail2ban/jail.d/zz-arivo-sshd.local';
  const socket = '/etc/systemd/system/ssh.socket.d/zz-example-dual-stack.conf';
  const enabled = [
    'ssh',
    'ssh-admin',
    'ssh-protection',
    'firewall',
    'ssh-terminal',
    'ssh-password',
    'linux-users',
  ];
  const settings = {
    port: 2205,
    publickey: true,
    key_only: true,
    password: false,
    root: 'prohibit-password',
    managed_keys: true,
    allow_users: [],
    deny_users: [],
    allow_groups: [],
    deny_groups: [],
  };
  const config = {
    settings,
    socket: true,
    port_editable: true,
    port_sync_supported: true,
    port_source: '/etc/ssh/sshd_config',
    socket_source: socket,
    editable: true,
    auth_controls: true,
    users: [
      {
        name: 'alex',
        admin: true,
        uid: 21001,
        allowed: true,
        verified: true,
        key: true,
        password: true,
      },
    ],
  };
  const action = 'nftables';
  const rules = { port: 22, action, service_name: true };
  const sync = {
    supported: true,
    preliminary: true,
    available: true,
    can_follow: true,
    current: 22,
    target: 2205,
    source,
    action,
  };
  const ssh_ports = { socket: true, configured: [2205], listening: [2205] };
  const status = {
    installed: true,
    running: true,
    journal: true,
    jails: ['sshd'],
    rules,
    ssh_ports,
    port_status: 'mismatch',
    port_sync: sync,
    blocked: [],
    blocked_known: true,
    writable: false,
  };
  const log = [],
    writes = [],
    plans = [];
  let wrong = true,
    disconnected = true,
    wrongSocket = true;
  const jailPlan = {
    action: 'sync-port',
    prepared: now,
    plan: 'a'.repeat(64),
    jail: 'sshd',
    before: 22,
    port: 2205,
    source,
    method: action,
    impact: 'Изменится только правило Fail2ban. Настройки OpenSSH сохранятся.',
  };
  let reads = 0;
  let terminalStarts = 0;
  let release;
  const delayed = new Promise((resolve) => {
    release = resolve;
  });
  try {
    await page.route(origin + '/api/v1/panel/nodes', async (r) =>
      send(
        r,
        ['local', 'edge'].map((id) => ({
          id,
          online: true,
          control: true,
          local: id === 'local',
          name: id,
          version: '0.20.0-rc.3',
          snapshot: {
            ts: now,
            host: {
              name: id + '.example.test',
              os: 'Linux',
              cores: 2,
              total: 2 ** 31,
              capacity: 2 ** 35,
            },
            services: {},
            privileges: { enabled },
          },
        })),
      ),
    );
    await page.route(origin + '/api/v1/auth/language', (r) => send(r, r.request().postDataJSON()));
    await page.route(origin + '/api/v1/nodes/*/security', (r) => {
      log.push(r.request().url().split('/').at(-2));
      return send(r, { items: [], sources: true });
    });
    await page.route(origin + '/api/v1/panel/ssh-alerts', (r) =>
      send(r, { settings: { enabled: true } }),
    );
    await page.route(origin + '/api/v1/nodes/edge/ssh-*', async (r) => {
      const op = r.request().url().split('/').at(-1);
      if (op === 'ssh-terminal-open') terminalStarts++;
      const body = r.request().postDataJSON();
      if (op.endsWith('-apply')) writes.push({ op, body });
      if (op.endsWith('-plan')) plans.push({ op, body });
      switch (op) {
        case 'ssh-users':
          return send(r, {
            users: [{ user: 'alex', uid: 21001, login: true, shell: '/bin/bash' }],
            sessions: [],
          });
        case 'ssh-config':
          return send(r, config);
        case 'ssh-admin-access':
          return send(r, {
            user: 'alex',
            uid: 21001,
            terminal: { managed: true, password: true },
            login: true,
            shell: '/bin/bash',
            managed: true,
            key_management: true,
            original: [],
            keys: [],
            grants: [],
            sessions: [],
            history: [],
            ssh_sessions: [
              {
                session: 'c1',
                identity: 'test',
                started: now,
                tty: 'pts/2',
                remote: '192.0.2.2',
                terminable: true,
              },
            ],
          });
        case 'ssh-protection':
          reads++;
          if (reads === 1) await delayed;
          return send(r, status);
        case 'ssh-protection-plan':
          return send(r, { ...jailPlan, port: wrong ? 2222 : 2205 });
        case 'ssh-protection-apply':
          if (disconnected) return r.abort();
          Object.assign(sync, { current: 2205, available: false });
          Object.assign(rules, { port: 2205, service_name: false });
          Object.assign(status, { port_status: 'match', writable: true });
          return send(r, { ...jailPlan, applied: true });
        case 'ssh-config-plan': {
          const port = body.changes.port;
          return send(r, {
            plan: 'b'.repeat(64),
            before: settings,
            after: { ...settings, port },
            changes: ['OpenSSH · 2205 → ' + port],
            verify_user: 'alex',
            verify_password: false,
            port_change: {
              source: config.port_source,
              socket: true,
              socket_source: wrongSocket ? '/tmp/unexpected.conf' : socket,
              port,
              manual_firewall: true,
              ...(body.sync_protection
                ? { protection: { source, action, before: 2205, port } }
                : {}),
            },
          });
        }
        case 'ssh-config-apply': {
          const port = body.changes.port;
          config.pending = {
            ticket: 'trial',
            kind: 'config',
            verified: false,
            seconds_left: 175,
            verify_user: 'alex',
            summary: 'OpenSSH · 2205 → ' + port,
            protection: { source, action, before: 2205, port },
          };
          settings.port = port;
          return send(r, config);
        }
        default:
          return r.fallback();
      }
    });
    await page.goto(origin + '/#security/edge');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('#security-list').waitFor();
    assert.deepEqual(log, ['edge']);
    assert.equal(await by('#source-select').inputValue(), 'ssh');
    await page.goto(origin + '/#security/inaccessible');
    await by('#view').filter({ hasText: 'недоступен этому аккаунту' }).waitFor();
    assert.deepEqual(log, ['edge']);
    await page.goto(origin + '/#ssh-users');
    await act('ssh-policy').press('Enter');
    await field('port').fill('2307');
    await by('dialog [data-ssh-follow]').filter({ hasText: 'Проверяем' }).waitFor();
    assert.equal(await field('sync').count(), 0);
    release();
    await field('sync').waitFor();
    assert.equal(await field('port').inputValue(), '2307');
    assert.equal(await field('sync').isChecked(), false);
    await page.keyboard.press('Escape');
    await act('ssh-protection-fix').waitFor();
    assert.match(await act('ssh-protection-fix').innerText(), /Проверить/);
    assert.match(await by('#ssh-ports').innerText(), /ssh\.socket[\s\S]+2205[\s\S]+22 · ssh\/tcp/);
    assert.equal(reads, 1);
    assert.deepEqual(writes, []);
    await captureScreen(page, 'ssh-ports-review');
    await act('ssh-protection-fix').press('Enter');
    await page.waitForFunction(
      () => !!document.querySelector('[data-action="ssh-protection-fix"]:enabled'),
    );
    assert.equal(await field('verified').count(), 0);
    assert.deepEqual(plans.at(-1).body, { action: 'sync-port' });
    wrong = false;
    await act('ssh-protection-open').click();
    await act('ssh-protection-correct').click();
    await field('verified').waitFor();
    assert.match(await by('dialog').innerText(), /22 → 2205/);
    await submit();
    assert.deepEqual(writes, []);
    await field('verified').check();
    await submit();
    await by('dialog').waitFor({ state: 'hidden' });
    await by('#ssh-ports').filter({ hasText: 'Блокировки могут' }).waitFor();
    await by('body').filter({ hasText: 'Результат не подтверждён' }).waitFor();
    assert.equal(writes.length, 1);
    assert.equal(reads, 3);
    disconnected = false;
    await act('ssh-protection-fix').click();
    await field('verified').check();
    await submit();
    await by('#ssh-ports').filter({ hasText: 'Порты входа и правила совпадают' }).waitFor();
    assert.equal(writes.length, 2);
    assert.equal(writes[1].body.plan, jailPlan.plan);
    assert(writes[1].body.verified_access && writes[1].body.confirm && writes[1].body.request_id);
    assert(!('port' in writes[1].body));
    assert.notEqual(writes[0].body.request_id, writes[1].body.request_id);
    await act('ssh-port').press('Enter');
    assert.equal(await field('password').count(), 0);
    assert.equal(await field('sync').isVisible(), false);
    await field('port').fill('2267');
    assert(!(await field('sync').isChecked()));
    await submit();
    await by('dialog')
      .filter({ hasText: /изменил|проверку|изменени/i })
      .waitFor();
    assert.equal(plans.at(-1).body.sync_protection, undefined);
    assert.equal(await field('keep').count(), 0);
    wrongSocket = false;
    await field('sync').check();
    await submit();
    await field('network').waitFor();
    assert.deepEqual(plans.at(-1).body, {
      verify_user: 'alex',
      changes: { port: 2267 },
      sync_protection: true,
    });
    assert.match(await by('dialog').innerText(), /Fail2ban · sshd · TCP 2205 → 2267/);
    assert.match(await by('dialog').innerText(), /zz-arivo-sshd\.local/);
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await chooseInDialog(page, 'de');
    assert(await fit());
    await captureScreen(page, 'ssh-ports-review-de-320');
    await field('network').check();
    await field('keep').check();
    await submit();
    await by('#ssh-pending').waitFor();
    assert(await fit());
    assert.match(await by('#ssh-pending').innerText(), /2205 → 2267/);
    assert(await act('ssh-accept').isDisabled());
    assert.equal(writes.length, 3);
    assert(writes.at(-1).body.sync_protection && writes.at(-1).body.verified_network);
    assert.deepEqual(writes.at(-1).body.changes, { port: 2267 });
    assert.equal(await act('ssh-protection-fix').count(), 0);
    assert.equal(reads, 4);
    await act('ssh-journal').click();
    await by('#security-list').waitFor();
    assert.deepEqual(log, ['edge', 'edge']);
    const recovering = {
      protection_recovery: true,
      protection_recovery_kind: 'standalone',
      reason: 'Fail2ban recovery still pending',
    };
    Object.assign(config, recovering, {
      pending: null,
      can_draft: false,
      editable: false,
      port_editable: false,
    });
    Object.assign(status, recovering, {
      port_status: 'mismatch',
      writable: false,
      can_unban: false,
    });
    Object.assign(sync, { available: false, can_follow: false });
    Object.assign(settings, { key_only: false, password: true });
    await page.goto(origin + '/#ssh-users');
    await by('#ssh-ports').filter({ hasText: recovering.reason }).waitFor();
    assert.equal(await act('ssh-access-start').count(), 0);
    assert.equal(await act('ssh-protection-fix').count(), 0);
    assert(await act('ssh-port').isDisabled());
    await act('ssh-protection-open').click();
    await by('dialog').filter({ hasText: recovering.reason }).waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /Bestätigen Sie zuerst/);
    await page.keyboard.press('Escape');
    await act('ssh-user').click();
    await by('#ssh-access').waitFor();
    for (const name of ['ssh-grant', 'ssh-new-key', 'ssh-session-end', 'ssh-revoke', 'ssh-accept'])
      assert.equal(await act(name).count(), 0, name);
    assert(await act('ssh-terminal').isEnabled());
    await act('ssh-terminal').press('Enter');
    await by('dialog [data-terminal-help]').filter({ hasText: recovering.reason }).waitFor();
    assert.equal(await by('dialog [data-ssh-command]').count(), 1);
    for (const selector of [
      '[name=confirmed]',
      '[data-action=ssh-new-key]',
      '[data-action=ssh-password]',
    ])
      assert.equal(await by('dialog ' + selector).count(), 0);
    assert.equal(terminalStarts, 0);
    assert.equal(writes.length, 3);
    api.check();
    await hits();
    console.log(
      'ok  SSH event links, verified port correction, lost reply, explicit coupled trial and socket drift',
    );
  } finally {
    release();
    await page.close();
  }
};
