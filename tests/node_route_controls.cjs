// Controlled replies for route permissions, review identity and disconnects.
// Real proxy, application and certificate traffic is verified in the Linux lab.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseLanguage = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function nodeRoutes(browser) {
  const page = await browser.newPage({
    viewport: { width: 1250, height: 850 },
    locale: 'en-US',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const finish = await startCoverage(page, 'node-route-controls');
  const base = origin + '/api/v1/';
  const by = (selector) => page.locator(selector);
  const action = (name) => '[data-action="' + name + '"]';
  const press = (selector) => by(selector).press('Enter');
  const edit = '[data-form=node-route-edit]';
  const grant = '[data-form=node-route-grant]';
  const apply = '[data-form=node-route-apply]';
  const field = (name) => by('#modal [name="' + name + '"]');
  const send = (selector) => press(selector + ' button[type=submit]');
  const cancel = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const id = 'xray:prod',
    host = 'site.example.org',
    address = '172.17.0.1:31003';
  const apps = [
    { id, template: '3x-ui', running: true, port: 0, bindings: [{ port: 9443, protocol: 'tcp' }] },
    ...['alpha:prod', 'beta:dev'].map((app) => ({
      id: app,
      template: '',
      running: true,
      port: 8080,
      bindings: [],
    })),
    { id: 'paused:prod', template: '', running: false, port: 8000, bindings: [] },
    {
      id: 'datagram:prod',
      template: '',
      running: true,
      port: 0,
      bindings: [{ port: 8081, protocol: 'udp' }],
    },
  ];
  const app = {
    id,
    project: 'xray',
    instance: 'prod',
    template: '3x-ui',
    template_hash: 'a'.repeat(64),
    version: '3.13.0',
    method: 'compose',
    service: 'app',
    source: 'templates/3x-ui/compose.yaml',
    port: 2053,
    ports: [{ host: 9443, target: 9443, protocol: 'tcp', public: false }],
    domains: [],
    variables: [],
    runtime: { running: true, release: 'f'.repeat(32), targets: [], changed: 1000 },
  };
  const node = {
    id: 'local',
    name: 'Atlas',
    version: '0.20.0-rc.1',
    local: true,
    online: true,
    control: true,
    broker: true,
    traefik_routes: true,
    snapshot: {
      host: { name: 'Atlas', capacity: 1024 ** 3, total: 1024 ** 3, cores: 2 },
      ts: Math.floor(Date.now() / 1000),
      services: {},
      free: 4 * 1024 ** 3,
      privileges: { enabled: ['network', 'route-targets', 'app-deploy'] },
    },
  };
  const rev = () => String(writes.length + 1).padStart(64, 'a');
  const uuid = '00000000-0000-4000-8000-000000000001';
  const plans = [],
    writes = [],
    queries = [];
  let reader = false,
    grantAccess = true,
    language = 'en',
    response = 'ok',
    rules = [],
    grants = [],
    running = true,
    network = true,
    dashboard = false,
    panelDomain = 'panel.example.org',
    engine = 'traefik',
    supported = true,
    grantRight = true,
    delayPlan,
    result,
    reads = 0;
  const listener = { address: '*', port: 443, protocol: 'udp', description: 'HTTP/3' };
  const generated = {
    id: 'panel.example.org',
    owner: '@panel',
    source: 'panel',
    address: '*',
    listen: 443,
    protocol: 'tcp',
    enabled: true,
    reachable: true,
    tls: 'terminate',
    destination: '127.0.0.1:8733',
    rule: { host: 'panel.example.org', kind: 'http', path: '/' },
  };
  const system = {
    ...generated,
    id: 'internal',
    owner: 'Arivo',
    source: 'system',
    listen: 28732,
    address: '127.0.0.1',
    destination: 'Traefik API',
    tls: 'none',
    rule: { host: '', kind: 'http' },
  };
  const info = () => ({
    engine,
    managed: true,
    sites: [],
    routes: [],
    route_domains: { 'vpn.test': 'host', 'dashboard.test': 'host', 'shared.test': 'path' },
    running: true,
    traefik_routes: supported,
    dashboard,
    conflicts: [],
  });
  const snapshot = () => ({
    revision: rev(),
    rules: [generated, system, ...rules],
    grants,
    apps,
    listeners: [listener],
    can_edit: !reader,
    can_delete: !reader,
    can_grant: !reader && grantRight,
    can_dashboard: !reader,
    network_enabled: network,
    external_enabled: grantAccess,
    running,
    dashboard,
    panel_domain: panelDomain,
  });
  const reply = (url, fn) =>
    page.route(base + url, async (r) =>
      r.fulfill({ json: await fn(r.request().postDataJSON() || {}) }),
    );
  const route = () => by('[data-node-rule="' + uuid + '"]');
  const load = async () => {
    if (page.url() === origin + '/#proxy') await page.reload();
    else await page.goto(origin + '/#proxy');
    await by('[data-node-rule=internal]').waitFor();
  };
  const closeSuccess = async () => {
    await by('[data-route-complete]').waitFor();
    await cancel();
  };
  const fit = async () =>
    assert(
      await page.evaluate(() =>
        [document.documentElement, ...document.querySelectorAll('dialog[open]')].every(
          (e) => e.scrollWidth <= e.clientWidth + 1,
        ),
      ),
    );
  try {
    await page.addInitScript((host) => {
      if (location.origin === host && !sessionStorage.getItem('arivo-session'))
        sessionStorage.setItem(
          'arivo-session',
          JSON.stringify({ tab: 'q'.repeat(43), node: 'local' }),
        );
    }, origin);
    await reply('auth/status', () => ({
      registered: true,
      password: true,
      access_version: 6,
      session: {
        owner: reader ? 'reader' : 'qa',
        language,
        ...(reader ? { member: 'reader' } : {}),
      },
    }));
    await reply('auth/language', (body) => ({ language: (language = body.language) }));
    await reply('panel/nodes', () => [node]);
    await reply('panel/inbox', () => ({ unread: 0, decisions: 0, items: [] }));
    await reply('panel/my-access', () => ({
      role: 'viewer',
      nodes: [node],
      groups: [],
      policy: { targets: [{ node: 'local' }], operations: ['node.proxy'], rules: [], mode: 'deny' },
    }));
    await reply('nodes/local/proxy', info);
    await reply('nodes/local/domains', () => []);
    await reply('panel/access', () => ({
      managed: true,
      local_port: 8733,
      domains: [generated.rule.host],
      domain: generated.rule.host,
      pending: '',
    }));
    await reply('panel/domain-catalog', () => ({
      names: ['vpn.test', 'dashboard.test', 'shared.test', 'unused.test'],
      zones: [],
    }));
    await reply('nodes/local/projects', () => [app]);
    await reply('nodes/local/package-requirements', () => ({
      manager: 'apt',
      tools: [{ kind: 'compose', required: true, ready: true, providers: [] }],
    }));
    await reply('nodes/local/traefik-routes', () => {
      reads++;
      return snapshot();
    });
    await reply('nodes/local/traefik-plan', async (body) => {
      assert.equal(body.revision, rev());
      assert.equal(body.request_id, undefined);
      const change = body.change;
      const preview = {
        ...body,
        plan: uuid + 'd'.repeat(64),
        expires: Math.floor(Date.now() / 1000) + 300,
        summary: 'Review server rule',
        restart: change.rule?.kind === 'udp',
        affected: ['panel.example.org'],
        blocked: [],
      };
      if (change.rule?.kind === 'reality')
        preview.target_address = change.rule.target.startsWith('grant:')
          ? '127.0.0.1:31099'
          : address;
      if (response === 'wrong-target') preview.target_address = '172.17.0.1:31004';
      if (response === 'conflict') preview.blocked = ['Conflicting host'];
      if (response === 'stale') preview.revision = 'b'.repeat(64);
      if (response === 'changed') preview.change = { ...change, op: 'delete' };
      plans.push(preview);
      if (delayPlan) await delayPlan;
      return preview;
    });
    await page.route(base + 'nodes/local/traefik-apply', async (r) => {
      const body = r.request().postDataJSON();
      const last = plans.at(-1);
      const { revision, plan, expires, change } = last;
      assert.deepEqual(body, {
        revision,
        plan,
        expires,
        change,
        confirm: true,
        request_id: body.request_id,
      });
      assert.match(body.request_id, /^[a-f0-9-]{36}$/);
      assert(!writes.some((w) => w.request_id === body.request_id));
      writes.push(body);
      if (response === 'denied')
        return r.fulfill({ status: 403, json: { error: 'No longer authorized' } });
      if (change.op === 'save') {
        const s = change.rule;
        rules = [
          {
            ...generated,
            id: uuid,
            rule: s,
            owner: s.target,
            source: 'custom',
            enabled: s.enabled,
            destination: s.target + ' · ' + s.port,
            target_address: last.target_address,
          },
        ];
      }
      if (change.op === 'delete') rules = [];
      if (change.op === 'grant')
        grants = [
          {
            id: uuid,
            target: change.target,
            port: change.port,
            protocol: change.protocol,
            reachable: true,
            xray: true,
          },
        ];
      if (change.op === 'revoke') grants = [];
      result = {
        applied: true,
        revision: rev(),
        request_id: body.request_id,
        summary: 'Applied on Atlas',
        target_address: last.target_address,
      };
      if (response === 'disconnected') return r.abort('failed');
      if (response === 'agent-lost')
        return r.fulfill({ status: 400, json: { state: 'unknown', error: 'Agent disconnected' } });
      return r.fulfill({ json: result });
    });
    await reply('nodes/local/traefik-result', (body) => {
      queries.push(body.payload);
      assert.deepEqual(body.payload, writes.at(-1));
      return response === 'disconnected' ? { state: 'running' } : { state: 'done', result };
    });

    await page.goto(origin + '/#domains/free');
    await by('.domain-entry[data-host="shared.test"]').waitFor();
    assert.deepEqual(
      await by('.domain-entry').evaluateAll((rows) => rows.map((r) => r.dataset.host)),
      ['shared.test', 'unused.test'],
    );
    await press('[data-action=assign-name][data-id="shared.test"]');
    await field('target').waitFor();
    assert.equal(await field('target').locator('option[value="@panel"]').count(), 0);
    await cancel();
    await page.goto(origin + '/#domains/panel');
    const choices = async (selector, name = 'savedHost') =>
      by(selector + ' [name=' + name + ']').evaluate((el) =>
        Array.from(el.options, (option) => option.value).filter(Boolean),
      );
    assert.deepEqual(await choices('[data-form=access-stage]'), ['unused.test']);
    await page.goto(origin + '/#domains/routes');
    const service = { id: 'docker:web', name: 'web', kind: 'docker', running: true, manage: true };
    await page.route(
      base + 'nodes/local/services',
      (r) => r.fulfill({ json: { items: [service] } }),
      {
        times: 2,
      },
    );
    for (const kind of ['tcp', 'http']) {
      await press('[data-action=new-route][data-id=' + kind + ']');
      assert.deepEqual(
        await choices('dialog[open] [data-form=save-route]', 'saved_domain'),
        kind === 'tcp' ? ['unused.test'] : ['shared.test', 'unused.test'],
      );
      await cancel();
    }
    await page.goto(origin + '/#deploy');
    assert.deepEqual(await choices('#deploy-form'), ['shared.test', 'unused.test']);
    await page.goto(origin + '/#proxy');
    await by('[data-node-rule=internal]').waitFor();
    assert.equal(await by('[data-node-rule=internal] button').count(), 0);
    assert.equal(await by(action('node-route-alias')).count(), 0);
    await by('[data-node-routes] [name=source]').selectOption('panel');
    assert.equal(await by('[data-node-rule]').count(), 1);
    await by('[data-node-routes] [name=query]').fill('nonexistent');
    assert.equal(await by('[data-node-rule]').count(), 0);
    await by('[data-node-routes] [name=query]').fill('');
    await by('[data-node-routes] [name=source]').selectOption('');
    await press(action('node-route-new'));
    await field('host').fill('app.example.org');
    await field('path').fill('/api');
    await field('target').selectOption('app:alpha:prod');
    await field('priority').fill('22');
    await field('effect').selectOption('strip');
    let resume;
    delayPlan = new Promise((resolve) => (resume = resolve));
    const request = page.waitForRequest(base + 'nodes/local/traefik-plan');
    await send(edit);
    await request;
    await field('path').fill('/changed');
    resume();
    delayPlan = null;
    await by(edit + ' [role=alert]')
      .filter({ hasText: 'Refresh' })
      .waitFor();
    assert.equal(await by(apply).count(), 0);
    await field('path').fill('/api');
    response = 'conflict';
    await send(edit);
    await by(apply).getByText('Conflicting host').waitFor();
    assert.equal(await by(apply + ' [type=submit]').count(), 0);
    await press(action('node-route-back'));
    assert.equal(await field('path').inputValue(), '/api');
    assert.equal(await field('effect').inputValue(), 'strip');
    assert.equal(await field('priority').inputValue(), '22');
    for (const mode of ['stale', 'changed']) {
      response = mode;
      await send(edit);
      await by(edit + ' [role=alert]')
        .filter({ hasText: 'Refresh' })
        .waitFor();
      assert.equal(await by(apply).count(), 0);
    }
    await field('effect').selectOption('redirect');
    await field('redirect').fill('/api/loop');
    await send(edit);
    await by(edit + ' [role=alert]')
      .filter({ hasText: 'loop' })
      .waitFor();
    await field('kind').selectOption('udp');
    await field('target').selectOption('app:datagram:prod');
    await field('listen').fill('443');
    await send(edit);
    await by(edit + ' [role=alert]')
      .filter({ hasText: 'HTTP/3' })
      .waitFor();
    await field('listen').fill('8443');
    response = 'ok';
    await send(edit);
    await by(apply)
      .getByText(/must restart/)
      .waitFor();
    assert.equal(plans.at(-1).change.rule.port, 8081);
    await cancel();
    assert.equal(writes.length, 0);

    await press(action('node-route-grant'));
    assert.equal(await field('service').locator('[value="docker:front"]').count(), 0);
    await field('service').selectOption('docker:mailer');
    assert.equal(await field('target').inputValue(), 'docker:mailer');
    await field('target').fill('systemd:x-ui.service');
    await field('port').fill('9443');
    await field('protocol').selectOption('udp');
    await send(grant);
    await by(grant + ' [role=alert]')
      .filter({ hasText: 'TCP' })
      .waitFor();
    await field('protocol').selectOption('tcp');
    await send(grant);
    await send(apply);
    await closeSuccess();
    await by('[data-node-grant]').waitFor();
    assert.deepEqual(writes.at(-1).change, {
      op: 'grant',
      target: 'systemd:x-ui.service',
      protocol: 'tcp',
      port: 9443,
    });
    assert.equal(api.commands('service-config').length, 0);
    await press(action('node-route-new'));
    await field('kind').selectOption('reality');
    await field('target').selectOption('grant:' + uuid);
    await field('host').fill(host);
    await field('landing').selectOption('alpha:prod');
    await send(edit);
    assert.equal(await by(apply + ' [data-reality-target]').innerText(), '127.0.0.1:31099');
    await cancel();
    assert.equal(writes.length, 1);

    await page.goto(origin + '/#project/' + encodeURIComponent(id));
    await press(action('project-reality'));
    assert.equal(await field('target').inputValue(), 'app:' + id);
    assert.equal(await field('port').inputValue(), '9443');
    assert.equal(await field('port').locator('[value="2053"]').count(), 0);
    assert.equal(
      await field('landing')
        .locator('[value="' + id + '"], [value="paused:prod"]')
        .count(),
      0,
    );
    await field('host').fill(host);
    await field('landing').selectOption('alpha:prod');
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await fit();
    await send(edit);
    const value = by(apply + ' [data-reality-target]');
    assert.equal(await value.innerText(), address);
    assert.equal(await value.getAttribute('tabindex'), '0');
    for (const lang of ['de', 'ru', 'en']) {
      await chooseLanguage(page, lang);
      await fit();
      assert.equal(await value.innerText(), address);
    }
    await captureScreen(page, 'node-route-reality-mobile');
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1200, height: 820 });
    response = 'disconnected';
    await send(apply);
    await by('[data-form=node-route-result]').waitFor();
    assert.equal(writes.length, 2);
    response = 'ok';
    await send('[data-form=node-route-result]');
    await by('[data-route-complete]').waitFor();
    assert.equal(await by('[data-route-complete] [data-reality-target]').innerText(), address);
    assert.deepEqual(queries, [writes[1], writes[1]]);
    const loaded = page.waitForResponse(base + 'nodes/local/projects');
    await cancel();
    await loaded;
    await press('#view:not([aria-busy]) ' + action('project-reality'));
    assert.equal(await field('landing').inputValue(), 'alpha:prod');
    await field('landing').selectOption('beta:dev');
    response = 'wrong-target';
    await send(edit);
    await by(edit + ' [role=alert]')
      .filter({ hasText: 'Refresh' })
      .waitFor();
    assert.equal(await by(apply).count(), 0);
    response = 'ok';
    await send(edit);
    assert.equal(await value.innerText(), address);
    assert.equal(plans.at(-1).change.id, uuid);
    response = 'agent-lost';
    await send(apply);
    await closeSuccess();
    response = 'ok';
    assert.equal(writes.length, 3);
    assert.deepEqual(queries.at(-1), writes[2]);
    assert.equal(writes.at(-1).change.rule.landing, 'beta:dev');
    await page.goto(origin + '/#proxy');
    await route().waitFor();
    await route().locator(action('node-route-toggle')).press('Enter');
    await by(apply).waitFor();
    assert.equal(plans.at(-1).change.rule.enabled, false);
    await send(apply);
    await closeSuccess();
    await route().getByText('Disabled').waitFor();
    await route().locator(action('node-route-delete')).press('Enter');
    await send(apply);
    await closeSuccess();
    await route().waitFor({ state: 'detached' });
    grantAccess = false;
    dashboard = true;
    running = false;
    await load();
    assert.equal(await by(action('node-route-grant')).count(), 0);
    await press(action('node-route-alias'));
    await field('host').fill('dashboard.example.org');
    await send(edit);
    await by(apply).getByText('panel.example.org', { exact: true }).first().waitFor();
    await by(apply)
      .getByText(/may start Traefik/)
      .waitFor();
    assert.equal(plans.at(-1).change.rule.kind, 'dashboard');
    await cancel();
    running = true;
    panelDomain = '';
    await load();
    assert.equal(await by(action('node-route-alias')).count(), 0);
    await by('[data-node-routes]')
      .getByText(/publish a verified panel domain/)
      .waitFor();
    await press(action('node-route-new'));
    await by(edit).waitFor();
    assert.equal(await field('kind').locator('option[value=dashboard]').count(), 0);
    await cancel();
    await press(action('node-route-revoke'));
    response = 'denied';
    await send(apply);
    await by('dialog[open] [role=alert]').filter({ hasText: 'No longer authorized' }).waitFor();
    assert.equal(await by(apply).count(), 0);
    response = 'ok';
    const refreshed = page.waitForResponse(base + 'nodes/local/traefik-routes');
    await cancel();
    await refreshed;
    await press('#view:not([aria-busy]) ' + action('node-route-new'));
    await field('host').fill('api.example.org');
    await field('path').fill('/ws');
    await field('effect').selectOption('strip');
    await field('target').selectOption('app:alpha:prod');
    await send(edit);
    response = 'disconnected';
    await send(apply);
    await by('[data-form=node-route-result]').waitFor();
    const operation = writes.at(-1);
    assert.equal(operation.change.rule.strip, true);
    assert.equal(operation.change.rule.path, '/ws');
    await cancel();
    await by(action('node-route-status')).waitFor();
    assert.equal(await by(action('node-route-new')).count(), 0);
    assert.equal(await by(action('node-route-ack')).count(), 0);
    assert.deepEqual(queries.at(-1), operation);
    const attempts = writes.length;
    const stored = () =>
      page.evaluate(() =>
        Object.entries(sessionStorage).filter(([k]) => k.startsWith('arivo-route-request:')),
      );
    const [[key, raw]] = await stored();
    assert(!key.includes('q'.repeat(43)) && !raw.includes('q'.repeat(43)));
    assert.deepEqual(JSON.parse(raw), { node: 'local', dashboard: false, payload: operation });
    await page.evaluate(
      ([key, raw]) =>
        sessionStorage.setItem(key, JSON.stringify({ ...JSON.parse(raw), node: 'other' })),
      [key, raw],
    );
    await load();
    assert.equal(await by(action('node-route-status')).count(), 0);
    await page.evaluate(([key, raw]) => sessionStorage.setItem(key, raw), [key, raw]);
    await page.reload();
    await by(action('node-route-status')).waitFor();
    assert.equal(await by(action('node-route-new')).count(), 0);
    assert.equal(await by(action('node-route-ack')).count(), 0);
    response = 'ok';
    await press(action('node-route-status'));
    await closeSuccess();
    assert.equal(writes.length, attempts);
    assert.deepEqual(queries.slice(-2), [operation, operation]);
    assert.deepEqual(await stored(), []);
    await route().getByText('api.example.org/ws').waitFor();
    await by(action('node-route-new')).waitFor();
    network = false;
    await load();
    assert.equal(await by(action('node-route-new')).count(), 0);
    await by('[data-node-routes] .node-route-section')
      .getByText(/Routing changes are disabled/)
      .waitFor();
    network = true;
    reader = true;
    grantRight = false;
    await page.evaluate(([key, raw]) => sessionStorage.setItem(key, raw), [key, raw]);
    await load();
    assert.equal(await by(action('node-route-status')).count(), 0);
    assert.deepEqual(await stored(), []);
    for (const name of [
      'node-route-new',
      'node-route-alias',
      'node-route-edit',
      'node-route-grant',
      'node-route-revoke',
      'choose-proxy',
    ])
      assert.equal(await by(action(name)).count(), 0);
    await by('[data-node-routes]')
      .getByText(/You can view routes/)
      .waitFor();
    const before = reads;
    reader = false;
    supported = false;
    await page.reload();
    await by('[data-node-routes]')
      .getByText(/Update the agent/)
      .waitFor();
    engine = 'caddy';
    await page.reload();
    await by('.gateway-main').waitFor();
    assert.equal(await by('[data-node-routes]').count(), 0);
    assert.equal(reads, before);
    api.check();
    await finish();
    console.log(
      'ok  node routes, private grants, REALITY target, review, recovery, role limits and keyboard',
    );
  } finally {
    await page.close();
  }
};
