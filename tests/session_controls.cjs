// Session boundaries and asynchronous work that outlives a view or dialog.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');

module.exports = async function sessionControls(browser) {
  const page = await browser.newPage({ locale: 'ru-RU' });
  const hits = await require('./ui_coverage.cjs').startCoverage(page, 'session-controls');
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const by = (s) => page.locator(s);
  const action = (name) => by('[data-action="' + name + '"]').first();
  const go = (hash) => page.goto(origin + '/#' + hash);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const hide = (hidden) =>
    page.evaluate((hidden) => {
      if (hidden) Object.defineProperty(document, 'hidden', { value: true, configurable: true });
      else delete document.hidden;
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  const dismiss = async () => {
    await page.keyboard.press('Escape');
    await by('#modal:not([open]):empty').waitFor({ state: 'attached' });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  };
  const account = async () => {
    await action('account').click();
    await by('#modal[open]').waitFor();
  };
  const login = async (beforeOverview) => {
    await by('[data-form=handoff] [name=code]').fill('transition');
    const submit = by('[data-form=handoff] [type=submit]');
    if (beforeOverview) await beforeOverview(submit);
    else await submit.click();
    await by('.hero').waitFor();
    assert.equal(new URL(page.url()).hash, '#overview');
    assert.equal(await by('.nodeSelect').inputValue(), 'local');
  };
  try {
    await page.clock.install();
    await page.route(origin + '/api/v1/auth/logout', (r) => r.fulfill({ json: { ok: true } }));
    const project = 'project/site%3Aprod';
    await page.route(origin + '/projects.js', (route) => route.fulfill({ status: 429 }), {
      times: 1,
    });
    await go(project);
    const retry = by('#initial-retry button');
    await retry.waitFor({ state: 'attached' });
    // Finish the CSS delay without depending on the browser wall clock.
    await retry.evaluate((b) => b.form.getAnimations().forEach((a) => a.finish()));
    assert.equal(api.commands('auth/status').length, 0);
    await retry.press('Enter');
    await by('[data-form=handoff]').waitFor();
    assert.equal(new URL(page.url()).hash, '#' + project);
    assert.equal(await retry.count(), 0);
    console.log('ok  a failed JS import offers a native reload that keeps the page fragment');
    // Keep the first authenticated read pending after the profile loads.
    const nodes = origin + '/api/v1/panel/nodes';
    let resumeNodes;
    const pendingNodes = new Promise((resolve) => (resumeNodes = resolve));
    await page.route(
      nodes,
      async (r) => {
        await pendingNodes;
        await r.fallback();
      },
      { times: 1 },
    );
    await login(async (submit) => {
      try {
        const [request] = await Promise.all([page.waitForRequest(nodes), submit.click()]);
        assert.equal(request.headers()['x-arivo-language'], 'ru');
        assert.equal(await by('html').getAttribute('lang'), 'ru');
        assert.equal(await by('#view [role=status]').innerText(), 'Подключение к Arivo…');
      } finally {
        resumeNodes();
      }
    });
    for (const expired of [false, true]) {
      // The old select may still be mounted when a back navigation returns.
      // Wait for the selected server and its replacement overview together.
      await by('.nodeSelect').selectOption('edge', { force: true });
      await page.waitForFunction(
        () =>
          document.querySelector('.nodeSelect')?.value === 'edge' &&
          !!document.querySelector('#view:not([aria-busy]) .hero'),
      );
      if (!expired) {
        const list = origin + '/api/v1/panel/nodes';
        const agent = origin + '/api/v1/nodes/edge/**';
        await page.route(list, (route) =>
          route.fulfill({
            json: [
              { id: 'local', local: true, online: true, control: true },
              {
                id: 'edge',
                name: 'Edge',
                control: true,
                online: false,
                version: null,
                snapshot: null,
              },
            ],
          }),
        );
        await page.route(agent, (route) =>
          route.fulfill({ status: 400, json: { error: 'Агент не в сети' } }),
        );
        await hits(true);
        await page.reload();
        await by('#view .page-error [data-action=retry]').waitFor();
        await by('.server-switch[data-online=false]').waitFor();
        await page.unroute(list);
        await page.unroute(agent);
        await by('#view .page-error [data-action=retry]').click();
        await by('#view:not([aria-busy]) .hero').waitFor();
        await by('.server-switch[data-online=true]').waitFor();
        assert.equal(await by('.nodeSelect').inputValue(), 'edge');
      }
      await go(project);
      await action('update-git').waitFor();
      await hits(true);
      await page.reload();
      await action('update-git').waitFor();
      assert.equal(await by('.nodeSelect').inputValue(), 'edge');
      if (expired) {
        await page.route(
          origin + '/api/v1/nodes/edge/projects',
          (r) => r.fulfill({ status: 401, json: {} }),
          { times: 1 },
        );
        await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
      } else {
        await go('edit-project/site%3Aprod');
        await by('#deploy-form').waitFor();
        await account();
        const status = origin + '/api/v1/auth/status';
        let resume;
        const held = new Promise((resolve) => (resume = resolve));
        await page.route(
          status,
          async (route) => {
            await held;
            await route.fallback();
          },
          { times: 1 },
        );
        try {
          const [request] = await Promise.all([
            page.waitForRequest(status),
            action('sign-out').click(),
          ]);
          assert.equal(request.headers()['x-arivo-language'], 'en');
          assert.equal(await by('#view #deploy-form').count(), 0);
          assert.equal(await by('#view [role=status]').innerText(), 'Connecting to Arivo…');
          assert.equal(await by('html').getAttribute('lang'), 'en');
          assert.equal(await by('#side > *,#head > *,#modal[open],#modal > *').count(), 0);
        } finally {
          resume();
        }
      }
      await login();
      if (!expired) {
        await page.goBack();
        await page.waitForURL(/#overview$/);
        await by('.hero').waitFor();
        assert.equal(await action('update-git').count(), 0);
      }
    }
    assert.equal(api.commands('deploy').length, 0);
    assert.equal(api.commands('lifecycle').length, 0);
    console.log(
      'ok  browser_fresh_login_logout_and_expiry_discard_node_targets_but_reload_keeps_them',
    );

    const job = {
      id: 'deploy-1',
      operation: 'deploy',
      state: 'running',
      target: 'site:prod',
      method: 'compose',
      started: Math.floor(Date.now() / 1000),
    };
    api.jobs.push(job);
    await go('edit-project/site%3Aprod');
    // Reload the actual editor after its read-only preflight has finished.
    await by('#view:not([aria-busy]) #deploy-form [name=branch]').waitFor();
    await hits(true);
    await page.reload();
    await by('#deploy-form [type=submit]:disabled').waitFor();
    await hide(true);
    job.state = 'done';
    await hide(false);
    await by('[data-job=deploy-1][data-state=done]').waitFor();
    await by('#deploy-form [type=submit]:enabled').waitFor();
    const branch = by('#deploy-form [name=branch]');
    await branch.fill('my-draft');
    await hide(true);
    const next = { ...job, id: 'deploy-2', state: 'running' };
    api.jobs.push(next);
    await hide(false);
    await by('[data-job=deploy-2][data-state=running]').waitFor();
    await hide(true);
    next.state = 'failed';
    await hide(false);
    await by('[data-job=deploy-2][data-state=failed]').waitFor();
    assert.equal(await branch.inputValue(), 'my-draft');
    console.log('ok  browser_return_from_deploy_unlocks_editor_and_keeps_dirty_drafts');

    for (const samePage of [true, false]) {
      await go(project);
      const url = origin + '/api/v1/nodes/local/deploy';
      let release;
      const delayed = new Promise((resolve) => (release = resolve));
      await page.route(url, async (route) => route.fulfill({ json: await delayed }), { times: 1 });
      await action('update-git').click();
      await Promise.all([page.waitForRequest(url), by('#modal [data-action=confirm]').click()]);
      await by('#modal:not([open]):empty').waitFor({ state: 'attached' });
      if (!samePage) await go('cleanup');
      await action(samePage ? 'download-source' : 'cleanup-config').click();
      const input = by(samePage ? '#modal [name=lines]' : '#modal [name=days0]');
      if (samePage) await input.selectOption('500', { force: true });
      else await input.fill('37');
      release({
        id: 'site:prod',
        version: samePage ? 'v1' : 'v2',
        publish: 0,
        domains: [],
        runtime: { running: true },
      });
      await by('#deploy-dock [data-state=done]')
        .filter({ hasText: samePage ? 'Версия v1' : 'Версия v2' })
        .waitFor();
      assert.ok(await by('#modal[open]').isVisible());
      assert.equal(await input.inputValue(), samePage ? '500' : '37');
      await dismiss();
    }
    console.log('ok  browser_delayed_git_reply_keeps_replacement_dialog_on_same_and_other_routes');

    // Keep an SSE response open without sending new snapshots.
    await page.evaluate(() => {
      const fetch = window.fetch;
      window.subscriptions = 0;
      window.fetch = async (url, options) => {
        const res = await fetch(url, options);
        if (!String(url).endsWith('/stream')) return res;
        const sample = JSON.parse((await res.text()).slice(5));
        return new Response(
          new ReadableStream({
            start(c) {
              window.subscriptions++;
              const send = (line) => c.enqueue(new TextEncoder().encode(line + '\n\n'));
              window.emitSample = (age) =>
                send(
                  'data: ' + JSON.stringify({ ...sample, ts: Math.floor(Date.now() / 1000) - age }),
                );
              window.emitSample(0);
              const timer = setInterval(() => send(': heartbeat'), 12000);
              options.signal.addEventListener(
                'abort',
                () => {
                  clearInterval(timer);
                  window.subscriptions--;
                  c.close();
                },
                { once: true },
              );
            },
          }),
        );
      };
    });
    await go('monitor');
    await page.waitForFunction(() => window.subscriptions === 1);
    const stale = by('#connection').filter({ hasText: 'Данные устарели' });
    await page.clock.fastForward(36000);
    await stale.waitFor();
    await page.evaluate(() => window.emitSample(32));
    await by('#connection').waitFor({ state: 'hidden' });
    await page.clock.fastForward(3500);
    await stale.waitFor();
    await by('.server-switch[data-stale]').filter({ hasText: 'Нет свежих метрик' }).waitFor();
    const beforeRefresh = api.commands('deploy').length;
    // Open a running project while no fresh metric is available. The project
    // request still succeeds. The next SSE must leave the controls usable.
    await go(project);
    await by('#view:not([aria-busy]) .projectHeader').waitFor();
    await page.waitForFunction(() => window.subscriptions === 1);
    await by('.server-switch[data-online=true]:not([data-stale])').waitFor();
    await action('update-git').waitFor();
    assert.equal(api.commands('deploy').length, beforeRefresh);
    await go('monitor');
    await by('#view:not([aria-busy]) #metric-grid').waitFor();
    await page.waitForFunction(() => window.subscriptions === 1);
    console.log('ok  a late metric never disables a responsive project');
    await page.evaluate(() => window.emitSample(0));
    await by('#connection').waitFor({ state: 'hidden' });
    await account();
    for (let i = 0; i < 2; i++) {
      await hide(true);
      await hide(false);
      assert.equal(await page.evaluate(() => window.subscriptions), 0);
    }
    await dismiss();
    await page.waitForFunction(() => window.subscriptions === 1);
    console.log('ok  browser_quiet_stream_expires_recovers_and_resumes_once_after_dialog');

    await go('updates');
    await action('plan-release').click();
    await by('#modal [data-action=confirm]').click();
    await by('#view span.gold')
      .filter({ hasText: /^Обновление$/ })
      .waitFor();
    await account();
    const polls = api.commands('panel/release').length;
    await page.clock.fastForward(6000);
    assert.equal(api.commands('panel/release').length, polls);
    await dismiss();
    await action('retry-upgrade').waitFor();
    assert.equal(api.commands('panel/release').length, polls + 1);
    assert.equal(api.commands('panel/start-release').length, 1);
    await page.clock.fastForward(36000);
    assert.equal(await by('#connection').isVisible(), false);
    assert.equal(await page.evaluate(() => window.subscriptions), 0);
    console.log('ok  browser_missed_release_poll_resumes_once_without_resubmitting');
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
    let trafficReads = 0;
    await page.route(origin + '/api/v1/nodes/local/traffic', (route) => {
      trafficReads++;
      const period = route.request().postDataJSON().period;
      const measured = period === 'hour';
      return route.fulfill({
        json: {
          iface: 'eth0',
          interfaces: ['eth0'],
          month_rx: 60000000,
          month_tx: 0,
          by_app: {},
          window: 300,
          speed: measured ? 1000000 : 200000,
          coverage: measured ? 60 / 3600 : period === 'week' ? 60 / 604800 : null,
          points: [
            {
              ts: Math.floor(Date.now() / 1000) - 600,
              rx: 60000000,
              tx: 0,
              seconds: measured ? 60 : 300,
              coverage: measured ? 0.2 : undefined,
            },
          ],
        },
      });
    });
    await go('traffic/eth0/hour');
    await by('.readings').filter({ hasText: '8 Мбит/с' }).waitFor();
    // A delayed scroll from focus would dismiss the tooltip after Home.
    await by('#traffic-bars').evaluate((plot) => plot.focus({ preventScroll: true }));
    await page.keyboard.press('Home');
    const observation = new Intl.NumberFormat('ru', {
      style: 'percent',
      maximumFractionDigits: 1,
    }).format(0.2);
    await by('#arivoSample')
      .filter({ hasText: observation + ' периода' })
      .waitFor();
    assert.match(await by('#arivoSample').innerText(), /8 Мбит\/с/);
    const bars = async () =>
      by('#traffic-bars rect').evaluateAll((rects) => rects.map((r) => r.getAttribute('height')));
    const heights = await bars();
    const reads = trafficReads;
    for (const [tag, label] of [
      ['de', 'Gesendet und empfangen'],
      ['en', 'Sent and received'],
      ['ru', 'Передано и получено'],
    ]) {
      await action('account-language').click();
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-id=' + tag + '][aria-pressed=true]').waitFor();
      await dismiss();
      assert.equal(await by('#traffic-bars').getAttribute('aria-label'), label);
      assert.equal(trafficReads, reads);
      assert.deepEqual(await bars(), heights);
      assert.equal(
        await by('[data-action=traffic-period][aria-pressed=true]').getAttribute('data-id'),
        'hour',
      );
      assert.ok(
        (await by('.readings').innerText()).includes(tag === 'ru' ? '8 Мбит/с' : '8 Mbit/s'),
      );
    }
    await go('traffic/eth0/week');
    const threshold = new Intl.NumberFormat('ru', {
      style: 'percent',
      maximumFractionDigits: 1,
    }).format(0.001);
    await by('#view small')
      .filter({ hasText: '<' + threshold + ' периода' })
      .waitFor();
    await go('traffic/eth0/month');
    await by('#view small').filter({ hasText: 'Расчёт по календарному времени' }).waitFor();
    assert.match(await by('.readings').innerText(), /1,6 Мбит\/с/);
    console.log('ok  browser_traffic_separates_measured_rates_from_calendar_estimates');
    await require('./page_recovery.cjs')(page, api, hits, hide);
    api.check();
    await hits();
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
};
