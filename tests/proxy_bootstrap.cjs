// The HTML has loaded on F5 but the listener can change before auth/status,
// nodes or settings returns. Never repeat the original switch or login.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');

module.exports = async function proxyBootstrap(browser) {
  const page = await browser.newPage();
  const hits = await require('./ui_coverage.cjs').startCoverage(page, 'proxy-bootstrap');
  page.setDefaultTimeout(10000);
  try {
    const api = await fixture(page);
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const attempts = { 'auth/status': 0, 'panel/nodes': 0, 'panel/settings': 0 };
    const op = {
      request_id: '13b23c3c-dabc-48ac-b010-c4b92437ce7b',
      action: 'proxy-apply',
      engine: 'traefik',
    };
    await page.addInitScript(
      ({ host, op }) => {
        if (location.origin !== host) return;
        sessionStorage.setItem('arivo-session', JSON.stringify({ tab: 's'.repeat(43) }));
        if (location.search === '?switch')
          sessionStorage.setItem(
            'arivo-proxy-transition:local',
            JSON.stringify({ ...op, started: Date.now() }),
          );
      },
      { host: origin, op },
    );
    const nodes = Promise.withResolvers();
    for (const path of Object.keys(attempts))
      await page.route(origin + '/api/v1/' + path, async (route) => {
        if (++attempts[path] > 1) {
          if (path === 'panel/nodes') await nodes.promise;
          return route.fallback();
        }
        if (path === 'auth/status') return route.abort('connectionreset');
        return route.fulfill({
          status: path === 'panel/nodes' ? 502 : 404,
          body: 'Gateway restarting',
        });
      });
    await page.route(origin + '/api/v1/nodes/local/proxy', (route) =>
      route.fulfill({
        json: {
          running: true,
          engine: 'caddy',
          trial: 'traefik',
          transition: { ...op, state: 'done' },
          pending: { kind: 'proxy', ticket: 'fixture-only', deadline: 150 },
          time: 0,
        },
      }),
    );
    const retryNodes = page.waitForRequest(
      (r) => r.url() === origin + '/api/v1/panel/nodes' && attempts['panel/nodes'] === 1,
    );
    await page.goto(origin + '/?switch#proxy');
    await page.getByText('Восстанавливаем связь с панелью…', { exact: true }).waitFor();
    await retryNodes;
    // The owner checks another tab while the panel is still loading its nodes.
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { value: true, configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
      delete document.hidden;
      document.dispatchEvent(new Event('visibilitychange'));
    });
    const premature = await page.locator('.nodeSelect').count();
    nodes.resolve();
    assert.equal(premature, 0, 'An unfinished bootstrap must not render an empty server list');
    await page.locator('.proxy-pending [data-action=keep-switch]').waitFor();
    assert.deepEqual(attempts, { 'auth/status': 2, 'panel/nodes': 2, 'panel/settings': 2 });
    assert.equal(api.commands('deployment-tasks').length, 1, 'Only start() restores the jobs');
    for (const action of ['proxy-apply', 'proxy-confirm', 'proxy-cancel', 'auth/login'])
      assert.equal(api.commands(action).length, 0);
    console.log('ok  proxy_bootstrap_tab_return_keeps_inflight_node_retry_and_pending_trial');
    // The failed bootstrap is terminal. A late gateway failure on a sibling
    // request must not replace the retry button with another loading screen.
    let unblock;
    const gate = new Promise((resolve) => {
      unblock = resolve;
    });
    await page.route(origin + '/api/v1/panel/nodes', (r) =>
      r.fulfill({ status: 403, json: { error: 'Доступ к узлам запрещён' } }),
    );
    await page.route(origin + '/api/v1/panel/settings', async (r) => {
      await gate;
      return r.fulfill({ status: 502, body: 'Gateway restarting' });
    });
    // Let an already dispatched response arrive even after the failed
    // bootstrap cancels its sibling. Check both cancellation and the late 502.
    await page.addInitScript(() => {
      const fetch = window.fetch;
      window.fetch = (url, options) => {
        if (url !== '/api/v1/panel/settings') return fetch(url, options);
        window.settingsRead = options.signal;
        return fetch(url, { ...options, signal: undefined });
      };
    });
    await hits(true);
    await page.reload({ waitUntil: 'domcontentloaded' });
    const retry = page.locator('[data-action=retry-start]');
    await retry.waitFor();
    assert.ok(await page.evaluate(() => window.settingsRead.aborted));
    const late = page.waitForResponse(origin + '/api/v1/panel/settings');
    unblock();
    await (await late).finished();
    await page.evaluate(() => new Promise(requestAnimationFrame));
    assert.ok(await retry.isVisible());
    console.log('ok  proxy_bootstrap_late_gateway_error_cannot_hide_retry');
    // A real API refusal must not keep retrying or clear an existing session.
    await page.route(origin + '/api/v1/auth/status', (r) =>
      r.fulfill({ status: 403, json: { error: 'Доступ к панели запрещён' } }),
    );
    await hits(true);
    await page.reload();
    await page.getByText('Доступ к панели запрещён', { exact: true }).waitFor();
    assert.deepEqual(errors, []);
    api.check();
    await hits();
    console.log('ok  proxy_bootstrap_recovers_three_reads_after_F5_without_replaying_writes');
  } finally {
    await page.close();
  }
};
