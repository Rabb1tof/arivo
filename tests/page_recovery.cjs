// Use the authenticated tab from session_controls with a fresh document.
// A response can stall before headers, while reading JSON or between SSE packets.
const assert = require('node:assert/strict');
const { origin } = require('./control_fixture.cjs');

module.exports = async function pageRecovery(page, api, hits, hide) {
  const by = (s) => page.locator(s);
  const ready = (s) =>
    by('#view:not([aria-busy]) ' + s)
      .first()
      .waitFor();
  const go = (hash) => page.evaluate((hash) => (location.hash = hash), hash);
  const held = () => page.waitForFunction(() => window.held?.signal);
  const hold = (path, late = false) =>
    page.evaluate(([path, late]) => window.hold(path, late), [path, late]);
  const release = async () => {
    assert.ok(await page.evaluate(() => window.held.signal.aborted));
    await page.evaluate(() => window.held.finish());
    await page.evaluate(() => new Promise(requestAnimationFrame));
  };
  const writes = () =>
    ['deploy', 'lifecycle', 'panel/start-release', 'proxy-apply', 'auth/handoff'].map(
      (name) => api.commands(name).length,
    );
  const before = writes();
  await hits(true);
  await page.addInitScript(() => {
    const fetch = window.fetch;
    window.hold = (path, late) => {
      window.held = { path: '/api/v1/' + path, late };
    };
    window.hold('auth/status');
    window.fetch = async (url, options) => {
      const held = window.held;
      if (held?.path !== url || held.signal) return fetch(url, options);
      if (held.late) {
        // Simulate a reply already in flight when the user changes servers.
        held.signal = options.signal;
        await new Promise((resolve) => (held.finish = resolve));
        return new Response('{}', { status: 401 });
      }
      const response = await fetch(url, options);
      const body = await response.text();
      return new Response(
        new ReadableStream({
          start(controller) {
            held.signal = options.signal;
            const bytes = new TextEncoder().encode(body);
            controller.enqueue(bytes.slice(0, 1));
            held.finish = () => {
              controller.enqueue(bytes.slice(1));
              controller.close();
            };
          },
        }),
        { status: response.status },
      );
    };
  });
  await page.goto(origin + '/?recovery#overview');
  await held();
  await page.clock.fastForward(16000);
  await by('[data-action=retry-auth]').waitFor();
  await release();
  await hold('panel/settings');
  await by('[data-action=retry-auth]').click();
  await held();
  await page.clock.fastForward(16000);
  await by('#view [data-action=retry-start]').waitFor();
  assert.equal(await by('.page-wait').count(), 0);
  await release();
  await by('#view [data-action=retry-start]').click();
  await ready('.hero');
  console.log('ok  a stalled status or settings body allows retry without signing in twice');

  await hold('panel/nodes', true);
  const select = (node) => by('.nodeSelect').selectOption(node, { force: true });
  await select('edge');
  await held();
  await page.clock.fastForward(3100);
  await by('.page-wait [data-action=retry-start]').waitFor();
  await select('local');
  await ready('.hero');
  await release();
  assert.equal(await by('.nodeSelect').inputValue(), 'local');
  assert.equal(await by('.page-wait').count(), 0);
  assert.ok(await by('.hero').isVisible());
  await hold('panel/settings', true);
  await page.route(
    origin + '/api/v1/panel/nodes',
    async (route) => {
      await held();
      return route.fulfill({ status: 403, json: { error: 'Access denied' } });
    },
    { times: 1 },
  );
  await select('edge');
  await ready('[data-action=retry-start]');
  await release();
  assert.equal(await by('.quick-actions, [data-form=handoff]').count(), 0);
  await select('local');
  await ready('.hero');
  for (const [path, route] of [
    ['auth/status', 'addresses'],
    ['auth/account', 'settings'],
  ]) {
    await hold(path, true);
    await go(route);
    await held();
    await go('overview');
    await ready('.hero');
    await release();
    assert.ok(await by('.hero').isVisible());
  }
  console.log('ok  switching servers or pages discards a late unauthorized reply');

  const project = 'project/site%3Aprod';
  // Both servers have site:prod. Reloading a task link while /nodes is
  // pending must never open the namesake on the previously selected server.
  const projectReads = [];
  const recordProject = (req) => {
    const node = /\/nodes\/(local|edge)\/projects$/.exec(req.url())?.[1];
    if (node) projectReads.push(node);
  };
  page.on('request', recordProject);
  for (const revoked of [false, true]) {
    assert.equal(await by('.nodeSelect').inputValue(), 'local');
    projectReads.length = 0;
    await hold('panel/nodes', true);
    await page.evaluate(() =>
      window.dispatchEvent(
        new CustomEvent('task-open', {
          detail: { node: 'edge', route: 'project', id: 'site:prod' },
        }),
      ),
    );
    await held();
    assert.equal(new URL(page.url()).hash, '#' + project);
    assert.deepEqual(projectReads, []);
    assert.equal(await by('.projectHeader,.quick-actions').count(), 0);
    if (revoked)
      await page.route(
        origin + '/api/v1/panel/nodes',
        (route) => route.fulfill({ json: [{ id: 'local', local: true, online: true }] }),
        { times: 1 },
      );
    await hits(true);
    await page.reload();
    await held();
    await page.evaluate(() => window.held.finish());
    await ready(revoked ? '.hero' : '.projectHeader');
    assert.equal(new URL(page.url()).hash, revoked ? '#overview' : '#' + project);
    assert.equal(await by('.nodeSelect').inputValue(), revoked ? 'local' : 'edge');
    assert.deepEqual(projectReads, revoked ? ['local'] : ['edge']);
    if (revoked) assert.equal(await by('[data-action=update-git]').count(), 0);
    else {
      await select('local');
      await ready('.hero');
    }
  }
  page.off('request', recordProject);
  assert.deepEqual(writes(), before);
  console.log('ok  a reload during a task jump keeps its server or discards a revoked target');

  await go(project);
  await ready('.projectHeader');
  await hide(true);
  await hold('nodes/local/projects');
  await hide(false);
  await held();
  await page.clock.fastForward(3100);
  await by('#view[aria-busy] .projectHeader[inert]').waitFor();
  const retry = by('.page-wait [data-action=retry]');
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 320, height: 640 });
  await retry.focus();
  assert.equal(
    await retry.evaluate(
      (b) => b === document.activeElement && b.getBoundingClientRect().right <= innerWidth,
    ),
    true,
  );
  await retry.press('Enter');
  await ready('.projectHeader');
  await release();
  await page.setViewportSize(viewport);
  assert.equal(await by('#view [inert], .page-wait').count(), 0);

  await hold('nodes/local/projects');
  await hide(true);
  await hide(false);
  await held();
  await page.clock.fastForward(61000);
  await ready('.page-error [data-action=retry]');
  assert.match(await by('.page-error').innerText(), /Сервер не ответил вовремя/);
  await release();
  await by('.page-error [data-action=retry]').click();
  await ready('.projectHeader');
  assert.deepEqual(writes(), before);
  console.log(
    'ok  slow project reads stay inert, expose keyboard retry and recover without a write',
  );

  const projects = origin + '/api/v1/nodes/local/projects';
  const online = () =>
    page.evaluate(() => {
      window.dispatchEvent(new Event('online'));
      window.dispatchEvent(new Event('online'));
    });
  await page.route(projects, (r) => r.abort('internetdisconnected'), { times: 1 });
  await go('projects');
  await ready('.page-error');
  const reads = api.commands('projects').length;
  await online();
  await ready('[data-action=go][data-id=deploy]');
  assert.equal(api.commands('projects').length, reads + 1);
  await page.route(projects, (r) => r.fulfill({ status: 403, json: { error: 'Access denied' } }), {
    times: 1,
  });
  await go(project);
  await ready('.page-error');
  await online();
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.ok(await by('#view:not([aria-busy]) .page-error').isVisible());
  assert.equal(api.commands('projects').length, reads + 1);
  await hold('nodes/local/history');
  await page.route(
    origin + '/api/v1/nodes/local/overview',
    async (route) => {
      await held();
      return route.fulfill({ status: 200, body: '' });
    },
    { times: 1 },
  );
  await go('overview');
  await ready('.page-error');
  await by('.page-error').filter({ hasText: 'Не удалось получить данные' }).waitFor();
  await release();
  console.log('ok  reconnect resumes a failed read once and leaves an access denial alone');

  const streamUrl = origin + '/api/v1/nodes/local/stream';
  let denials = 0;
  const denyStream = (route) => {
    denials++;
    return route.fulfill({
      status: 403,
      json: { presentation: { key: 'server.api.metrics', args: {} } },
    });
  };
  await page.route(streamUrl, denyStream);
  for (const stalled of [false, true]) {
    if (stalled) await hold('nodes/local/stream');
    await by('.page-error [data-action=retry]').click();
    if (stalled) {
      await held();
      await page.clock.fastForward(3100);
      await release();
    }
    await ready('.page-error [data-action=retry]');
    await by('.page-error')
      .filter({ hasText: stalled ? 'Недостаточно прав' : 'Нет доступа к потоку метрик' })
      .waitFor();
    await hide(true);
    await hide(false);
    await online();
    await page.clock.fastForward(48000);
    assert.equal(denials, stalled ? 2 : 1);
    await by('#side [data-action=rail]').click();
    assert.equal(await by('.hero,.quick-actions,#metric-grid').count(), 0);
  }
  const checked = api.commands('panel/nodes').length;
  await page.unroute(streamUrl, denyStream);
  await by('.page-error').getByRole('button', { name: 'Проверить доступ' }).press('Enter');
  await ready('.hero');
  assert.equal(api.commands('panel/nodes').length, checked + 1);
  assert.deepEqual(writes(), before);
  console.log('ok  a denied metrics stream stops until the user checks access again');

  await go('edit-project/site%3Aprod');
  await ready('#deploy-form [name=branch]');
  const input = by('#deploy-form [name=branch]');
  await input.fill('saved-draft');
  await hide(true);
  await page.evaluate(() => window.dispatchEvent(new Event('background-refresh')));
  await hide(false);
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.equal(await input.inputValue(), 'saved-draft');
  assert.equal(await by('#view[aria-busy]').count(), 0);
  console.log('ok  a queued background refresh on tab return preserves a draft');

  await page.evaluate(() => {
    const fetch = window.fetch;
    window.streamCount = { total: 0, active: 0 };
    window.fetch = async (url, options) => {
      const res = await fetch(url, options);
      if (!String(url).endsWith('/stream')) return res;
      const sample = JSON.parse((await res.text()).slice(5));
      return new Response(
        new ReadableStream({
          start(c) {
            const n = ++window.streamCount.total;
            window.streamCount.active++;
            const text = JSON.stringify({ ...sample, ts: Math.floor(Date.now() / 1000) });
            c.enqueue(new TextEncoder().encode('data: ' + text + '\n\n'));
            const timer =
              n > 1 &&
              setInterval(() => c.enqueue(new TextEncoder().encode(': keepalive\n\n')), 12000);
            options.signal.addEventListener(
              'abort',
              () => {
                clearInterval(timer);
                window.streamCount.active--;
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
  const count = (total, active) =>
    page.waitForFunction(
      ([total, active]) =>
        window.streamCount.total === total && window.streamCount.active === active,
      [total, active],
    );
  await count(1, 1);
  await page.clock.fastForward(46000);
  await count(1, 0);
  await page.clock.fastForward(3100);
  await count(2, 1);
  await by('.server-switch[data-connection-state=online]').waitFor();
  for (let i = 0; i < 5; i++) await page.clock.fastForward(12000);
  await count(2, 1);
  await by('.server-switch[data-stale]').waitFor();
  await hide(true);
  await page.clock.fastForward(60000);
  await count(2, 0);
  await hide(false);
  await count(3, 1);
  await go('projects');
  await ready('[data-action=go][data-id=deploy]');
  await page.clock.fastForward(60000);
  await count(3, 0);
  assert.deepEqual(writes(), before);
  console.log('ok  an idle stream reconnects once, keeps live heartbeats and stops on page exit');

  await hold('nodes/local/projects');
  await go(project);
  await held();
  await page.clock.fastForward(3100);
  await by('.page-wait').waitFor();
  await by('[data-action=account]').click();
  await by('dialog [data-action=sign-out]').first().click();
  await by('[data-form=handoff]').waitFor();
  await release();
  await online();
  await page.clock.fastForward(65000);
  assert.equal(await by('.page-wait, .projectHeader, #side > *, #view[aria-busy]').count(), 0);
  assert.ok(await by('[data-form=handoff]').isVisible());
  assert.deepEqual(writes(), before);
  console.log('ok  signing out discards a pending read and all its recovery controls');
};
