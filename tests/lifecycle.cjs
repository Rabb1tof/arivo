// Simulate a proxy closing a POST as it restarts. Only reads may be retried.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');

module.exports = async function lifecycle(browser) {
  const page = await browser.newPage({ locale: 'ru-RU' });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const hits = await startCoverage(page, 'lifecycle');
  const app = {
    project: 'shop',
    instance: 'prod',
    id: 'shop:prod',
    method: 'compose',
    version: 'v2',
    source: 'compose.yaml',
    domains: [],
    variables: [],
    port: 8080,
    runtime: {
      release: 'r2',
      previous: 'r1',
      changed: 1700000000,
      targets: ['docker:front'],
      running: true,
    },
  };
  const path = origin + '/api/v1/nodes/';
  const sent = [],
    reads = [],
    history = [];
  let mode = 'ack',
    status,
    finish;
  const by = (s) => page.locator(s);
  const button = (action) =>
    by('#view [data-action="' + action + '"][data-id="' + app.id + '"]').first();
  const go = (hash) => page.goto(origin + '/#' + hash);
  const open = 'project/shop%3Aprod';
  const notice = (state) => by('#deploy-dock [data-state=' + state + ']').last();
  await page.addInitScript(() => {
    if (!sessionStorage.getItem('arivo-session'))
      sessionStorage.setItem(
        'arivo-session',
        JSON.stringify({ tab: 'l'.repeat(43), node: 'local' }),
      );
  });
  page.on('request', (r) => {
    if (r.isNavigationRequest()) history.push(r.url());
  });
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  await page.route(path + '*/projects', (r) => r.fulfill({ json: [app] }));
  await page.route(path + '*/lifecycle', (r) => {
    const req = r.request(),
      body = req.postDataJSON();
    sent.push({
      body,
      task: req.headers()['x-arivo-task'],
      node: new URL(req.url()).pathname.split('/').at(-2),
    });
    status = 'running';
    if (mode === 'drop') return r.abort('connectionclosed');
    if (mode === 'unknown')
      return r.fulfill({
        status: 400,
        json: { state: 'unknown', error: 'Нет подтверждения операции' },
      });
    if (mode === 'pending')
      return r.fulfill({
        status: 400,
        json: { state: 'unknown', code: 'task_pending', error: 'Check the original task.' },
      });
    if (mode === 'duplicate')
      return r.fulfill({
        status: 400,
        json: { error: 'Проверьте состояние уже отправленного задания' },
      });
    if (mode === 'sync') {
      app.runtime.running = true;
      return r.fulfill({ json: app });
    }
    return r.fulfill({ json: { accepted: true, request_id: body.request_id } });
  });
  await page.route(path + 'local/project-result', async (r) => {
    reads.push(r.request().postDataJSON().id);
    if (reads.length === 1) return r.fulfill({ status: 502, body: 'Restarting' });
    if (status === 'hold')
      await new Promise((resolve) => {
        finish = resolve;
      });
    if (status === 'failed')
      return r.fulfill({
        json: {
          state: status,
          error: 'Instance not found',
          presentation: { key: 'server.deploy.missing', args: {} },
        },
      });
    return r.fulfill({ json: { state: status, ...(status === 'done' ? { result: app } : {}) } });
  });
  async function send(action, how, label) {
    mode = how;
    const count = sent.length;
    await button(action).click();
    const next = page.waitForRequest(path + '*/lifecycle');
    await by('#modal [data-action=confirm]').click();
    await next;
    await by('#modal[open]').waitFor({ state: 'detached' });
    if (how !== 'sync') {
      await notice('running').filter({ hasText: label }).waitFor();
      await button(action).waitFor({ state: 'detached' });
    }
    assert.equal(sent.length, count + 1);
    const { body, task, node } = sent.at(-1);
    assert.equal(task, node === 'local' ? '1' : undefined);
    assert.equal(body.id, app.id);
    assert.equal(body.action, action);
    return body.request_id;
  }
  try {
    await go(open);
    const first = await send('stop', 'drop', 'Останавливаем');
    await by('#side [data-action=account-language]').click();
    for (const [tag, text] of [
      ['de', 'Wird gestoppt'],
      ['en', 'Stopping'],
      ['ru', 'Останавливаем'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      await by('[data-job="' + first + '"][data-state=running]')
        .filter({ hasText: text })
        .waitFor();
      assert.equal(sent.length, 1);
      assert.equal(sent[0].body.request_id, first);
      assert.equal(sent[0].body.action, 'stop');
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    app.runtime.running = false;
    status = 'done';
    await button('start').waitFor();
    assert.ok(reads.length >= 2 && reads.every((x) => x === first));
    assert.equal(history.length, 1);
    await send('start', 'duplicate', 'Запускаем');
    app.runtime.running = true;
    status = 'done';
    await button('stop').waitFor();
    await send('restart', 'ack', 'Перезапускаем');
    status = 'failed';
    await notice('failed').filter({ hasText: 'Инстанс не найден' }).waitFor();
    const finished = reads.length;
    await by('#side [data-action=account-language]').click();
    for (const [tag, message] of [
      ['de', 'Instanz nicht gefunden'],
      ['en', 'Instance not found'],
      ['ru', 'Инстанс не найден'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      await notice('failed').filter({ hasText: message }).waitFor();
      assert.equal(reads.length, finished);
      assert.equal(sent.length, 3);
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await button('restart').waitFor();
    await send('rollback', 'ack', 'Откатываем');
    app.version = 'v1';
    status = 'done';
    await by('#view').getByText('v1', { exact: true }).first().waitFor();
    assert.deepEqual(
      sent.map((x) => x.body.action),
      ['stop', 'start', 'restart', 'rollback'],
    );
    assert.equal(history.length, 1);
    console.log('ok  lifecycle_refreshes_after_lost_post_and_duplicate_without_replay_or_reload');

    const other = await send('stop', 'pending', 'Останавливаем');
    await by('.nodeSelect').selectOption('edge', { force: true });
    await by('.hero').waitFor();
    status = 'done';
    await by('[data-job="' + other + '"][data-state=done]').waitFor();
    assert.equal(await by('.nodeSelect').inputValue(), 'edge');
    assert.equal(new URL(page.url()).hash, '#overview');
    app.runtime.running = false;
    await go(open);
    await send('start', 'sync');
    await button('stop').waitFor();
    assert.equal(sent.at(-1).node, 'edge');
    assert.equal(sent.length, 6);
    console.log('ok  lifecycle_keeps_selected_node_and_older_agent_synchronous_reply');

    await by('.nodeSelect').selectOption('local', { force: true });
    await by('.hero').waitFor();
    await go(open);
    const saved = await send('stop', 'ack', 'Останавливаем');
    status = 'hold';
    const job = {
      operation: 'lifecycle',
      id: saved,
      target: app.id,
      started: Math.floor(Date.now() / 1000),
      method: 'compose',
      state: 'running',
    };
    api.jobs.push(job);
    // The new page can load between the old and new listeners. Only reads
    // should retry, and only while a local task belongs to this tab.
    let nodeReads = 0;
    await page.route(origin + '/api/v1/panel/nodes', (r) => {
      if (!nodeReads++) return r.fulfill({ status: 503, body: 'Restarting' });
      return r.fallback();
    });
    await hits(true);
    await page.reload();
    await by('[data-job="' + saved + '"][data-state=running]').waitFor();
    assert.equal(nodeReads, 2);
    finish?.();
    app.runtime.running = false;
    job.state = 'done';
    await button('start').waitFor();
    assert.equal(sent.length, 7);
    assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-pending-jobs')), null);
    const orphan = await send('start', 'ack', 'Запускаем');
    status = 'unknown';
    await by('[data-job="' + orphan + '"][data-state=unknown]')
      .filter({ hasText: 'Требует проверки' })
      .waitFor();
    assert.equal(sent.length, 8);
    await by('.nodeSelect').selectOption('edge', { force: true });
    await by('.hero').waitFor();
    await go(open);
    mode = 'unknown';
    await button('start').click();
    const [remote] = await Promise.all([
      page.waitForRequest(path + 'edge/lifecycle'),
      by('#modal [data-action=confirm]').click(),
    ]);
    await by('[data-job="' + remote.postDataJSON().request_id + '"][data-state=unknown]')
      .filter({ hasText: 'Нет подтверждения операции' })
      .waitFor();
    assert.equal(sent.length, 9);
    api.check();
    await hits();
    console.log('ok  lifecycle_survives_reload_and_restores_only_identifiers');
  } finally {
    finish?.();
    await page.close();
  }
};
