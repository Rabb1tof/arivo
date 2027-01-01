// Real browser actions on controlled API responses. The installed transport
// and PAM checks live in lab_ssh_{keys,terminal,config}.py.
const assert = require('node:assert/strict');
const path = require('node:path');
const chooseInDialog = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function sshControls(browser) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 950 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'ssh-admin-controls');
  const by = (selector) => page.locator(selector);
  const click = (name) =>
    by('[data-action="' + name + '"]:visible')
      .first()
      .click();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const shot = async (name) => {
    if (process.env.ARIVO_TEST_SCREENS)
      await page.screenshot({ path: path.join(process.env.ARIVO_TEST_SCREENS, name + '.png') });
  };
  const names = [
    'ssh',
    'ssh-admin',
    'ssh-mfa',
    'ssh-password',
    'linux-users',
    'ssh-terminal',
    'packages',
  ];
  const now = Math.floor(Date.now() / 1000);
  const host = {
    name: 'atlas.example',
    os: 'Ubuntu 24.04 LTS',
    cores: 4,
    total: 8 * 1024 ** 3,
    capacity: 128 * 1024 ** 3,
  };
  const snapshot = {
    ts: now,
    host,
    cpu: 8,
    disk: 30 * 1024 ** 3,
    free: 98 * 1024 ** 3,
    ram: 2 * 1024 ** 3,
    services: {},
    privileges: { enabled: names },
  };
  const server = {
    id: 'local',
    name: host.name,
    online: true,
    local: true,
    control: true,
    snapshot,
    version: '0.18.0-rc.1',
  };
  const users = ['alex', 'maria', 'boris'].map((user, i) => ({
    user,
    recovery: user !== 'boris',
    uid: 20000 + i,
    login: true,
    shell: '/bin/bash',
    managed: true,
  }));
  const settings = {
    managed_keys: true,
    password: false,
    port: 22,
    root: 'prohibit-password',
    allow_users: [],
    deny_users: [],
    allow_groups: [],
    deny_groups: [],
    password_users: {},
  };
  const config = {
    addresses: ['192.0.2.10', '2001:db8::8'],
    client_ip: '198.51.100.27',
    available: true,
    editable: true,
    settings,
    port_editable: true,
    port_source: '/etc/ssh/sshd_config',
    socket: true,
    users: users.map((u, i) => ({
      ...u,
      name: u.user,
      key: true,
      allowed: true,
      verified: true,
      admin: i === 0,
      password: false,
    })),
    pending: null,
    diagnostics: ['Настройки OpenSSH проверены'],
    totp_available: true,
  };
  const account = {
    ...users[1],
    terminal: { managed: true, password: false },
    key_management: true,
    keys: [],
    original: [],
    grants: [],
    history: [],
    sessions: [],
    ssh_sessions: [
      {
        session: 'c4',
        identity: 'test-identity',
        started: 0,
        tty: 'pts/2',
        remote: '192.0.2.21',
        terminable: true,
      },
    ],
  };
  const key = {
    name: 'Laptop',
    fingerprint: 'SHA256:fixture',
    id: 'signed',
    sources: [],
    expires: 0,
    permanent: true,
  };
  const assignments = [
    {
      ...key,
      user: 'maria',
      login: 'maria',
      node: 'local',
      member: 'person',
      assignment: 'profile-1',
    },
  ];
  const calls = [],
    writes = [],
    errors = [];
  const send = (r, json) => r.fulfill({ json });
  let changedPortSource = true;
  const uncertain = new Set(['ssh-config-apply', 'ssh-config-confirm']);
  const assertFit = async () =>
    assert.ok(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          (!document.querySelector('dialog[open]') ||
            document.querySelector('dialog').scrollWidth <=
              document.querySelector('dialog').clientWidth + 1),
      ),
    );
  page.setDefaultTimeout(7500);
  page.on('pageerror', (err) => errors.push(err.message));
  try {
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
        session: owner,
        server_tools: true,
        access_version: 8,
      }),
    );
    await page.route(origin + '/api/v1/auth/handoff', (r) =>
      send(r, { ...owner, server_tools: true, token: 'a'.repeat(43), access_version: 8 }),
    );
    await page.route(origin + '/api/v1/panel/nodes', (r) => send(r, [server]));
    await page.route(origin + '/api/v1/panel/inbox', (r) =>
      send(r, { items: [], messages: [], count: 0 }),
    );
    await page.route(origin + '/api/v1/panel/probe-list', (r) => send(r, { items: [] }));
    await page.route(origin + '/api/v1/panel/ssh-identities', (r) =>
      send(r, {
        assignments,
        keys: [{ id: 'profile-1', name: key.name, login: 'Maria', fingerprint: key.fingerprint }],
      }),
    );
    await page.route(origin + '/api/v1/nodes/local/ssh-*', async (r) => {
      const op = r.request().url().split('/').pop(),
        d = r.request().postDataJSON();
      calls.push({ op, d });
      if (op.endsWith('-apply') || op.endsWith('-confirm') || op.endsWith('-revert'))
        writes.push({ op, d });
      switch (op) {
        case 'ssh-users':
          return send(r, { users, sessions: [] });
        case 'ssh-admin-access':
          return send(r, account);
        case 'ssh-config':
          return send(r, config);
        case 'ssh-config-plan':
        case 'ssh-mfa-plan':
          return send(r, {
            ...d,
            plan: 'accepted',
            before: config.settings,
            after: { ...config.settings, ...d.changes },
            port_change:
              d.changes?.port && config.port_source
                ? {
                    source: changedPortSource
                      ? '/etc/ssh/sshd_config.d/manual.conf'
                      : config.port_source,
                    port: d.changes.port,
                    socket: config.socket,
                    manual_firewall: true,
                  }
                : null,
            verify_password: config.settings.publickey === false || d.changes?.publickey === false,
            changes: d.changes?.port
              ? [`Изменить TCP-порт SSH с ${config.settings.port} на ${d.changes.port}`]
              : ['Настройки изменятся после подтверждения'],
            labels: d.changes?.port
              ? {
                  changes: [
                    {
                      key: 'server.ssh_policy.port_change',
                      args: { old: String(config.settings.port), port: String(d.changes.port) },
                    },
                  ],
                  warnings: [
                    {
                      key: 'server.ssh_policy.port_source',
                      args: { source: config.port_source, port: String(d.changes.port) },
                    },
                    { key: 'server.ssh_policy.firewall', args: {} },
                    ...(config.socket ? [{ key: 'server.ssh_policy.restart', args: {} }] : []),
                    { key: 'server.ssh_policy.check_protection', args: {} },
                  ],
                }
              : undefined,
            warnings: d.changes?.port
              ? [
                  `Файл настройки порта — ${config.port_source}. После переключения подключитесь к порту ${d.changes.port}.`,
                  'UFW выключен или не установлен. Проверьте доступ к новому порту во всех сетевых экранах, включая правила провайдера. Сохраните разрешение старого порта до подтверждения.',
                  ...(config.socket
                    ? [
                        'Порт принимает ssh.socket. Потребуется перезапуск слушателя и ssh.service. Новые подключения могут ненадолго прерваться.',
                      ]
                    : []),
                  'Сетевые правила и Fail2ban не изменяются. После подтверждения сверьте порт защиты SSH. Держите доступной отдельную консоль.',
                ]
              : ['Проверьте отдельный вход'],
          });
        case 'ssh-config-apply':
        case 'ssh-mfa-apply':
          if (d.changes?.port) config.settings = { ...config.settings, port: d.changes.port };
          config.pending = {
            kind: op.startsWith('ssh-mfa') ? 'mfa' : 'config',
            ticket: 'test',
            seconds_left: 175,
            verified: false,
            summary: 'Ожидаем вход администратора',
            verify_user: 'alex',
            user: 'maria',
          };
          if (uncertain.delete(op))
            return r.fulfill({ status: 400, json: { state: 'unknown', error: 'lost' } });
          return send(r, config);
        case 'ssh-config-revert':
        case 'ssh-mfa-revert':
        case 'ssh-config-confirm':
          config.pending = null;
          config.last = {
            state: op.endsWith('confirm') ? 'confirmed' : 'reverted',
            at: now,
            summary: 'Настройки проверены',
          };
          if (uncertain.delete(op))
            return r.fulfill({ status: 400, json: { state: 'unknown', error: 'lost' } });
          return send(r, config);
        case 'ssh-key-plan':
          return send(r, {
            ...key,
            ...d,
            prepared: now,
            permanent: d.expires === 0,
            plan: 'fingerprint-bound',
          });
        case 'ssh-key-apply':
          account.keys = d.action === 'revoke' ? [] : [key];
          return send(r, { ...key, user: 'maria', applied: true });
        case 'ssh-password-plan':
          return send(r, { user: d.user, plan: 'password-change', prepared: now, login: true });
        case 'ssh-password-apply':
          account.terminal.password = true;
          return send(r, { applied: true });
        case 'ssh-diagnose':
          return send(r, {
            ...d,
            key: true,
            password: false,
            findings: [
              {
                state: 'method',
                message: 'Password disabled',
                labels: { message: { key: 'server.ssh_check.password', args: {} } },
              },
            ],
            events: [
              {
                time: now - 5,
                method: 'SSH · password',
                reason: 'The SSH service rejected the password',
                labels: {
                  method: { key: 'server.trace.ssh_password', args: {} },
                  reason: { key: 'server.trace.ssh_rejected', args: {} },
                },
              },
            ],
          });
        case 'ssh-session-plan':
          return send(r, { ...account.ssh_sessions[0], ...d, plan: 'one-session', prepared: now });
        case 'ssh-session-apply':
          account.ssh_sessions = [];
          return send(r, { applied: true });
        case 'ssh-terminal-open':
          return send(r, { opened: true });
        case 'ssh-terminal-io':
          await new Promise((resolve) => setTimeout(resolve, 80));
          return send(r, {
            closed: false,
            output: d.seq === 0 ? Buffer.from('SSH prompt · ß Ж').toString('base64') : '',
          });
        case 'ssh-terminal-close':
          return send(r, { closed: true });
        default:
          errors.push(op);
          return send(r, {});
      }
    });
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await page.goto(origin + '/#ssh-users');
    await by('#ssh-page').waitFor();
    await assertFit();
    await shot('ssh-list');
    assert.match(await by('#ssh-page').innerText(), /отдельного переключателя «Вход по ключу»/);
    await click('ssh-policy');
    assert.match(await by('dialog').innerText(), /sshd_config.+ssh\.socket/);
    await field('port').fill('2222');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'Настройки изменились' }).waitFor();
    assert.equal(await field('network').count(), 0);
    assert.equal(writes.length, 0);
    changedPortSource = false;
    await submit();
    await field('keep').waitFor();
    await shot('ssh-port-review');
    assert.equal(writes.length, 0);
    await field('keep').check();
    await submit();
    assert.equal(writes.length, 0);
    await field('network').check();
    assert.match(await by('dialog').innerText(), /TCP-порту 2222/);
    await submit();
    await by('#ssh-pending').waitFor();
    assert.equal(writes[0].d.verified_network, true);
    assert.match(await by('#ssh-pending [data-ssh-command]').innerText(), /-p 2222 alex@/);
    assert.ok(await by('[data-action=ssh-accept]').isDisabled());
    await shot('ssh-pending');
    config.pending.verified = true;
    await click('ssh-check-now');
    await click('ssh-accept');
    await by('#ssh-pending').waitFor({ state: 'hidden' });
    assert.equal(uncertain.size, 0);
    assert.deepEqual(
      writes.map((r) => r.op),
      ['ssh-config-apply', 'ssh-config-confirm'],
    );
    config.settings = settings;
    await click('ssh-terminal-picker');
    await field('user').selectOption('maria');
    await submit();
    await by('dialog [data-terminal-help]').filter({ hasText: 'ещё нет пароля Linux' }).waitFor();
    assert.equal(await by('dialog [data-control]').count(), 0);
    assert.equal(calls.filter((v) => v.op === 'ssh-terminal-open').length, 0);
    await shot('ssh-terminal-needed');
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users');
    await click('ssh-access-start');
    await field('user').selectOption('maria');
    await submit();
    await by('#ssh-access').waitFor();
    const cmd = by('#ssh-page [data-ssh-command]').first();
    assert.equal(await cmd.innerText(), 'ssh maria@192.0.2.10');
    assert(!(await cmd.innerText()).includes(host.name));
    await by('#ssh-page .ssh-connect summary').first().click();
    await by('#ssh-page [data-action=ssh-ip][data-id="2001:db8::8"]').click();
    await by('#ssh-page [name=ssh-port]').fill('2200');
    assert.equal(await cmd.innerText(), 'ssh -p 2200 maria@2001:db8::8');
    const address = by('#ssh-page [name=ssh-ip]');
    await address.fill('lab.example; command');
    assert.ok(await by('#ssh-page [data-action=ssh-command]').isDisabled());
    await address.fill('999.1.1.1');
    assert.ok(await by('#ssh-page [data-action=ssh-command]').isDisabled());
    await address.fill('192.0.2.50');
    assert.equal(await cmd.innerText(), 'ssh -p 2200 maria@192.0.2.50');
    await by('#ssh-page .ssh-connect summary').first().click();
    await shot('ssh-user');
    await click('ssh-new-key');
    await field('key').waitFor();
    if (process.env.ARIVO_TEST_SCREENS) {
      await page.mouse.move(1, 1);
      await by('#modal').screenshot({
        path: path.join(process.env.ARIVO_TEST_SCREENS, 'ssh-key.png'),
        animations: 'disabled',
      });
    }
    assert.equal(await field('recovery').locator('option[value=boris]').count(), 0);
    await field('name').fill('Laptop');
    await field('key').fill('-----BEGIN OPENSSH PRIVATE KEY-----');
    await field('recovery').selectOption('alex');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'публичный ключ' }).waitFor();
    assert.equal(await field('key').inputValue(), '');
    await field('method').selectOption('generate');
    const file = await require('./ssh_browser_key.cjs')(page);
    if (file) {
      await click('ssh-save-generated');
      await by('dialog [data-saved]')
        .filter({ hasText: /Ed25519.*\.pub/ })
        .waitFor();
      assert.equal(await field('saved').isChecked(), false);
      await field('method').selectOption('paste');
      await by('dialog [data-pub-file]').setInputFiles(file);
      await page.waitForFunction(
        (value) => document.querySelector('dialog [name=key]')?.value === value,
        file.buffer.toString(),
      );
    } else {
      const save = page.waitForEvent('download');
      await click('ssh-save-generated');
      const download = await save;
      assert.equal(download.suggestedFilename(), 'maria-arivo-ed25519');
      await download.delete();
      await field('saved').check();
    }
    await field('time').selectOption('permanent');
    await field('sources').fill('192.0.2.10, 2001:db8::/64');
    const grantPlans = () => calls.filter((v) => v.op === 'ssh-key-plan').length;
    assert.equal(grantPlans(), 0);
    await submit();
    // The click can finish before the request reaches the route handler.
    // Only the returned permanent grant plan shows this confirmation.
    await field('forever').waitFor();
    assert.equal(grantPlans(), 1);
    for (const [tag, label] of [
      ['de', 'dauerhaften Zugriff'],
      ['en', 'permanent access'],
      ['ru', 'бессрочный доступ'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await field('forever').locator('..').innerText()).includes(label));
      const text = await by('dialog').innerText();
      for (const token of ['alex', 'maria', '192.0.2.10', '2001:db8::/64'])
        assert(text.includes(token), token);
      assert.doesNotMatch(text, /L-WEB-01/);
      assert(!(await field('forever').isChecked()));
      assert(!(await field('verified').isChecked()));
      assert.equal(grantPlans(), 1);
      assert.equal(writes.length, 2);
    }
    await field('forever').check();
    await field('verified').check();
    await submit();
    await by('dialog').getByText('Ключ добавлен', { exact: true }).waitFor();
    assert.match(writes[2].d.key, /^ssh-ed25519 /);
    if (file) assert.equal(writes[2].d.key, file.buffer.toString());
    assert.deepEqual(writes[2].d.sources, ['192.0.2.10', '2001:db8::/64']);
    assert.equal(writes[2].d.confirm_permanent, true);
    assert.ok(!JSON.stringify(calls).includes('PRIVATE KEY'));
    await by('dialog').getByText('Готово', { exact: true }).click();
    await by('[data-action=ssh-replace]').waitFor();
    await click('ssh-replace');
    await field('method').selectOption('profile');
    await submit();
    await field('verified').waitFor();
    const proposal = calls.filter((v) => v.op === 'ssh-key-plan').at(-1).d;
    assert.equal(proposal.identity_id, 'profile-1');
    assert.equal(proposal.identity_fingerprint, key.fingerprint);
    assert.equal(proposal.key, undefined);
    await page.keyboard.press('Escape');
    await click('ssh-password');
    await field('who').fill('maria');
    await field('password').fill('value for a local controlled response');
    await field('repeat').fill('mistake');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'не совпадают' }).waitFor();
    for (const [tag, msg, title] of [
      ['de', 'stimmen nicht überein', 'Linux-Passwort festlegen'],
      ['en', 'do not match', 'Set Linux password'],
      ['ru', 'не совпадают', 'Задать пароль Linux'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('dialog [role=alert]').innerText()).includes(msg));
      assert.equal(await by('dialog h2').innerText(), title);
      assert.equal(await field('who').inputValue(), 'maria');
      assert(
        await field('password').evaluate(
          (el) => el.type === 'password' && el.value === 'value for a local controlled response',
        ),
      );
      assert(
        await field('repeat').evaluate((el) => el.type === 'password' && el.value === 'mistake'),
      );
      assert(!(await by('dialog').innerText()).includes('value for a local controlled response'));
      assert.equal(writes.length, 3);
    }
    assert.equal(writes.length, 3);
    await field('repeat').fill('value for a local controlled response');
    await submit();
    await by('dialog').waitFor({ state: 'hidden' });
    assert.equal(writes[3].op, 'ssh-password-apply');
    await click('ssh-user-policy');
    await field('mode').selectOption('true');
    await submit();
    await field('keep').check();
    await submit();
    await by('#ssh-pending').waitFor();
    assert.deepEqual(writes[4].d.changes, { password_users: { maria: true } });
    await click('ssh-restore');
    await by('#ssh-pending').waitFor({ state: 'hidden' });
    await click('ssh-factor');
    await submit();
    await field('keep').waitFor();
    assert.equal(calls.find((c) => c.op === 'ssh-mfa-plan').d.verify_user, 'alex');
    await page.keyboard.press('Escape');
    await click('ssh-diagnose');
    assert.equal(await field('source').inputValue(), 'mine');
    assert(await field('address').isHidden());
    await submit();
    await by('dialog')
      .getByText(/Вход методом «пароль» выключен/)
      .waitFor();
    assert.equal(calls.filter((c) => c.op === 'ssh-diagnose').at(-1).d.address, config.client_ip);
    const queries = calls.filter((c) => c.op === 'ssh-diagnose').length;
    for (const [tag, method, issue] of [
      ['de', 'SSH · Passwort', 'Passwort abgelehnt'],
      ['en', 'SSH · password', 'rejected the password'],
      ['ru', 'SSH · пароль', 'отклонила пароль'],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('dialog').innerText();
      assert(
        text.includes(method) && text.includes(issue) && text.includes(config.client_ip),
        text,
      );
      assert.equal(calls.filter((c) => c.op === 'ssh-diagnose').length, queries);
    }
    await by('dialog [data-action=ssh-diagnose]').click();
    await field('source').selectOption('terminal');
    await shot('ssh-diagnosis');
    await submit();
    await by('dialog')
      .getByText(/Вход методом «пароль» выключен/)
      .waitFor();
    assert.deepEqual(calls.filter((c) => c.op === 'ssh-diagnose').at(-1).d, {
      user: 'maria',
      address: '127.0.0.1',
      local_address: '127.0.0.1',
      port: 22,
    });
    await by('dialog [data-action=ssh-diagnose]').click();
    await field('source').selectOption('other');
    await field('address').fill('192.0.2.30');
    await submit();
    await by('dialog')
      .getByText(/Вход методом «пароль» выключен/)
      .waitFor();
    await page.keyboard.press('Escape');
    await click('ssh-session-end');
    assert.equal(await field('recovery').locator('option[value=boris]').count(), 0);
    await submit();
    await by('dialog').getByText('Начало неизвестно', { exact: true }).waitFor();
    await field('verified').check();
    await submit();
    await by('[data-action=ssh-session-end]').waitFor({ state: 'hidden' });
    assert.equal(writes.at(-1).d.identity, 'test-identity');
    await click('ssh-terminal');
    await by('dialog [data-terminal-help]')
      .filter({ hasText: 'запрещён вход по SSH с паролем' })
      .filter({ hasText: 'с других устройств' })
      .waitFor();
    await page.keyboard.press('Escape');
    config.users[1].password = true;
    await hits(true);
    await page.reload();
    await click('ssh-terminal');
    await field('confirmed').check();
    await submit();
    await by('#ssh-console .xterm').waitFor();
    await by('#ssh-console [role=status]').filter({ hasText: 'до 20 минут' }).waitFor();
    const input = await by('#ssh-console .xterm-helper-textarea').elementHandle();
    const lines = by('#ssh-console .xterm-accessibility-tree');
    await lines.filter({ hasText: 'SSH prompt' }).waitFor({ state: 'attached' });
    const transcript = await lines.textContent();
    assert.match(transcript, /ß Ж/);
    const opening = calls.find((v) => v.op === 'ssh-terminal-open').d;
    for (const [tag, label, overflow, end] of [
      ['de', 'Eingabe im SSH-Terminal', 'Zu viel Ausgabe', 'Sitzung beenden'],
      ['en', 'SSH terminal input', 'Too much output', 'End session'],
      ['ru', 'Ввод в терминале SSH', 'Слишком много текста', 'Завершить сеанс'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await input.getAttribute('aria-label'), label);
      const strings = await page.evaluate(async () => {
        const { Terminal } = await import('/vendor/xterm/terminal.js');
        return [Terminal.strings.promptLabel, Terminal.strings.tooMuchOutput];
      });
      assert.equal(strings[0], label);
      assert(strings[1].startsWith(overflow), strings[1]);
      assert.equal(await by('#ssh-console [data-action=close]').innerText(), end);
      assert.equal(await lines.textContent(), transcript);
      assert(
        !calls.some(
          (v) => v.op === 'ssh-terminal-close' || (v.op === 'ssh-terminal-io' && v.d.input),
        ),
      );
      assert(!calls.some((v) => v.op === 'ssh-terminal-io' && v.d.session !== opening.session));
    }
    const inputSent = page.waitForRequest(
      (r) => r.url().endsWith('ssh-terminal-io') && !!r.postDataJSON().input,
    );
    await input.focus();
    await page.keyboard.type('x');
    assert.equal((await inputSent).postDataJSON().input, Buffer.from('x').toString('base64'));
    const closing = page.waitForRequest('**/ssh-terminal-close');
    await by('#ssh-console [data-action=close]').click();
    await closing;
    assert.equal(calls.filter((v) => v.op === 'ssh-terminal-open').length, 1);
    await page.setViewportSize({ width: 360, height: 800 });
    await assertFit();
    await click('ssh-new-key');
    await field('key').waitFor();
    await assertFit();
    await shot('ssh-key-mobile');
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users');
    await click('ssh-assignments');
    await submit();
    await field('r0-0').check();
    assert.equal(await field('r0').locator('option[value=boris]').count(), 0);
    await field('r0').selectOption('alex');
    await submit();
    await field('verified').check();
    await submit();
    await by('dialog').getByText('Результат отзыва', { exact: true }).waitFor();
    assert.equal(writes.at(-1).d.action, 'revoke');
    assert.equal(writes.at(-1).d.id, key.id);
    await page.keyboard.press('Escape');
    const saved = writes.length;
    const savedUsers = config.users;
    Object.assign(config, {
      settings: null,
      editable: false,
      users: [],
      reason: 'На сервере задана собственная схема AuthenticationMethods.',
      observed: {
        ports: [2233],
        methods: 'publickey,keyboard-interactive:pam',
        interactive: true,
        publickey: true,
        password: false,
        root: 'no',
      },
    });
    await page.goto(origin + '/#ssh-users/maria');
    const observed = by('[data-ssh-observed]');
    await observed.waitFor();
    assert.equal(
      await by('[data-ssh-command]').first().innerText(),
      'ssh -p 2233 maria@192.0.2.10',
    );
    assert.match(await observed.innerText(), /2233/);
    assert.match(await observed.innerText(), /publickey,keyboard-interactive:pam/);
    assert.equal(await by('[data-action=ssh-policy]').count(), 0);
    assert.equal(await by('[data-action=ssh-user-policy]').count(), 0);
    await by('[data-action=ssh-password]').waitFor();
    await assertFit();
    await shot('ssh-policy-readonly');
    Object.assign(config, {
      settings: { ...settings, key_only: true },
      editable: true,
      users: savedUsers,
      reason: '',
    });
    await page.goto(origin + '/#ssh-users');
    await click('ssh-policy');
    await field('port').waitFor();
    assert.equal(await field('password').count(), 0);
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users/maria');
    await by('#ssh-access').waitFor();
    await by('[data-action=ssh-password]').waitFor();
    await by('[data-action=ssh-new-key]').waitFor();
    assert.equal(await by('[data-action=ssh-user-policy],[data-action=ssh-factor]').count(), 0);
    Object.assign(config, {
      editable: false,
      can_draft: true,
      root_admin: true,
      timed_keys: false,
      settings: { ...settings, key_only: true, managed_keys: false },
      users: [{ name: 'root', uid: 0, allowed: true, key: false, verified: false }],
      reason: 'Перед проверкой войдите по постоянному ключу root и оставьте соединение открытым.',
    });
    await page.goto(origin + '/#ssh-users');
    await click('ssh-policy');
    await field('port').waitFor();
    assert.equal(await field('admin').inputValue(), 'root');
    assert.equal(await by('[data-action=ssh-policy][data-id=prepare]').count(), 0);
    assert.equal(await field('managed').count(), 0);
    assert.match(await by('#view').innerText(), /Выдача временных ключей требует OpenSSH 9\.1/);
    assert.match(await by('dialog').innerText(), /оставьте соединение открытым/);
    await field('port').fill('2205');
    await assertFit();
    await shot('ssh-root-draft');
    await page.keyboard.press('Escape');
    config.editable = true;
    config.port_source = '/etc/ssh/sshd_config.d/site.conf';
    config.socket = false;
    config.users[0].key = config.users[0].verified = true;
    config.reason = '';
    await click('ssh-reload');
    await click('ssh-policy');
    assert.match(await by('dialog').innerText(), /sshd_config\.d\/site\.conf/);
    await field('port').fill('2205');
    await submit();
    await field('keep').waitFor();
    const rootChange = calls.filter((v) => v.op === 'ssh-config-plan').at(-1).d;
    assert.equal(rootChange.verify_user, 'root');
    assert.deepEqual(rootChange.changes, { port: 2205 });
    assert(!(await field('network').isChecked()));
    await field('network').check();
    const planCount = calls.filter((v) => v.op === 'ssh-config-plan').length;
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, warning, label, impact] of [
      ['de', 'TCP-Port 2205', 'Für 3 Minuten anwenden', 'Lassen Sie den alten Port'],
      ['en', 'TCP port 2205', 'Apply for 3 minutes', 'Keep the old port open'],
      ['ru', 'TCP-порту 2205', 'Применить на 3 минуты', 'Сохраните разрешение старого порта'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await field('network').locator('..').innerText()).includes(warning));
      const review = await by('dialog').innerText();
      assert(
        review.includes(impact) &&
          review.includes('Fail2ban') &&
          review.includes(config.port_source),
        review,
      );
      assert((await by('dialog .ssh-changes').innerText()).includes('2205'));
      assert.equal(await by('dialog [type=submit]').innerText(), label);
      assert(await field('network').isChecked());
      assert(!(await field('keep').isChecked()));
      assert.equal(calls.filter((v) => v.op === 'ssh-config-plan').length, planCount);
      assert.equal(writes.length, saved);
      await assertFit();
      await field('network').scrollIntoViewIfNeeded();
      await captureScreen(page, 'ssh-policy-network-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 680, height: 320 });
    await assertFit();
    assert(await field('network').isChecked());
    await page.setViewportSize({ width: 360, height: 800 });
    await assertFit();
    await shot('ssh-port-mobile');
    await page.keyboard.press('Escape');
    config.port_editable = false;
    config.port_reason = 'Проверьте несколько директив Port в конфигурации сервера.';
    await click('ssh-reload');
    await click('ssh-policy');
    await by('dialog').filter({ hasText: 'несколько директив Port' }).waitFor();
    assert.equal(await field('port').count(), 0);
    await page.keyboard.press('Escape');
    config.port_editable = true;
    config.port_reason = '';
    config.auth_controls = true;
    config.settings.publickey = true;
    await click('ssh-reload');
    await click('ssh-policy');
    const requests = () => calls.filter((v) => v.op === 'ssh-config-plan');
    const beforeConsent = requests().length;
    await field('publickey').selectOption('no');
    assert(await by('dialog [type=submit]').isDisabled());
    assert.match(await by('dialog').innerText(), /хотя бы один способ/);
    await field('publickey').selectOption('yes');
    await field('password').selectOption('yes');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'Подтвердите замену' }).waitFor();
    for (const [tag, token] of [
      ['de', 'Schlüsselpflicht'],
      ['en', 'key requirement'],
      ['ru', 'Подтвердите замену'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('dialog [role=alert]').innerText()).includes(token));
      assert.equal(await field('publickey').inputValue(), 'yes');
      assert.equal(await field('password').inputValue(), 'yes');
      assert.equal(await field('admin').inputValue(), 'root');
      assert(!(await field('replaceRequirement').isChecked()));
      assert((await by('dialog').innerText()).includes('AuthenticationMethods publickey'));
      assert.equal(requests().length, beforeConsent);
    }
    assert.equal(requests().length, beforeConsent);
    await field('replaceRequirement').check();
    await page.setViewportSize({ width: 320, height: 680 });
    await assertFit();
    await shot('ssh-auth-choice');
    await page.setViewportSize({ width: 680, height: 320 });
    assert(await field('replaceRequirement').isChecked());
    await submit();
    await field('keep').waitFor();
    assert.deepEqual(requests().at(-1).d.changes, { password: true, key_only: false });
    assert.equal(requests().at(-1).d.verify_user, 'root');
    await page.keyboard.press('Escape');
    config.settings.key_only = false;
    config.settings.password = true;
    config.users.push({
      ...savedUsers[0],
      mfa: null,
      admin: true,
      password: true,
      password_verified: true,
    });
    await click('ssh-reload');
    await click('ssh-policy');
    await field('publickey').selectOption('no');
    assert.equal(await field('admin').inputValue(), 'alex');
    assert.equal(await field('admin').locator('option[value=root]').count(), 0);
    assert.equal(await by('dialog [type=password]').count(), 0);
    await assertFit();
    await submit();
    await field('keep').waitFor();
    assert.match(await by('dialog').innerText(), /по паролю/);
    assert.deepEqual(requests().at(-1).d.changes, { publickey: false });
    assert.equal(requests().at(-1).d.verify_user, 'alex');
    await page.keyboard.press('Escape');
    config.settings.publickey = false;
    config.pending = {
      kind: 'config',
      ticket: 'test-pw',
      seconds_left: 175,
      verified: false,
      summary: 'Отключить ключи',
      verify_user: 'alex',
      verify_password: true,
    };
    await click('ssh-reload');
    await by('#ssh-pending').waitFor();
    const proof = by('#ssh-pending [data-ssh-command]');
    assert.match(
      await proof.innerText(),
      /PreferredAuthentications=password -o PubkeyAuthentication=no/,
    );
    assert.match(await by('#ssh-pending').innerText(), /по паролю в SSH-клиенте/);
    assert(await by('[data-action=ssh-accept]').isDisabled());
    await by('#ssh-pending .ssh-connect summary').click();
    await by('#ssh-pending [name=ssh-port]').fill('2215');
    assert.match(await proof.innerText(), /PubkeyAuthentication=no -p 2215/);
    await assertFit();
    const originalCommand = await proof.innerText();
    await page.setViewportSize({ width: 1440, height: 910 });
    const clock = by('#ssh-pending [data-timer]');
    await clock.filter({ hasText: 'До отката' }).waitFor();
    await click('account-language');
    let secondsLeft = 175;
    for (const [tag, label] of [
      ['de', 'Bis zur Rücknahme'],
      ['en', 'Time until rollback'],
      ['ru', 'До отката'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').press('Enter');
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await proof.innerText(), originalCommand);
      assert(await by('[data-action=ssh-accept]').isDisabled());
      const line = await clock.innerText();
      assert(line.includes(label));
      const parts = line.match(/(\d+):(\d\d)$/);
      const left = Number(parts[1]) * 60 + Number(parts[2]);
      assert(left > 0 && left <= secondsLeft);
      secondsLeft = left;
      assert.equal(writes.length, saved);
    }
    await page.keyboard.press('Escape');
    await page.setViewportSize({ width: 360, height: 800 });
    await shot('ssh-auth-check');
    config.pending = null;
    await page.goto(origin + '/#ssh-users/maria');
    await by('#ssh-access').waitFor();
    await page.goto(origin + '/#ssh-users');
    await click('ssh-policy');
    assert.equal(await field('publickey').inputValue(), 'no');
    await field('password').selectOption('no');
    assert(await by('dialog [type=submit]').isDisabled());
    await field('password').selectOption('yes');
    await field('publickey').selectOption('yes');
    await submit();
    await field('keep').waitFor();
    assert.deepEqual(requests().at(-1).d.changes, { publickey: true });
    assert.equal(writes.length, saved);
    await page.keyboard.press('Escape');
    console.log(
      'ok  explicit removal of key requirement, verified password route, no secret input, no disabled last route',
    );
    delete config.auth_controls;
    delete config.can_draft;
    delete config.root_admin;
    delete config.timed_keys;
    Object.assign(settings, { managed_keys: false, key_only: true });
    Object.assign(config, {
      settings,
      editable: false,
      prepare_root: true,
      users: [],
      reason: 'Подтверждён постоянный вход root.',
    });
    account.key_management = false;
    await page.goto(origin + '/#ssh-users/maria/add-key');
    await by('dialog').filter({ hasText: 'Перед первым ключом' }).waitFor();
    await by('dialog').filter({ hasText: 'Проверять доступ будет root' }).waitFor();
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users');
    await by('[data-action=ssh-policy][data-id=prepare]').first().click();
    assert.equal(await field('admin').count(), 0);
    assert.equal(await field('root').count(), 0);
    await submit();
    await field('keep').waitFor();
    const setup = calls.filter((v) => v.op === 'ssh-config-plan').at(-1).d;
    assert.equal(setup.verify_user, 'root');
    assert.deepEqual(setup.changes, { managed_keys: true });
    await page.keyboard.press('Escape');
    assert.equal(writes.length, saved);
    await assertFit();
    await page.goto(origin + '/#ssh-users/maria/add-key');
    await submit();
    await field('keep').check();
    await submit();
    await by('#ssh-pending').waitFor();
    config.pending.verified = true;
    settings.managed_keys = true;
    account.key_management = true;
    await click('ssh-check-now');
    await click('ssh-accept');
    await field('key').waitFor();
    await page.keyboard.press('Escape');
    assert.equal(writes.filter((w) => w.op === 'ssh-key-apply').at(-1).d.action, 'revoke');
    console.log(
      'ok  a verified first SSH setup returns directly to the key editor without applying a key',
    );
    await require('./ssh_bulk_controls.cjs')(page, assertFit);
    assert.deepEqual(errors, []);
    api.check();
    await hits();
    console.log(
      'ok  SSH setup, verified recovery, credentials, profile, MFA, scopes, sessions, terminal and selected bulk revocation',
    );
  } catch (e) {
    await shot('ssh-test-failure');
    console.error('SSH test stage', calls.map((c) => c.op).slice(-9), errors);
    throw e;
  } finally {
    await page.close();
  }
};
