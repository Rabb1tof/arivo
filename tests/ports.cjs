// Isolated browser contract. All requests, including static assets, are intercepted.
const { withPage } = require('./ui_runner.cjs');
const assert = require('node:assert/strict');
const path = require('node:path');
const chooseInDialog = require('./dialog_language.cjs');
const { fixture, origin } = require('./control_fixture.cjs');

const dockerWarning = 'Docker может публиковать этот порт независимо от UFW.';
const localWarning = 'Локальная служба сама по себе не станет доступна извне.';
const manual = {
  id: 'manual',
  family: 0,
  policy: 'allow',
  protocol: 'tcp',
  port: '2244',
  destination: '0.0.0.0/0',
  source: '192.0.2.0/24',
  source_port: 'any',
  profile: '',
  source_profile: '',
  logging: '',
  direction: 'in',
  comment: 'Office <img src=broken>',
  owner: 'UFW · своё правило',
  labels: { owner: { key: 'server.port.custom', args: {} } },
  editable: true,
};
const listener = {
  port: 2244,
  protocol: 'tcp',
  address: '0.0.0.0',
  family: 0,
  local: false,
  process: 'sshd',
  service: 'ssh.service',
  container: '',
  rules: ['manual'],
};
const inventory = {
  active: true,
  default: 'deny',
  ipv6: true,
  reason: '',
  warnings: [],
  unknown: [],
  apps: { 2244: ['SSH'], 443: ['site:prod · shop.example.test'] },
  listeners: [
    listener,
    {
      ...listener,
      port: 443,
      process: 'traefik',
      service: 'arivo-traefik.service',
      rules: ['site'],
    },
    {
      ...listener,
      port: 5353,
      protocol: 'udp',
      address: '::',
      family: 1,
      process: 'avahi-daemon',
      service: '',
      rules: [],
    },
    {
      ...listener,
      port: 9000,
      process: '',
      service: '',
      address: '127.0.0.1',
      local: true,
      container: 'media',
      target: 8080,
      rules: [],
    },
  ],
  rules: [
    manual,
    {
      ...manual,
      id: 'site',
      port: '443',
      source: '0.0.0.0/0',
      comment: '',
      owner: 'Arivo · вручную',
      labels: { owner: { key: 'server.port.manual_owner', args: {} } },
    },
    { ...manual, id: 'out', port: '3000:3100', direction: 'out', editable: false, comment: '' },
  ],
};

