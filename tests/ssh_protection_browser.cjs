// HTTPS owner; every network request is intercepted by control_fixture.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const chooseInDialog = require('./dialog_language.cjs');
module.exports = async function sshProtectionControls(browser) {
  const page = await browser.newPage({
    viewport: { width: 375, height: 815 },
    locale: 'ru-RU',
    timezoneId: 'Europe/Moscow',
    hasTouch: true,
  });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'ssh-protection-controls');
  page.setDefaultTimeout(7500);
  const by = (s) => page.locator(s);
  const act = (action) => by('[data-action="' + action + '"]:visible').first();
  const field = (key) => by('dialog [name="' + key + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const send = (route, json) => route.fulfill({ json });
  const now = Math.floor(Date.now() / 1000);
  const server = {
    id: 'local',
    name: 'Lab',
    online: true,
    control: true,
    local: true,
    version: '0.18.0-rc.1',
    snapshot: {
      ts: now,
      host: {
        name: 'lab.test',
        os: 'Linux',
        cores: 2,
        total: 2 * 1024 ** 3,
        capacity: 16 * 1024 ** 3,
      },
      cpu: 10,
      ram: 512 * 1024 ** 2,
      disk: 4 * 1024 ** 3,
      free: 12 * 1024 ** 3,
      services: {},
      privileges: {
        enabled: ['ssh', 'ssh-admin', 'ssh-protection', 'packages'],
        review: false,
      },
    },
  };
  const settings = {
    enabled: false,
    new_ip: true,
    root: true,
    failures: true,
    expiry: true,
    external: false,
  };
  const prefs = { revision: 'before', settings, routes: 1, checked: 0 };
  const fleet = [server];
  const edge = {
    node: 'edge',
    revision: 'edge-0',
    routes: 0,
    settings: { ...settings },
    checked: 0,
  };
  const offline = {
    ...edge,
    node: 'offline',
    revision: 'offline-0',
    settings: { ...settings, enabled: true, all_logins: false },
  };
  const saves = [];
  let delay, release, finishPoll;
  const state = {
    installed: false,
    running: false,
    jails: [],
    journal: false,
    writable: false,
    blocked: [],
    reason: 'Fail2ban не установлен',
  };
  const changes = [];
  let opened = 0;
  let plan;
  try {
    await page.clock.install();
    let latest = 10;
    const notice = {
      node: 'local',
      kind: 'security',
      created: Date.UTC(2026, 11, 28, 14, 38, 10) / 1000,
      read: false,
      destination: 'ssh-users',
    };
    await page.route(origin + '/api/v1/panel/inbox', (r) =>
      send(r, {
        decisions: 0,
        unread: 2,
        latest_event: latest,
        ...(!r.request().postDataJSON().summary && {
          ssh_watches: {
            local: { ...prefs.settings, checked: prefs.checked, journal: true, keys: true },
            ...(edge.checked
              ? { edge: { ...edge.settings, checked: edge.checked, journal: true } }
              : {}),
            offline: { ...offline.settings, unavailable: true },
          },
        }),
        poll_after_seconds: 5,
        items: [
          {
            ...notice,
            id: 'event-' + latest,
            title: 'SSH · 2026-12-28 14:37:05 UTC · Вход root · 192.0.2.10',
          },
          {
            ...notice,
            id: 'event-8',
            title: 'SSH · 2026-12-29 08:42 UTC · Срок ключа пользователя operator истекает',
            read: true,
          },
          {
            ...notice,
            id: 'event-9',
            title: 'SSH · Lab · 2026-12-28 14:36 UTC · Вход root · 192.0.2.11',
          },
        ],
      }),
    );
    const owner = { owner: 'qa', language: 'ru' };
    await page.route(origin + '/api/v1/auth/language', (r) => {
      owner.language = r.request().postDataJSON().language;
      return send(r, { language: owner.language });
    });
    await page.route(origin + '/api/v1/auth/status', (r) =>
      send(r, {
        registered: true,
        password: true,
        handoff: true,
        access_version: 8,
        server_tools: true,
        session: owner,
      }),
    );
    await page.route(origin + '/api/v1/auth/handoff', (r) =>
      send(r, {
        ...owner,
        token: 's'.repeat(43),
        server_tools: true,
        access_version: 8,
      }),
    );
    await page.route(origin + '/api/v1/panel/nodes', (r) => send(r, fleet));
    await page.route(origin + '/api/v1/panel/probe-list', (r) => send(r, { items: [] }));
    await page.route(origin + '/api/v1/nodes/local/ssh-users', (r) =>
      send(r, {
        managed: true,
        sessions: [],
        users: [{ user: 'operator', uid: 1005, login: true, shell: '/bin/bash', managed: true }],
      }),
    );
    await page.route(origin + '/api/v1/nodes/local/ssh-config', (r) =>
      send(r, {
        users: [],
        editable: false,
        settings: { port: 22, password: false, root: 'no', managed_keys: true, mfa: false },
      }),
    );
    await page.route(origin + '/api/v1/panel/ssh-alerts', async (r) => {
      const { node } = r.request().postDataJSON();
      assert(['local', 'edge', 'offline'].includes(node));
      if (node === 'offline') return send(r, offline);
      if (node === 'edge' && delay) await delay;
      return send(r, node === 'edge' ? edge : prefs);
    });
    await page.route(origin + '/api/v1/panel/ssh-alerts-save', (r) => {
      const body = r.request().postDataJSON();
      saves.push(body.node);
      if (body.node === 'offline') {
        assert.equal(body.revision, offline.revision);
        assert(body.confirm);
        assert.deepEqual(body.settings, { ...offline.settings, enabled: false });
        offline.settings = body.settings;
        return send(r, offline);
      }
      if (body.node === 'edge') {
        assert.equal(body.revision, edge.revision);
        assert(
          body.confirm &&
            body.settings.all_logins &&
            body.settings.enabled &&
            !body.settings.external,
        );
        Object.assign(edge, { settings: body.settings, revision: 'edge-1', checked: now });
        return send(r, edge);
      }
      assert.equal(body.node, 'local');
      assert.equal(body.revision, prefs.revision);
      assert(
        body.confirm && body.settings.all_logins && body.settings.enabled && body.settings.external,
      );
      Object.assign(prefs, { settings: body.settings, revision: 'after', checked: now });
      return send(r, prefs);
    });
    await page.route(origin + '/api/v1/nodes/local/package-install-plan', (r) => {
      assert.equal(r.request().postDataJSON().component, 'fail2ban');
      return send(r, {
        plan: 'test',
        start: now,
        end: now + 120,
        blocked: [],
        changes: [
          { name: 'fail2ban', arch: 'all', version: '1.0', source: 'fixture', trusted: true },
        ],
        services: [],
        system: { kernel: 'fixture' },
        download: 1024,
        space: 2048,
      });
    });
    await page.route(origin + '/api/v1/nodes/local/ssh-protection', (r) => {
      opened++;
      return send(r, state);
    });
    await page.route(origin + '/api/v1/nodes/local/ssh-protection-plan', (r) => {
      const body = r.request().postDataJSON();
      assert(!body.caller_ip && !body.confirm);
      plan = {
        ...body,
        plan: 'checked-' + body.action,
        port: 22,
        prepared: now,
        before: 5,
        impact: 'Проверьте независимый доступ к TCP-порту 22.',
        labels: {
          impact: {
            key: 'server.ssh_jail.' + body.action,
            args: body.action === 'ban' ? { port: '22', seconds: 600 } : {},
          },
        },
      };
      return send(r, plan);
    });
    await page.route(origin + '/api/v1/nodes/local/ssh-protection-apply', (r) => {
      const body = r.request().postDataJSON();
      assert(body.confirm && body.verified_access && body.request_id);
      assert.equal(body.plan, plan.plan);
      assert.equal(body.action, plan.action);
      assert.equal(body.ip, plan.ip);
      if (body.action === 'rule') {
        assert.equal(body.field, 'maxretry');
        assert.equal(body.value, 4);
      }
      changes.push(body.action);
      return send(r, { applied: true });
    });
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await page.goto(origin + '/#ssh-users');
    await act('ssh-protection-open').waitFor();
    assert.equal(opened, 0);
    await act('ssh-alert-direct').press('Enter');
    await field('enabled').waitFor();
    assert(await field('all_logins').isDisabled());
    await page.keyboard.press('Escape');
    assert.equal(opened, 0);
    assert.deepEqual(saves, []);
    await act('ssh-protection-open').click();
    await act('ssh-install-component').waitFor();
    assert.equal(await act('ssh-install-component').getAttribute('data-id'), 'fail2ban');
    await act('ssh-install-component').click();
    await by('dialog [data-form=os-approve]').waitFor();
    assert.match(await by('dialog').innerText(), /могут указывать порт 22/);
    await page.keyboard.press('Escape');
    await act('ssh-protection-open').click();
    await act('ssh-install-component').waitFor();
    assert.equal(await act('ssh-ban-edit').count(), 0);
    await act('ssh-alert-edit').click();
    await field('enabled').check();
    await field('all_logins').check();
    await field('external').check();
    await submit();
    await by('dialog').getByText('В панели и интеграциях').waitFor();
    Object.assign(state, {
      installed: true,
      running: true,
      journal: true,
      jails: ['sshd'],
      reason: 'Неизвестный формат. Доступна только диагностика.',
      blocked: [
        { ip: '192.0.2.19', until: '2026-12-28 11:10:00', seconds: 600, recent_failures: 6 },
      ],
      rules: {
        port: 22,
        maxretry: 5,
        findtime: 600,
        bantime: 600,
        action: 'iptables-multiport',
        ignored: ['127.0.0.0/8'],
      },
    });
    await act('ssh-protection-reload').click();
    await by('dialog')
      .getByText(/только диагностика/)
      .waitFor();
    assert.equal(await act('ssh-unban-edit').count(), 0);
    // Older agents can report a writable jail on 22 but supply no evidence
    // of a matching listener, even if the SSH configuration also says 22.
    Object.assign(state, { writable: true, reason: '' });
    await act('ssh-protection-reload').click();
    await act('ssh-unban-edit').waitFor();
    assert.match(await by('dialog').innerText(), /Обновите агент и исполнитель/);
    assert.equal(await act('ssh-ban-edit').count(), 0, 'old agent has no listener proof');
    assert.equal(await by('dialog [data-action=ssh-rule-edit]').count(), 0);
    // A conflicting reading must not be presented as a verified match.
    Object.assign(state, {
      ssh_ports: { configured: [22], listening: [2205], socket: true },
      port_status: 'match',
    });
    await act('ssh-protection-reload').click();
    await by('dialog').getByText('2205', { exact: true }).waitFor();
    await by('dialog')
      .getByText(/Защита порта входа не подтверждена/)
      .waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /Порты входа и правила совпадают/);
    assert.equal(await act('ssh-ban-edit').count(), 0);
    assert.equal(await by('dialog [data-action=ssh-rule-edit]').count(), 0);
    assert.equal(await act('ssh-unban-edit').count(), 1);
    assert.deepEqual(changes, []);
    delete state.port_status;
    delete state.ssh_ports;
    state.writable = false;
    const denied = state.blocked;
    Object.assign(state, {
      blocked_known: true,
      blocked: [],
      reason: 'Несколько действий. Проверьте fail2ban-client get sshd actions.',
    });
    await act('ssh-protection-reload').click();
    await by('dialog').getByText('Блокировки SSH · 0').waitFor();
    await by('dialog')
      .getByText(/нет заблокированных адресов/)
      .waitFor();
    assert.doesNotMatch(
      await by('dialog').innerText(),
      /Список не подтверждён|Полный список блокировок недоступен/,
    );
    assert.equal(await act('ssh-ban-edit').count(), 0);
    const originalRules = state.rules;
    Object.assign(state, {
      blocked_known: false,
      rules: null,
      observed: { maxretry: 4, ignoreip: null, action: 'nftables' },
      reason: 'Не удалось получить полный список блокировок.',
    });
    await act('ssh-protection-reload').click();
    await by('dialog').getByText('Полный список блокировок недоступен.').waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /Блокировки SSH · 0/);
    await by('dialog summary').filter({ hasText: 'Параметры правила' }).first().click();
    const details = await by('dialog details').innerText();
    assert.match(details, /nftables/);
    assert.doesNotMatch(details, /undefined|null|NaN/);
    assert.equal(await act('ssh-rule-edit').count(), 0);
    Object.assign(state, {
      blocked_known: true,
      rules: { ...originalRules, service_name: true },
      blocked: denied,
      ssh_ports: { configured: [2205], listening: [2205], socket: true },
      port_status: 'mismatch',
      can_unban: true,
      writable: false,
      reason: 'Порт правила Fail2ban не совпадает с портом входа SSH.',
      labels: { reason: { key: 'server.ssh_jail.mismatch', args: {} } },
    });
    await act('ssh-protection-reload').click();
    await act('ssh-unban-edit').waitFor();
    assert.match(await by('dialog').innerText(), /ssh.socket/);
    assert.match(await by('dialog').innerText(), /2205/);
    assert.match(await by('dialog').innerText(), /22 · ssh\/tcp/);
    assert.match(await by('dialog').innerText(), /только снятие блокировок/);
    assert.match(await by('dialog').innerText(), /port = 2205/);
    assert.match(await by('dialog').innerText(), /fail2ban-client -t/);
    assert.equal(changes.length, 0);
    assert.equal(await act('ssh-ban-edit').count(), 0);
    assert.equal(await by('dialog [data-action=ssh-rule-edit]').count(), 0);
    await page.setViewportSize({ width: 320, height: 710 });
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await captureScreen(page, 'ssh-port-mismatch');
    const beforeLanguage = opened;
    const unban = await act('ssh-unban-edit').elementHandle();
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, msg, service, lift, warning] of [
      [
        'de',
        'anderen Port',
        'steht ssh/tcp für Port 22',
        'Sperre für 192.0.2.19 aufheben',
        'unterschiedliche Ports',
      ],
      [
        'en',
        'different port',
        'ssh/tcp means port 22',
        'Lift ban for 192.0.2.19',
        'different ports',
      ],
      [
        'ru',
        'другой порт',
        'ssh/tcp означает порт 22',
        'Снять блокировку 192.0.2.19',
        'не совпадает',
      ],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('dialog').innerText();
      for (const token of [
        msg,
        warning,
        service,
        'ssh.socket',
        '[sshd]',
        'port = 2205',
        'sudo fail2ban-client -t',
        '/etc/fail2ban/jail.d/sshd.local',
      ])
        assert(text.includes(token), token);
      assert.doesNotMatch(text, /L-WEB-01/);
      assert.equal(await unban.getAttribute('aria-label'), lift);
      assert.equal(await act('ssh-ban-edit').count(), 0);
      assert.equal(await by('dialog [data-action=ssh-rule-edit]').count(), 0);
      assert.equal(opened, beforeLanguage);
      assert.deepEqual(changes, []);
      assert.deepEqual(saves, ['local']);
      assert(
        await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'port warning overflow ' + tag,
      );
      await by('dialog').evaluate((el) => (el.scrollTop = 0));
      await captureScreen(page, 'ssh-port-mismatch-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    delete state.labels;
    state.can_unban = false;
    state.reason = 'Старое действие iptables-multiport проверяет наличие цепочки без сверки порта.';
    await act('ssh-protection-reload').click();
    await by('dialog')
      .getByText(/наличие цепочки/)
      .waitFor();
    assert.equal(await act('ssh-unban-edit').count(), 0);
    assert.equal(await act('ssh-ban-edit').count(), 0);
    assert.match(await by('dialog').innerText(), /22 · ssh\/tcp/);
    state.can_unban = true;
    state.ssh_ports.listening = [];
    state.port_status = 'unknown';
    state.reason = 'Не удалось подтвердить порт входа.';
    await act('ssh-protection-reload').click();
    await by('dialog')
      .getByText(/Защита порта входа не подтверждена/)
      .waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /port = |Порты входа и правила совпадают/);
    assert.equal(await act('ssh-ban-edit').count(), 0);
    state.ssh_ports = { configured: [2205, 2206], listening: [2205, 2206], socket: false };
    state.port_status = 'mismatch';
    state.reason = 'Сверьте порты на сервере.';
    await act('ssh-protection-reload').click();
    await by('dialog')
      .getByText(/Сначала сверьте все порты/)
      .waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /port = /);
    state.ssh_ports = { configured: [2205], listening: [2205], socket: true };
    state.port_status = 'mismatch';
    state.reason = 'Порт правила Fail2ban не совпадает с портом входа SSH.';
    await act('ssh-protection-reload').click();
    await by('dialog')
      .getByText(/Правило Fail2ban указывает другой порт/)
      .waitFor();
    await act('ssh-unban-edit').click();
    await by('dialog').getByText('192.0.2.19', { exact: true }).waitFor();
    assert.equal(changes.length, 0);
    Object.assign(state, {
      writable: true,
      reason: '',
      port_status: 'match',
      ssh_ports: { configured: [22], listening: [22], socket: false },
    });
    await field('verified').check();
    await submit();
    await by('dialog')
      .getByText(/Порты входа и правила совпадают/)
      .waitFor();
    await act('ssh-ban-edit').click();
    await field('ip').fill('192.0.2.42');
    await submit();
    await field('verified').check();
    assert.deepEqual(changes, ['unban']);
    const reviewedPlan = plan;
    for (const [tag, warning] of [
      ['de', 'alle Verbindungen'],
      ['en', 'all connections'],
      ['ru', 'все подключения'],
    ]) {
      await chooseInDialog(page, tag);
      const content = await by('dialog').innerText();
      assert(
        content.includes(warning) && content.includes('192.0.2.42') && content.includes('600'),
      );
      assert(await field('verified').isChecked());
      assert.equal(plan, reviewedPlan);
      assert.deepEqual(changes, ['unban']);
    }
    await submit();
    await by('dialog summary').filter({ hasText: 'Параметры правила' }).first().click();
    await act('ssh-rule-edit').click();
    await field('value').fill('4');
    await submit();
    await field('verified').check();
    await submit();
    await act('ssh-ban-edit').waitFor();
    assert.deepEqual(changes, ['unban', 'ban', 'rule']);
    await page.setViewportSize({ width: 320, height: 710 });
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await page.keyboard.press('Escape');
    await page.setViewportSize({ width: 1380, height: 910 });
    await act('ssh-protection-open').click();
    await act('ssh-ban-edit').waitFor();
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await page.keyboard.press('Escape');
    await act('inbox').click();
    const card = by('[data-notice=event-10]');
    await card.waitFor();
    assert.match(await card.innerText(), /17:37:05/);
    assert.doesNotMatch(await card.innerText(), /UTC/);
    const old = await by('[data-notice=event-9]').innerText();
    assert.equal(old.split('Lab').length, 2);
    assert.match(old, /17:36/);
    const expiry = by('[data-notice=event-8]');
    assert.match(await expiry.locator('time').innerText(), /17:38/);
    assert.match(await expiry.locator('b').first().innerText(), /operator.*11:42/);
    for (const tag of ['de', 'en', 'ru']) {
      await chooseInDialog(page, tag);
      const expiryText = await page.evaluate(
        (tag) =>
          new Intl.DateTimeFormat(tag, {
            day: '2-digit',
            month: 'short',
            hour: '2-digit',
            minute: '2-digit',
            second: '2-digit',
          }).format(Date.UTC(2026, 11, 29, 8, 42)),
        tag,
      );
      assert((await expiry.locator('b').first().textContent()).includes(expiryText));
      assert.equal(await card.getAttribute('data-notice'), 'event-10');
      assert(!(await expiry.locator('time').innerText()).includes('11:42'));
      assert((await expiry.innerText()).includes('Срок ключа пользователя operator истекает'));
    }
    latest++;
    await page.clock.runFor(5500);
    await by('[data-notice=event-11]').waitFor();
    await page.touchscreen.tap(6, 6);
    await by('#inbox').waitFor({ state: 'hidden' });
    console.log(
      'ok  visible inbox refreshes for SSH, timestamps use local time and touch dismisses the drawer',
    );
    const remote = (id, name, extra = {}) => ({ ...server, local: false, id, name, ...extra });
    const noRights = { ...server.snapshot, privileges: { enabled: [] } };
    fleet.push(
      remote('edge', 'Edge'),
      remote('observer', 'Observer', { control: false }),
      remote('offline', 'Offline', { online: false }),
      remote('locked', 'Limited', { snapshot: noRights }),
      remote('old', 'Legacy', { version: '0.17.1', snapshot: noRights }),
    );
    const original = structuredClone(prefs);
    const expectedOpens = opened;
    await page.setViewportSize({ width: 320, height: 710 });
    await hits(true);
    await page.reload();
    await page.goto(origin + '/#nodes');
    await by('#fleet-count').waitFor();
    // Start the ten-second fleet refresh before opening the SSH editor.
    const fleetUrl = origin + '/api/v1/panel/nodes';
    const held = new Promise((resolve) => {
      finishPoll = resolve;
    });
    await page.route(
      fleetUrl,
      async (route) => {
        await held;
        return send(route, fleet);
      },
      { times: 1 },
    );
    const [poll] = await Promise.all([page.waitForRequest(fleetUrl), page.clock.runFor(10100)]);
    await act('inbox').tap();
    const status = by('#notice-list .ssh-watches');
    await status.locator('summary').press('Enter');
    const rows = status.locator('.ssh-watch-row');
    const row = (name) => rows.filter({ hasText: name }).first();
    const edit = row('Edge').locator('button');
    assert.equal(await rows.count(), 6);
    assert.match(await status.locator('summary').innerText(), /2 из 6/);
    assert.match(await row('Lab').innerText(), /Каждый успешный вход/);
    assert.match(await row('Edge').innerText(), /Не настроены/);
    assert.match(await row('Observer').innerText(), /Режим наблюдения/);
    assert.equal(await row('Observer').locator('button').count(), 0);
    assert.match(await row('Offline').innerText(), /Нет связи/);
    assert.match(await row('Limited').innerText(), /--enable ssh-protection/);
    assert.match(await row('Legacy').innerText(), /Обновите агент/);
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await captureScreen(page, 'ssh-alert-servers');
    delay = new Promise((r) => {
      release = r;
    });
    await Promise.all([page.waitForRequest(origin + '/api/v1/panel/ssh-alerts'), edit.tap()]);
    await page.keyboard.press('Escape');
    await Promise.all([
      page.waitForResponse(origin + '/api/v1/panel/ssh-alerts'),
      Promise.resolve().then(release),
    ]);
    delay = null;
    assert.equal(await by('dialog[open]').count(), 0);
    await act('inbox').tap();
    await status.locator('summary').tap();
    await edit.tap();
    await field('enabled').waitFor();
    assert.match(await by('dialog').innerText(), /Edge/);
    assert(!(await field('enabled').isChecked()));
    await field('enabled').check();
    await field('all_logins').check();
    finishPoll();
    await (await poll.response()).finished();
    assert(await field('external').isDisabled());
    await captureScreen(page, 'ssh-alert-editor');
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, msg] of [
      ['de', 'Jede erfolgreiche Anmeldung'],
      ['en', 'Every successful sign-in'],
      ['ru', 'Каждый успешный вход'],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('dialog').innerText();
      assert(text.includes(msg) && text.includes('Edge'));
      assert(await field('enabled').isChecked());
      assert(await field('all_logins').isChecked());
      assert(await field('external').isDisabled());
      assert(!(await field('external').isChecked()));
      assert.deepEqual(saves, ['local']);
      assert.equal(opened, expectedOpens);
      assert(
        await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'alert settings overflow ' + tag,
      );
      await field('all_logins').scrollIntoViewIfNeeded();
      await captureScreen(page, 'ssh-alert-editor-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 710, height: 320 });
    assert(await field('all_logins').isChecked());
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await by('dialog [type=submit]').tap();
    await status.locator('summary').filter({ hasText: '3 из 6' }).waitFor();
    assert(await status.evaluate((v) => v.open));
    assert.match(await row('Edge').innerText(), /Каждый успешный вход/);
    assert.match(await row('Edge').innerText(), /Только в панели/);
    assert.deepEqual(saves, ['local', 'edge']);
    await page.setViewportSize({ width: 1320, height: 850 });
    await row('Offline').locator('button').press('Enter');
    await by('dialog [type=submit]').filter({ hasText: 'Отключить уведомления' }).press('Enter');
    await status.locator('summary').filter({ hasText: '2 из 6' }).waitFor();
    assert.match(await row('Offline').innerText(), /Выключены/);
    assert.deepEqual(saves, ['local', 'edge', 'offline']);
    assert.deepEqual(prefs, original);
    assert.equal(opened, expectedOpens);
    assert.equal(await by('.nodeSelect').first().inputValue(), 'local');
    assert.deepEqual(changes, ['unban', 'ban', 'rule']);
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await Promise.all([page.waitForRequest(fleetUrl), page.clock.runFor(10100)]);
    console.log('ok  a late fleet poll preserves the open SSH editor and polling resumes');
    console.log(
      'ok  bell shows per-server SSH choices, independent consent, delayed answer ignored and no extra Fail2ban calls',
    );
    api.check();
    await hits();
    console.log('ok  optional SSH alerts and owner-only Fail2ban previews on desktop and mobile');
  } finally {
    finishPoll?.();
    release?.();
    await page.close();
  }
};
