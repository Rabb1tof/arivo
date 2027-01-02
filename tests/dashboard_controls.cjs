// Scoped requests, the real opaque frame and a controlled dashboard module.
// The installed lab exercises the pinned binary and the real control listener.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseLanguage = require('./dialog_language.cjs');

module.exports = async function dashboardControls(browser) {
  const page = await browser.newPage({ locale: 'en', viewport: { width: 1200, height: 840 } });
  const api = await fixture(page);
  const coverage = await startCoverage(page, 'dashboard-controls');
  page.setDefaultTimeout(9500);
  const by = (s) => page.locator(s);
  const toggle = '[data-action=dashboard-toggle]';
  const open = '[data-action=dashboard-open]';
  const confirm = '[data-form=dashboard-confirm] [type=submit]';
  const frame = '#traefik-dashboard';
  const token = 'd'.repeat(43);
  const root = origin + '/api/v1/';
  const writes = [],
    reads = [],
    receipts = [],
    external = [];
  let releaseFirst;
  const firstReply = new Promise((resolve) => (releaseFirst = resolve));
  let waitForReceipt = false;
  const enabled = { local: false, edge: true };
  let busy = true,
    refusedPath;
  const resources = {
    routers: { total: 1, warnings: 0, errors: 0 },
    middlewares: { total: 1, warnings: 0, errors: 0 },
    services: { total: 1, warnings: 0, errors: 0 },
  };
  let allowed = true,
    login = false,
    viewer = false,
    network = true;
  const identity = () => ({
    owner: 'owner',
    language: 'en',
    ...(viewer ? { member: 'reader' } : {}),
  });
  const module = process.env.ARIVO_DASHBOARD_ASSET
    ? fs.readFileSync(process.env.ARIVO_DASHBOARD_ASSET)
    : Buffer.from(`const version = await fetch(window.APIUrl+'version').then(r=>r.json());
      const rows = await fetch('/api/http/routers?page=1&per_page=10');
      if(rows.headers.get('X-Next-Page')!=='1') throw Error('missing pagination');
      document.getElementById('root').textContent = version.Version+' · '+(await rows.json())[0].rule;`);
  if (process.env.ARIVO_DASHBOARD_ASSET)
    assert.equal(
      createHash('sha256').update(module).digest('hex'),
      '932c2bcb06f7e41a9d298e74e409b01ea9cfea8263ffd23253ea1b0827995248',
    );
  const probe = fs.readFileSync(path.join(__dirname, '../src/dashboard/frame.js'), 'utf8');
  const reply = (url, callback) =>
    page.route(root + url, (r) => r.fulfill({ json: callback(r.request().postDataJSON()) }));
  const status = (id) => ({
    id,
    name: id,
    online: true,
    control: true,
    local: id === 'local',
    version: '0.20.0-rc.1',
    broker: true,
    traefik_routes: true,
    snapshot: {
      host: { name: id, total: 2 ** 30, capacity: 4 * 2 ** 30, cores: 2 },
      ts: Math.floor(Date.now() / 1000),
      services: {},
      privileges: { enabled: ['network'] },
    },
  });
  try {
    await page.clock.install();
    page.on('request', (r) => {
      if (!r.url().startsWith(origin + '/') && !r.url().startsWith('blob:'))
        external.push(new URL(r.url()).origin);
    });
    await reply('auth/status', () => ({
      registered: true,
      password: true,
      access_version: 7,
      session: login ? identity() : null,
    }));
    await reply('auth/login', () => {
      login = true;
      return { ...identity(), token };
    });
    await reply('auth/logout', () => {
      login = false;
      return { ok: true };
    });
    await reply('auth/language', (body) => ({ language: body.language }));
    await reply('panel/nodes', () => [status('local'), status('edge')]);
    await reply('panel/my-access', () => ({
      role: 'viewer',
      nodes: [status('edge')],
      groups: [],
      policy: { targets: [{ node: 'edge' }], operations: ['node.proxy'], rules: [], mode: 'deny' },
    }));
    await reply('panel/inbox', () => ({ items: [], unread: 0, decisions: 0 }));
    await page.route(origin + '/traefik-frame', (r) => {
      assert(!r.request().headers().authorization);
      return r.fulfill({
        contentType: 'text/html',
        headers: {
          'X-Frame-Options': 'SAMEORIGIN',
          'Content-Security-Policy':
            "default-src 'none'; script-src 'nonce-bm9uY2U=' blob:; style-src 'unsafe-inline'; img-src data: blob:; font-src data: blob:; connect-src 'none'; frame-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'; sandbox allow-scripts",
        },
        body:
          '<!doctype html><html lang="en"><body><div id="root"></div><script nonce="bm9uY2U=">' +
          probe +
          '</script></body></html>',
      });
    });
    for (const node of ['local', 'edge']) {
      const path = 'nodes/' + node + '/';
      await reply(path + 'proxy', () => ({
        engine: 'traefik',
        managed: true,
        running: true,
        version: '3.8.3',
        pinned_version: '3.8.3',
        traefik_routes: true,
        dashboard: enabled[node],
        sites: [],
        routes: [],
        conflicts: [],
        pending: null,
      }));
      await reply(path + 'traefik-routes', () => ({
        revision: 'a'.repeat(64),
        dashboard: enabled[node],
        running: true,
        network_enabled: network,
        external_enabled: false,
        can_edit: !viewer,
        can_delete: !viewer,
        can_grant: !viewer,
        can_dashboard: !viewer,
        panel_domain: 'panel.arivo.test',
        apps: [],
        grants: [],
        listeners: [],
        rules: [],
      }));
      await page.route(root + path + 'traefik-dashboard-set', (r) => {
        const payload = r.request().postDataJSON();
        assert.equal(payload.expected, enabled[node]);
        assert.equal(payload.confirm, true);
        assert.equal(payload.enabled, !enabled[node]);
        writes.push(payload);
        enabled[node] = payload.enabled;
        if (writes.length === 1) return firstReply.then(() => r.abort('failed'));
        if (writes.length === 2) return r.fulfill({ json: { applied: true } });
        if (waitForReceipt) return r.abort('failed');
        return r.fulfill({
          json: { applied: true, dashboard: enabled[node], request_id: payload.request_id },
        });
      });
      await reply(path + 'traefik-result', (body) => {
        receipts.push(body);
        if (waitForReceipt) return { state: 'running' };
        return {
          state: 'done',
          result: { applied: true, dashboard: enabled[node], request_id: body.payload.request_id },
        };
      });
      await page.route(root + path + 'traefik-dashboard', (r) => {
        assert(login);
        assert.equal(r.request().headers().authorization, 'Bearer ' + token);
        const data = r.request().postDataJSON();
        reads.push([node, data]);
        if (!allowed || !enabled[node])
          return r.fulfill({ status: 403, json: { error: 'No proxy read access' } });
        if (busy && data.resource === 'api') {
          busy = false;
          refusedPath = data.path;
          return r.fulfill({ status: 429, json: { error: 'Temporarily busy' } });
        }
        if (data.resource === 'script')
          return r.fulfill({ json: { script: module.toString('base64') } });
        if (data.resource === 'status') return r.fulfill({ json: { dashboard: true } });
        const endpoint = data.path.split('?')[0].replaceAll('%40', '@');
        const item = {
          name: 'notes@file',
          provider: 'file',
          service: 'notes@file',
          entryPoints: ['secure'],
          using: ['secure'],
          rule: 'Host(`notes.test`)',
          status: 'enabled',
          priority: 10,
        };
        const service = {
          name: 'notes@file',
          provider: 'file',
          status: 'enabled',
          type: 'loadbalancer',
          loadBalancer: { servers: [{ url: '#abcdef012345:8174' }] },
          serverStatus: { '#abcdef012345:8174': 'UP' },
          usedBy: ['notes@file'],
        };
        const middleware = {
          name: 'strip@file',
          status: 'enabled',
          provider: 'file',
          type: 'stripPrefix',
        };
        const body = {
          '/api/version': { Version: '3.8.3', disableDashboardAd: true },
          '/api/entrypoints': [{ name: 'secure', address: ':443' }],
          '/api/entrypoints/secure': { name: 'secure', address: ':443' },
          '/api/overview': {
            http: resources,
            tcp: resources,
            udp: resources,
            providers: ['file'],
            features: { metrics: '', tracing: '', accessLog: false },
          },
          '/api/http/routers': [item],
          '/api/http/routers/notes@file': item,
          '/api/http/services': [service],
          '/api/http/services/notes@file': service,
          '/api/http/middlewares': [middleware],
          '/api/http/middlewares/strip@file': middleware,
        }[endpoint];
        assert.notEqual(body, undefined, endpoint);
        return r.fulfill({ json: { data: body, next: 1 } });
      });
    }
    await page.goto(origin + '/#traefik-dashboard/edge');
    await by('[data-form=login] [name=password]').fill('disposable-password-for-ui');
    assert.equal(reads.length, 0);
    await by('[data-form=login] [type=submit]').press('Enter');
    await by(frame).waitFor();
    assert.equal(page.url(), origin + '/traefik.html#edge');
    assert.equal(await by('#side,#head,.card').count(), 0);
    assert.equal(
      await by(frame).evaluate(
        (el) => el.clientHeight === innerHeight && el.clientWidth === innerWidth,
      ),
      true,
    );
    assert.equal(await by(frame).getAttribute('sandbox'), 'allow-scripts');
    assert.equal(await by(frame).getAttribute('title'), 'Traefik Dashboard');
    const child = page.frameLocator(frame);
    if (process.env.ARIVO_DASHBOARD_ASSET) {
      await child.getByText('Entrypoints', { exact: true }).first().waitFor();
      await child.locator('a[href="#/http/routers"]').first().click();
    }
    await child
      .getByText(/notes\.test/)
      .first()
      .waitFor();
    if (process.env.ARIVO_DASHBOARD_ASSET) {
      for (const [section, label] of [
        ['middlewares', /strip/],
        ['services', /notes/],
      ]) {
        await child
          .locator('a[href="#/http/' + section + '"]')
          .first()
          .click();
        await child.getByText(label).first().waitFor();
        assert(reads.some(([, request]) => request.path?.startsWith('/api/http/' + section)));
      }
      await child.getByText(/notes/).first().click();
      await child.getByText(/8174/).first().waitFor();
    }
    assert(reads.length >= 4 && reads.every(([node]) => node === 'edge'));
    assert(!busy);
    assert(reads.filter(([, body]) => body.path === refusedPath).length >= 2);
    assert(!JSON.stringify(reads).includes(token));
    assert.equal(
      await child.locator('body').evaluate(() => {
        try {
          return parent.sessionStorage.getItem('arivo-session');
        } catch {
          return 'isolated';
        }
      }),
      'isolated',
    );
    assert.equal(
      await child.locator('body').evaluate(() => window.localStorage.getItem('arivo-session')),
      null,
    );
    await page.setViewportSize({ width: 320, height: 680 });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    allowed = false;
    await page.clock.fastForward(11000);
    await by(frame).waitFor({ state: 'detached' });
    await by('#dashboard-host [data-action=retry]').waitFor();
    // Collect the standalone document before the panel replaces it.
    // Chromium can discard the detached page's V8 script counters.
    await coverage(true);
    allowed = true;
    await page.setViewportSize({ width: 1200, height: 840 });
    await page.goto(origin + '/#proxy');
    await page.evaluate(() => {
      navigator.clipboard.writeText = async (value) => {
        document.documentElement.dataset.dashboardLink = value;
      };
    });
    await by('[data-action=dashboard-copy]').press('Enter');
    assert.equal(
      await by('html').getAttribute('data-dashboard-link'),
      origin + '/traefik.html#edge',
    );
    assert.equal(await by('[data-action=node-route-alias]').count(), 0);
    await by('[data-node-routes]')
      .getByText(/only on the panel server/)
      .waitFor();
    await by('[data-action=node-route-new]').press('Enter');
    await by('[data-form=node-route-edit]').waitFor();
    assert.equal(await by('select[name=kind] option[value=dashboard]').count(), 0);
    await page.keyboard.press('Escape');
    await by(toggle).press('Space');
    await page.setViewportSize({ width: 320, height: 680 });
    for (const [locale, text] of [
      ['de', 'deaktivieren'],
      ['ru', 'Выключить'],
      ['en', 'Disable'],
    ]) {
      await chooseLanguage(page, locale);
      assert((await by('dialog[open]').innerText()).includes(text));
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'detached' });
    assert(await by(toggle).evaluate((el) => el === document.activeElement));
    await page.setViewportSize({ width: 1200, height: 840 });
    assert.equal(writes.length, 0);
    await by(toggle).press('Enter');
    const firstPost = page.waitForRequest(root + 'nodes/edge/traefik-dashboard-set');
    await by(confirm).press('Enter');
    await firstPost;
    await page.keyboard.press('Escape');
    await by('[data-dashboard-pending]').waitFor();
    assert(await by(toggle).isDisabled());
    await by('[data-action=node-route-new]').press('Enter');
    const routeDraft = by('[data-form=node-route-edit] [name=host]');
    await routeDraft.fill('notes.test');
    const firstStatus = page.waitForResponse(root + 'nodes/edge/traefik-result');
    releaseFirst();
    await firstStatus;
    await page.waitForFunction(
      () => !Object.keys(sessionStorage).some((k) => k.startsWith('arivo-route-request:')),
    );
    assert.equal(await routeDraft.inputValue(), 'notes.test');
    await page.keyboard.press('Escape');
    await by(toggle + '[aria-checked=false]').waitFor();
    await by(toggle + ':enabled').waitFor();
    assert.equal(writes.length, 1);
    assert.deepEqual(receipts, [{ dashboard: true, payload: writes[0] }]);
    assert(await by(open).isDisabled());
    await by(toggle).press('Enter');
    await by(confirm).press('Enter');
    await by(toggle + '[aria-checked=true]').waitFor();
    assert.equal(writes.length, 2);
    assert.deepEqual(
      receipts,
      writes.map((payload) => ({ dashboard: true, payload })),
    );
    assert.equal(enabled.local, false);
    // A hard reload loses JS memory. Poll the exact original request,
    // and never send a second toggle to discover the current setting.
    waitForReceipt = true;
    await by(toggle).press('Enter');
    const running = page.waitForResponse(root + 'nodes/edge/traefik-result');
    await by(confirm).press('Enter');
    await running;
    const held = writes[2];
    const [[storage, raw]] = await page.evaluate(() =>
      Object.entries(sessionStorage).filter(([k]) => k.startsWith('arivo-route-request:')),
    );
    assert(!storage.includes(token) && !raw.includes(token));
    assert.deepEqual(JSON.parse(raw), { node: 'edge', dashboard: true, payload: held });
    await page.reload();
    await by('[data-action=dashboard-status]').waitFor();
    assert(await by(toggle).isDisabled());
    assert.equal(await by('[data-action=dashboard-ack]').count(), 0);
    waitForReceipt = false;
    await by('[data-action=dashboard-status]').press('Enter');
    await by(toggle + '[aria-checked=false]:enabled').waitFor();
    assert.equal(writes.length, 3);
    assert.deepEqual(receipts.at(-1), { dashboard: true, payload: held });
    await by(toggle).press('Enter');
    await by(confirm).press('Enter');
    await by(toggle + '[aria-checked=true]:enabled').waitFor();
    assert.equal(writes.length, 4);
    // Both an explicit recheck and a dismissed confirmation must retain the
    // server's explanation without replaying the toggle or losing the tab.
    await page.evaluate(([key, data]) => sessionStorage.setItem(key, data), [storage, raw]);
    await page.route(
      root + 'nodes/edge/traefik-result',
      (r) =>
        r.fulfill({
          json: { state: 'failed', error: 'Prior operation rejected' },
        }),
      { times: 1 },
    );
    await page.reload();
    await by('[data-action=dashboard-status]').click();
    await by('#toast').filter({ hasText: 'Prior operation rejected' }).waitFor();
    assert.equal(await page.evaluate((k) => sessionStorage.getItem(k), storage), null);
    let answer;
    const refused = new Promise((resolve) => {
      answer = resolve;
    });
    await page.route(
      root + 'nodes/edge/traefik-dashboard-set',
      async (r) => {
        await refused;
        return r.fulfill({ status: 400, json: { error: 'Current operation rejected' } });
      },
      { times: 1 },
    );
    const sent = page.waitForRequest(root + 'nodes/edge/traefik-dashboard-set');
    await by(toggle + ':enabled').press('Enter');
    await by(confirm).press('Enter');
    await sent;
    await page.keyboard.press('Escape');
    await by('[data-dashboard-pending]').waitFor();
    answer();
    await by('#toast').filter({ hasText: 'Current operation rejected' }).waitFor();
    assert.equal(writes.length, 4);
    await by(toggle + '[aria-checked=true]:enabled').waitFor();
    network = false;
    await page.reload();
    await by(toggle + '[disabled]').waitFor();
    assert(await by(open).isEnabled());
    network = true;
    await by(open).press('Enter');
    await by(frame).waitFor();
    await page.evaluate(([storage, raw]) => sessionStorage.setItem(storage, raw), [storage, raw]);
    assert.equal(await by('#side').count(), 0);
    await page.goto(origin + '/#proxy');
    await by('#side [data-action=account]').click();
    await by('dialog [data-action=sign-out]').first().click();
    await by('[data-form=login]').waitFor();
    assert.equal(await by(frame).count(), 0);
    assert.equal(await page.evaluate((k) => sessionStorage.getItem(k), storage), null);
    viewer = true;
    await page.goto(origin + '/#traefik-dashboard/local');
    await page.goto(origin + '/#traefik-dashboard/edge');
    // Saving a choice made on the login screen can outlive sign-in.
    // Keep a failed save actionable before leaving the panel document.
    const preference = Promise.withResolvers();
    const selected = [];
    await page.route(root + 'auth/language', async (r) => {
      const body = r.request().postDataJSON();
      selected.push(body.language);
      if (selected.length > 1) return r.fulfill({ json: body });
      await preference.promise;
      return r.fulfill({ status: 400, json: { error: 'Preference unavailable' } });
    });
    const locale = by('[data-language-picker=login] select');
    await locale.selectOption('de');
    await by('html[lang=de] [data-language-picker=login] select:enabled').waitFor();
    const started = page.waitForRequest(root + 'auth/language');
    await by('[data-form=login] [name=password]').fill('disposable-reader-password-for-ui');
    await by('[data-form=login] [type=submit]').press('Enter');
    await started;
    await by('#side [data-action=account]').waitFor();
    assert.equal(page.url(), origin + '/#traefik-dashboard/edge');
    preference.resolve();
    const retryLanguage = by('#view [data-action=retry-language]');
    await retryLanguage.waitFor();
    assert.deepEqual(selected, ['de']);
    assert.equal(await by(frame).count(), 0);
    await retryLanguage.press('Enter');
    await retryLanguage.waitFor({ state: 'hidden' });
    await by('#view .language-options[aria-busy=false]').waitFor();
    assert.deepEqual(selected, ['de', 'de']);
    await by('#view [data-action=retry]').press('Enter');
    await by(frame).waitFor();
    assert.equal(page.url(), origin + '/traefik.html#edge');
    await page.goto(origin + '/#proxy');
    await by(toggle + '[disabled]').waitFor();
    assert(await by(open).isEnabled());
    assert.equal(writes.length, 4);
    assert.deepEqual(external, []);
    api.check();
    await coverage();
    console.log(
      'ok  Dashboard bookmark, sandbox, keyboard, per-node toggle, interrupted response, revocation and logout',
    );
  } finally {
    await page.close();
  }
};