async function run(browser) {
  await withPage(browser, 1280, 840, async (page) => {
    page.setDefaultTimeout(8000);
    const api = await fixture(page);
    const hits = await require('./ui_coverage.cjs').startCoverage(page, 'ports');
    const calls = [];
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
    let pending = null;
    await page.route(origin + '/api/v1/nodes/*/ports*', (route) => {
      const req = route.request();
      const [node, op] = new URL(req.url()).pathname.split('/').slice(-2);
      const body = req.postDataJSON();
      const time = Math.floor(Date.now() / 1000);
      calls.push({ node, op, body });
      if (op === 'ports')
        return route.fulfill({
          json: body.check
            ? { decision: 'allow', rule: 'manual', warnings: [] }
            : {
                ...inventory,
                pending,
                time,
                ...(node === 'local' ? { active: false, reason: 'UFW выключен.' } : {}),
              },
        });
      const change = body.change;
      if (op === 'ports-preview' && change.action === 'add' && change.policy === 'allow')
        return route.fulfill({
          json: {
            key: 'open-media',
            before: null,
            default: 'deny',
            after: ['0.0.0.0/0', '::/0'].map((source, family) => ({
              ...manual,
              ...change,
              family,
              source,
              destination: source,
              comment: 'Arivo Ports',
            })),
            warnings: [dockerWarning, localWarning],
            warnings_labels: [
              { key: 'server.port.publish', args: {} },
              { key: 'server.port.local', args: {} },
            ],
            affected: [
              'TCP 9000 · 127.0.0.1 · Docker · media → 8080',
              'TCP 9000 · Unknown process',
            ],
            affected_labels: [
              null,
              {
                key: 'server.port.app',
                args: {
                  transport: 'TCP',
                  number: '9000',
                  service: { key: 'server.port.unknown', args: {} },
                },
              },
            ],
            overlap: [],
          },
        });
      if (op === 'ports-preview')
        return route.fulfill({
          json: {
            key: 'checked',
            before: change.rule ? manual : null,
            default: 'deny',
            after: change.action === 'delete' ? [] : [{ ...manual, ...change }],
            warnings: [],
            affected: ['TCP 2244 · SSH'],
            overlap: ['192.0.2.0/24'],
          },
        });
      if (op === 'ports-apply')
        pending = {
          kind: 'ports',
          ticket: 'timer',
          deadline: time + 150,
          summary: 'Ограничение SSH',
        };
      else pending = null;
      return route.fulfill({ json: { pending, ok: true } });
    });
    const by = (selector) => page.locator(selector);
    const click = (key) =>
      by('[data-action="' + key + '"]')
        .first()
        .click();
    const screen = async (label) => {
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        label,
      );
      if (process.env.ARIVO_SCREENSHOTS)
        await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
    };
    // The fixture recognizes this synthetic tab token on all three nodes.
    await page.addInitScript((origin) => {
      const node = new URL(location.href).searchParams.get('node');
      if (location.origin === origin)
        sessionStorage.setItem('arivo-session', JSON.stringify({ tab: 's'.repeat(43), node }));
    }, origin);
    const load = async (node) => {
      await page.goto(origin + '/?node=' + node + '#ports');
      await by('.port-panel').waitFor();
    };
    await load('edge');
    assert.equal(await by('.port-row').count(), 4);
    assert.match(await by('#port-rows').textContent(), /Docker.*media/);
    for (const width of [2560, 1280]) {
      await page.setViewportSize({ width, height: 900 });
      const row = by('.port-row').first();
      const incoming = await row.locator('[data-action=incoming-port]').boundingBox();
      const settings = await row.locator('[data-action=port-bind]').boundingBox();
      assert.equal(settings.y, incoming.y, 'TCP actions must stay in the same row');
      assert.ok(settings.x > incoming.x);
      await screen(width === 2560 ? 'ports-wide' : 'ports');
    }
    await page.setViewportSize({ width: 1280, height: 840 });

    const start = calls.length;
    await click('port-open');
    assert.equal(await by('dialog [name=port]').inputValue(), '');
    assert.equal(await by('dialog [name=policy]').inputValue(), 'allow');
    assert.equal(await by('dialog [name=scope]').inputValue(), 'any');
    await by('dialog [name=port]').fill('9000');
    const editor = await by('dialog [name=port]').elementHandle();
    for (const [tag, name] of [
      ['de', 'Port oder Bereich'],
      ['en', 'Port or range'],
      ['ru', 'Порт или диапазон'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('dialog').innerText()).includes(name));
      assert.equal(await editor.inputValue(), '9000');
      assert.equal(await by('dialog [name=scope]').inputValue(), 'any');
      assert.equal(await by('dialog [name=policy]').inputValue(), 'allow');
      assert.equal(await by('dialog [name=protocol]').inputValue(), 'tcp');
    }
    assert.equal(calls.length, start);
    await by('dialog button[type=submit]').click();
    const commit = by('#port-commit');
    await commit.waitFor();
    assert.deepEqual(calls[start].body.change, {
      action: 'add',
      rule: '',
      port: '9000',
      protocol: 'tcp',
      policy: 'allow',
      source: 'any',
    });
    const review = by('[data-form=port-apply]');
    assert.match(await review.innerText(), /9000 · TCP · IPv4/);
    assert.match(await review.innerText(), /9000 · TCP · IPv6/);
    assert.match(await review.innerText(), /Docker · media → 8080/);
    assert.deepEqual(await review.locator('small.gold').allInnerTexts(), [
      dockerWarning,
      localWarning,
    ]);
    assert.ok(await review.locator('.port-warning').isVisible());
    const consent = review.locator('[name=acknowledged]');
    const initialSize = page.viewportSize();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, button, warning, service, docker] of [
      [
        'de',
        'Vorübergehend anwenden',
        'Serverzugriff verlieren',
        'Unbekannter Prozess',
        'unabhängig von UFW',
      ],
      ['en', 'Apply temporarily', 'lose access', 'Unknown process', 'independently of UFW'],
      ['ru', 'Применить временно', 'потерять доступ', 'Процесс не определён', dockerWarning],
    ]) {
      await chooseInDialog(page, tag);
      const text = await review.innerText();
      for (const token of [
        '150',
        warning,
        service,
        docker,
        '9000 · TCP · IPv4',
        '9000 · TCP · IPv6',
        'Docker · media → 8080',
      ])
        assert(text.includes(token), token);
      assert.equal(await commit.innerText(), button);
      assert(await commit.isDisabled());
      assert(!(await consent.isChecked()));
      assert.equal(calls.length, start + 1);
      assert(
        await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'port dialog width ' + tag,
      );
      await consent.scrollIntoViewIfNeeded();
      await screen('ports-consent-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize(initialSize);
    assert.ok(await commit.isDisabled());
    await consent.check();
    assert.ok(await commit.isEnabled());
    await consent.uncheck();
    assert.ok(await commit.isDisabled());
    await review.getByRole('button', { name: 'Отмена' }).click();
    await review.waitFor({ state: 'detached' });
    assert.deepEqual(
      calls.slice(start).map((c) => c.op),
      ['ports-preview'],
    );
    assert.equal(await by('.port-pending').count(), 0);
    console.log('ok  open_port_preview_warns_about_docker_and_cancel_sends_no_changes');
    await by('#head [data-action=theme]:visible').first().click();
    await screen('ports-light');
    await by('#head [data-action=theme]:visible').first().click();
    await click('port-bind');
    assert.equal(await by('dialog [name=source]').inputValue(), '192.0.2.0/24');
    assert.equal(await by('dialog [name=scope]').inputValue(), 'network');
    await page.keyboard.press('Escape');
    await click('port-check');
    await by('dialog [name=source]').fill('192.0.2.9');
    await by('dialog [name=port]').fill('2244');
    await by('dialog button[type=submit]').click();
    await by('#port-result b').waitFor();
    assert.match(await by('#port-result').textContent(), /Разрешено/);
    await page.keyboard.press('Escape');
    await by('[data-action=ports-tab][data-id=rules]').click();
    await by('#port-query').fill('3050');
    assert.equal(await by('.port-row').count(), 1);
    assert.equal(await by('[data-action=port-edit]').count(), 0);
    await by('#port-query').fill('2244');
    assert.equal(await by('#port-rows img').count(), 0);
    await click('port-edit');
    assert.equal(await by('dialog [name=source]').inputValue(), '192.0.2.0/24');
    await by('dialog [name=policy]').selectOption('deny');
    await by('dialog button[type=submit]').click();
    await commit.waitFor();
    assert.ok(await commit.isDisabled());
    assert.match(await by('dialog').textContent(), /SSH/);
    assert.equal(calls.filter((c) => c.op === 'ports-apply').length, 0);
    await screen('ports-warning');
    await by('dialog [name=acknowledged]').check();
    await commit.click();
    await by('.port-pending').waitFor();
    const sent = calls.filter((c) => c.op === 'ports-apply');
    assert.equal(sent.length, 1);
    assert.ok(sent[0].body.acknowledged);
    assert.equal(sent[0].body.key, 'checked');
    assert.equal(sent[0].body.change.rule, 'manual');
    await hits(true);
    await page.reload();
    await by('.port-pending').waitFor();
    await click('ports-confirm');
    await by('.port-pending').waitFor({ state: 'detached' });
    const confirm = calls.findIndex((c) => c.op === 'ports-confirm');
    assert.equal(calls[confirm].body.ticket, 'timer');
    assert.equal(calls[confirm - 1].op, 'ports');
    await page.setViewportSize({ width: 375, height: 812 });
    await screen('ports-phone');
    await page.setViewportSize({ width: 320, height: 680 });
    await screen('ports-narrow');
    await by('[data-action=ports-tab][data-id=rules]').click();
    await click('port-delete');
    await by('#port-commit').waitFor();
    assert.ok(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await by('dialog [name=acknowledged]').check();
    await commit.click();
    await click('ports-cancel');
    await by('.port-pending').waitFor({ state: 'detached' });
    assert.equal(calls.filter((c) => c.op === 'ports-cancel').length, 1);
    await click('port-deny');
    assert.equal(await by('dialog [name=policy]').inputValue(), 'deny');
    await by('dialog [name=port]').fill('9000-9010');
    await by('dialog [name=scope]').selectOption('network');
    await by('dialog [name=source]').fill('any');
    await by('dialog button[type=submit]').click();
    assert.match(await by('dialog [role=alert]').textContent(), /CIDR/);
    await by('dialog [name=source]').fill('192.0.2.0/24');
    await by('dialog button[type=submit]').click();
    await commit.waitFor();
    assert.ok(await commit.isDisabled());
    await page.keyboard.press('Escape');
    assert.ok(calls.every((c) => c.node === 'edge'));
    console.log('ok  selected_node_manual_rule_disclaimer_reconnect_confirm_and_cancel');
    for (const node of ['watch', 'local']) {
      await hits(true);
      await load(node);
      assert.equal(calls.at(-1).node, node);
      assert.equal(await by('[data-action=port-open],[data-action=port-deny]').count(), 0);
      await by('[data-action=ports-tab][data-id=rules]').click();
      assert.equal(await by('[data-action=port-edit],[data-action=port-delete]').count(), 0);
      assert.match(
        await by('.port-panel').textContent(),
        node === 'watch' ? /Только наблюдение/ : /UFW выключен/,
      );
    }
    await hits(true);
    await load('edge');
    await click('port-open');
    await by('dialog [name=port]').fill('8181');
    const parent = by('#modal[open] [data-form=port-editor]');
    api.firewall({ target: '@panel', ports: [80, 443] });
    const preview = () =>
      page.evaluate(async () => {
        const { reviewPorts } = await import('/firewall.js');
        void reviewPorts('@panel', 'local', false);
      });
    await preview();
    const child = by('dialog.firewall-review[open]');
    await child.waitFor();
    assert(
      await child.locator('[data-firewall-skip]').evaluate((el) => el === document.activeElement),
    );
    for (const [tag, title] of [
      ['de', 'Serverports'],
      ['en', 'Server ports'],
      ['ru', 'Порты сервера'],
    ]) {
      await child.locator('[data-action=dialog-language]').press('Enter');
      await child.locator('[data-action=choose-language][data-id=' + tag + ']').press('Enter');
      await by(
        'html[lang=' + tag + '] .firewall-review [data-language-picker] [aria-busy=false]',
      ).waitFor();
      await child.locator('[data-action=dialog-language]').press('Enter');
      assert.equal(await child.getAttribute('aria-label'), title);
      assert((await child.innerText()).includes('80, 443'));
      assert(await parent.evaluate((el) => el.elements.port.value === '8181'));
      assert.equal(api.commands('route-firewall').length, 1);
      assert(await child.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    }
    await child.locator('[data-firewall-skip]').click();
    await child.waitFor({ state: 'hidden' });
    assert.equal(await parent.locator('[name=port]').inputValue(), '8181');
    assert.equal(api.commands('route-firewall').length, 1);
    await preview();
    await child.waitFor();
    await child.locator('[data-firewall-apply]').click();
    const applied = child.locator('strong[role=status]');
    await applied.waitFor();
    for (const [tag, message] of [
      ['ru', 'UFW разрешает подключения с любых IPv4-адресов к 192.0.2.2 по TCP · порты 80, 443.'],
      ['en', 'UFW allows inbound TCP traffic from any IPv4 address to 192.0.2.2 on ports 80, 443.'],
      [
        'de',
        'UFW erlaubt Verbindungen von allen IPv4-Adressen zu den TCP-Ports 80, 443 auf 192.0.2.2.',
      ],
      ['ru', 'UFW разрешает подключения с любых IPv4-адресов к 192.0.2.2 по TCP · порты 80, 443.'],
    ]) {
      if ((await by('html').getAttribute('lang')) !== tag) {
        await child.locator('[data-action=dialog-language]').press('Enter');
        await child.locator('[data-action=choose-language][data-id=' + tag + ']').press('Enter');
        await by(
          'html[lang=' + tag + '] .firewall-review [data-language-picker] [aria-busy=false]',
        ).waitFor();
        await child.locator('[data-action=dialog-language]').press('Enter');
      }
      assert.equal(await applied.innerText(), message);
      assert.equal(api.commands('route-firewall').filter((row) => row.confirmation).length, 1);
    }
    await child.locator('[data-firewall-skip]').click();
    await child.waitFor({ state: 'detached' });
    for (const event of ['server-changing', 'session-ended']) {
      await preview();
      await child.waitFor();
      await page.evaluate((name) => window.dispatchEvent(new Event(name)), event);
      await by('dialog.firewall-review').waitFor({ state: 'detached' });
    }
    assert.deepEqual(
      api.commands('route-firewall').map((r) => r.confirmation),
      [undefined, undefined, 'approved-plan', undefined, undefined],
    );
    const wait = Promise.withResolvers();
    const started = page.waitForRequest('**/nodes/local/route-firewall');
    await page.route(
      origin + '/api/v1/nodes/local/route-firewall',
      async (r) => {
        await wait.promise;
        return r.fallback();
      },
      { times: 1 },
    );
    await page.evaluate(async () => {
      const { reviewPorts } = await import('/firewall.js');
      void reviewPorts('@panel', 'local', false).then(() => {
        document.documentElement.dataset.lateReview = 'done';
      });
    });
    try {
      await started;
      await page.evaluate(() => window.dispatchEvent(new Event('session-ended')));
    } finally {
      wait.resolve();
    }
    await by('html[data-late-review=done]').waitFor();
    assert.equal(await child.count(), 0);
    assert.equal(api.commands('route-firewall').filter((r) => r.confirmation).length, 1);
    api.check();
    await hits();
    console.log('ok  read_only_agent_and_inactive_ufw_no_mutation_controls');
  });
}
module.exports = run;
if (require.main === module) require('./ui_runner.cjs').main('ports');
