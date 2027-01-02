// All deletion requests terminate at this fixture. No live node or storage.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseInDialog = require('./dialog_language.cjs');

module.exports = async function instanceRemoval(browser) {
  const page = await browser.newPage({ viewport: { width: 1340, height: 900 }, locale: 'ru-RU' });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const hits = await startCoverage(page, 'instance-removal');
  const nodes = ['local', 'edge', 'watch'].map((id) => ({
    id,
    name: 'Server ' + id,
    local: id === 'local',
    online: true,
    control: id !== 'watch',
    version: id === 'edge' ? '0.3.2' : '0.3.3',
  }));
  const app = (project, instance, method, release, targets) => ({
    id: project + ':' + instance,
    project,
    instance,
    method,
    version: 'v1',
    domains: [],
    variables: ['SECRET'],
    source: 'app',
    port: 8080,
    bind: 0,
    publish: 0,
    runtime: { release: release.repeat(32), changed: 1700000000, targets, running: true },
  });
  const prod = {
    ...app('site', 'prod', 'compose', 'a', ['docker:web']),
    domains: ['site.test', 'www.site.test'],
    bind: 18081,
    publish: 18080,
    ports: [{ protocol: 'udp', host: 15353, target: 5353, public: false }],
  };
  const dev = app('site', 'dev', 'docker', 'b', ['docker:dev']);
  const solo = app('worker', 'prod', 'systemd', 'c', ['systemd:worker.service']);
  solo.runtime.running = false;
  const projects = [prod, dev, solo];
  const warning = 'Инстанс удалён, но часть ресурсов осталась на сервере.';
  const calls = [];
  const operations = new Map();
  const catalog = [];
  const nodeUrl = origin + '/api/v1/nodes/local/';
  const catalogUrl = origin + '/api/v1/panel/domain-catalog';
  await page.addInitScript((host) => {
    if (location.origin === host && !sessionStorage.getItem('arivo-session'))
      sessionStorage.setItem(
        'arivo-session',
        JSON.stringify({ tab: 's'.repeat(43), node: 'local' }),
      );
  }, origin);
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  await page.route(origin + '/api/v1/panel/nodes', (r) => r.fulfill({ json: nodes }));
  await page.route(catalogUrl, (r) => {
    const body = r.request().postDataJSON();
    if (body.action) catalog.push(body);
    return r.fulfill({ json: { names: prod.domains, zones: [] } });
  });
  await page.route(origin + '/api/v1/nodes/*/projects', (r) => r.fulfill({ json: projects }));
  await page.route(origin + '/api/v1/nodes/*/services', (r) =>
    r.fulfill({
      json: {
        control: true,
        version: 1,
        warning: '',
        items: ['web', 'outside'].map((name) => ({
          id: 'docker:' + name,
          kind: 'docker',
          name,
          running: true,
          state: 'running',
          managed_by: name === 'web' ? prod.id : null,
        })),
      },
    }),
  );
  await page.route(origin + '/api/v1/nodes/*/remove-instance', (r) => {
    const data = r.request().postDataJSON();
    const node = new URL(r.request().url()).pathname.split('/').at(-2);
    calls.push({ node, task: r.request().headers()['x-arivo-task'], ...data });
    const i = projects.findIndex((p) => p.id === data.id);
    if (
      node !== 'local' ||
      i < 0 ||
      data.expected_release !== projects[i].runtime.release ||
      data.expected_changed !== projects[i].runtime.changed
    )
      return r.fulfill({ status: 400, json: { error: 'Инстанс изменился' } });
    operations.set(data.request_id, { data, reads: 0 });
    // The local proxy may drop the acknowledgement after accepting the job.
    if (data.id === prod.id) return r.abort('connectionclosed');
    return r.fulfill({ json: { accepted: true, request_id: data.request_id } });
  });
  await page.route(nodeUrl + 'project-result', (r) => {
    const job = operations.get(r.request().postDataJSON().id);
    if (!job) return r.fulfill({ json: { state: 'unknown' } });
    if (!job.reads++) return r.fulfill({ json: { state: 'running' } });
    const { data } = job;
    const index = projects.findIndex((p) => p.id === data.id);
    if (index >= 0) projects.splice(index, 1);
    const cleanup_pending = data.id === dev.id;
    return r.fulfill({
      json: {
        state: 'done',
        result: {
          id: data.id,
          removed: true,
          delete_data: data.delete_data,
          cleanup_pending,
          message: cleanup_pending
            ? warning
            : data.delete_data
              ? 'Инстанс и его данные удалены'
              : 'Инстанс удалён. Постоянные данные сохранены',
        },
      },
    });
  });
  const by = (s) => page.locator(s);
  const go = (hash) => page.goto(origin + '/#' + hash);
  const act = (action, id) => by(`[data-action="${action}"][data-id="${id}"]`);
  const remove = (p) => act('remove-instance', p.id);
  const form = by('#modal[open] [data-form=remove-instance]');
  const choice = (value) => form.locator(`[name=delete_data][value="${value}"]`);
  const submit = form.locator('[type=submit]');
  const dismiss = async () => {
    await page.keyboard.press('Escape');
    await by('#modal[open]').waitFor({ state: 'detached' });
  };
  const open = async (p) => {
    await remove(p).click();
    await form.waitFor();
    const text = await by('#modal').innerText();
    for (const part of [p.id, 'Server local', 'Сохранить данные', 'Удалить и данные'])
      assert.ok(text.includes(part), part);
    assert.equal(await form.locator('input[type=radio]:checked').count(), 0);
    assert.equal(await form.locator('input[type=radio][required]').count(), 2);
    assert.ok(await submit.isDisabled());
  };
  const changeNode = async (id) => {
    await Promise.all([
      page.waitForResponse(origin + '/api/v1/panel/nodes'),
      by('.nodeSelect').selectOption(id, { force: true }),
    ]);
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    // The panel keeps the projects section when the next server supports it.
    // Navigating to the same URL again can cause a full WebKit reload.
    if (new URL(page.url()).hash !== '#projects') await go('projects');
    await act('project', prod.id).first().waitFor();
    assert.equal(await by('.nodeSelect').inputValue(), id);
  };
  const sent = (p, purge) => {
    assert.equal(calls.length, 1);
    const { request_id, ...payload } = calls.shift();
    assert.match(request_id, /^[0-9a-f-]{36}$/);
    assert.ok(operations.get(request_id).reads >= 2);
    assert.deepEqual(payload, {
      node: 'local',
      task: '1',
      id: p.id,
      expected_release: p.runtime.release,
      expected_changed: p.runtime.changed,
      expected_publish: p.publish || 0,
      expected_others: p === prod ? ['dev'] : [],
      previous_domains: p.domains,
      delete_data: purge,
      confirmation: p.id,
    });
  };
  try {
    await go('projects');
    await by('.deployment').first().waitFor();
    assert.equal(await remove(prod).count(), 1);
    // Keep running=false and the release unchanged. Busy alone must
    // invalidate a previously reviewed removal before any catalog write.
    const available = prod.runtime;
    prod.runtime = { ...available, running: false };
    await open(prod);
    await choice('purge').check();
    const busy = { ...prod.runtime, busy: true, unknown: true };
    prod.runtime = busy;
    const waiting = (root) =>
      by(root + ' [role=status]').filter({ hasText: 'Идёт операция с проектом' });
    const refresh = (root) => waiting(root).locator('[data-action=reload-project]');
    await submit.click();
    await waiting('#modal[open]').waitFor();
    assert.equal(await form.count(), 0);
    assert.deepEqual([catalog, calls], [[], []]);
    await refresh('#modal').press('Enter');
    await by('#modal[open]').waitFor({ state: 'detached' });
    await waiting('#view').waitFor();
    assert.equal(await remove(prod).count(), 0);
    assert.ok(await remove(dev).isEnabled());
    await go('project/site%3Aprod');
    await by('.projectHeader').waitFor();
    await waiting('#view').waitFor();
    for (const action of ['stop', 'restart', 'start', 'reconcile', 'remove-instance'])
      assert.equal(await act(action, prod.id).count(), 0, action);
    assert.doesNotMatch(await by('#view').innerText(), /Проверьте подключение к Docker/);
    // An ordinary unknown state still offers the existing diagnosis.
    prod.runtime = { ...busy, busy: false };
    await refresh('#view').click();
    await by('#view')
      .getByText(/Проверьте подключение к Docker/)
      .waitFor();
    assert.ok(await act('stop', prod.id).isEnabled());
    prod.runtime = available;
    await by('#view [data-action=reload-project]').click();
    await remove(prod).waitFor();
    assert.ok(await act('stop', prod.id).isEnabled());
    // Opening removal from an older card must also recheck the runtime.
    prod.runtime = busy;
    await remove(prod).click();
    await waiting('#modal[open]').waitFor();
    assert.equal(await form.count(), 0);
    prod.runtime = available;
    await refresh('#modal').click();
    await by('#modal[open]').waitFor({ state: 'detached' });
    await remove(prod).waitFor();
    assert.deepEqual([catalog, calls], [[], []]);
    await go('projects');
    await remove(prod).waitFor();
    await open(prod);
    const review = await form.innerText();
    for (const part of [...prod.domains, '18080', '18081', '15353', 'dev'])
      assert.ok(review.includes(part), part);
    assert.match(review, /вне томов/);
    await form.getByRole('button', { name: 'Как вернуть сохранённые данные' }).click();
    await by('[role=tooltip]')
      .filter({ hasText: /\/srv\/arivo\/sources.*шаблон/ })
      .waitFor();
    await page.keyboard.press('Escape');
    assert.equal(await form.locator(':checked').count(), 0);
    await choice('purge').check();
    for (const [tag, label] of [
      ['de', 'Instanz und Daten löschen'],
      ['en', 'Delete instance and data'],
      ['ru', 'Удалить инстанс и данные'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await submit.innerText(), label);
      assert(await choice('purge').isChecked());
      assert(!(await choice('keep').isChecked()));
      assert((await form.innerText()).includes('dev'));
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      assert(
        await page.evaluate(() =>
          [
            document.documentElement,
            document.querySelector('dialog[open]'),
            document.querySelector('.removal-options'),
          ].every((e) => e.scrollWidth <= e.clientWidth + 1),
        ),
      );
      await page.setViewportSize({ width: 768, height: 920 });
      assert(
        await page
          .locator('.deployment .dName')
          .evaluateAll(
            (names) =>
              names.length > 0 &&
              names.every((el) => el.clientWidth >= 100 && el.scrollWidth <= el.clientWidth + 1),
          ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 1340, height: 900 });
    }
    await dismiss();
    assert.deepEqual([catalog, calls], [[], []]);

    // Losing the other instance changes the scope to the entire project.
    await open(prod);
    await choice('keep').check();
    await chooseInDialog(page, 'de');
    assert.equal(projects.splice(1, 1)[0], dev);
    await submit.click();
    await form.getByRole('alert').filter({ hasText: 'Instanz oder Projekt geändert' }).waitFor();
    await chooseInDialog(page, 'en');
    assert.match(await form.getByRole('alert').innerText(), /instance or project changed/);
    assert.equal(await submit.innerText(), 'Delete instance');
    assert.deepEqual([catalog, calls], [[], []]);
    projects.splice(1, 0, dev);
    await chooseInDialog(page, 'ru');
    await dismiss();

    // Even when a reported local port masks the configured bind, a
    // change in the binding invalidates the previously reviewed removal.
    prod.local_port = prod.bind;
    for (const [object, field, next] of [
      [prod, 'publish', 19100],
      [prod, 'port', 9090],
      [prod, 'bind', 18091],
      [prod, 'local_port', 18092],
      [prod.ports[0], 'target', 5354],
      [prod.ports[0], 'host', 15354],
      [prod.ports[0], 'protocol', 'tcp'],
      [prod.ports[0], 'public', true],
    ]) {
      await open(prod);
      await choice('keep').check();
      const before = object[field];
      object[field] = next;
      await submit.click();
      await form
        .locator('[role=alert]')
        .filter({ hasText: /изменил/ })
        .waitFor();
      assert.deepEqual([catalog, calls], [[], []]);
      object[field] = before;
      await dismiss();
    }
    delete prod.local_port;
    await go('services');
    await act('service-menu', 'docker:outside').click();
    assert.equal(await by('#modal [data-action=remove-instance]').count(), 0);
    await dismiss();
    await act('service-menu', 'docker:web').click();
    await open(prod);
    await dismiss();
    await go('workload/docker%3Aweb');
    await open(prod);
    await dismiss();
    console.log('ok  remove_instance_explicit_choice_cancel_and_managed_service_only');

    await go('branches/site%3Aprod');
    await by('.deployment').first().waitFor();
    const pending = Promise.withResolvers();
    await page.route(
      nodeUrl + 'projects',
      async (r) => {
        await pending.promise;
        return r.fallback();
      },
      { times: 1 },
    );
    await Promise.all([page.waitForRequest(nodeUrl + 'projects'), remove(prod).click()]);
    await by('[data-action=account]').first().click();
    await by('#modal[open] [data-action=sign-out]').first().waitFor();
    const reply = page.waitForResponse(nodeUrl + 'projects');
    pending.resolve();
    await (await reply).finished();
    await page.evaluate(() => new Promise(requestAnimationFrame));
    assert.equal(await form.count(), 0, 'Late details cannot replace another dialog');
    await dismiss();

    await open(prod);
    await choice('keep').check();
    const gate = Promise.withResolvers();
    await page.route(
      catalogUrl,
      async (r) => {
        await gate.promise;
        return r.fallback();
      },
      { times: 1 },
    );
    await Promise.all([page.waitForRequest(catalogUrl), submit.click()]);
    assert.ok(await submit.isDisabled());
    assert.ok(await choice('purge').isDisabled());
    await dismiss();
    await changeNode('watch');
    const done = page.waitForResponse(catalogUrl);
    gate.resolve();
    await (await done).finished();
    assert.equal(await by('[data-action=remove-instance]').count(), 0);
    assert.deepEqual(calls, []);
    assert.equal(catalog.length, 1);
    catalog.length = 0;
    await changeNode('edge');
    assert.ok(await remove(prod).isDisabled());
    await by('[aria-label="Почему нельзя удалить site:prod"]').click();
    await by('[role=tooltip]').filter({ hasText: '0.3.3' }).waitFor();
    await page.keyboard.press('Escape');
    await changeNode('local');
    console.log('ok  remove_instance_late_replies_observer_and_older_agent');

    await go('project/site%3Aprod');
    await by('.projectHeader').waitFor();
    await open(prod);
    await choice('keep').check();
    prod.runtime.changed++;
    await submit.click();
    await form
      .locator('[role=alert]')
      .filter({ hasText: /изменил/ })
      .waitFor();
    assert.deepEqual([catalog, calls], [[], []]);
    await dismiss();
    const denied = Promise.withResolvers();
    await page.route(
      nodeUrl + 'remove-instance',
      async (r) => {
        await denied.promise;
        return r.fulfill({ status: 400, json: { error: 'Сервер отклонил удаление' } });
      },
      { times: 1 },
    );
    await open(prod);
    await choice('keep').check();
    await Promise.all([page.waitForRequest(nodeUrl + 'remove-instance'), submit.click()]);
    await form.waitFor({ state: 'detached' });
    await by('#deploy-dock [data-state=running]')
      .filter({ hasText: prod.id })
      .filter({ hasText: 'Удаляем инстанс' })
      .waitFor();
    denied.resolve();
    await by('#deploy-dock [data-state=failed]')
      .filter({ hasText: 'Сервер отклонил удаление' })
      .waitFor();
    assert.equal(new URL(page.url()).hash, '#project/site%3Aprod');
    assert.ok(projects.includes(prod));
    assert.equal(catalog.length, 1);
    catalog.length = 0;
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    console.log('ok  remove_instance_running_then_declined_preserves_card_and_reports_error');

    prod.ports[0].public = true;
    await open(prod);
    await choice('keep').check();
    const inspected = await submit.elementHandle();
    for (const [tag, address] of [
      ['de', 'Alle IPv4'],
      ['en', 'All IPv4'],
      ['ru', 'Все IPv4'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await form.innerText()).includes(address + ':15353 → 5353/UDP'));
      assert(await inspected.isEnabled());
      assert(await choice('keep').isChecked());
      assert(!(await choice('purge').isChecked()));
      assert.deepEqual([catalog, calls], [[], []]);
    }
    await submit.click();
    await page.waitForURL(/#projects$/);
    await remove(dev).waitFor();
    assert.equal(await remove(prod).count(), 0);
    sent(prod, false);
    assert.deepEqual(catalog.splice(0), [
      { node: 'local', action: 'add', names: prod.domains, zones: false },
    ]);
    assert.deepEqual(
      projects.map((p) => p.id),
      [dev.id, solo.id],
    );
    console.log('ok  remove_running_prod_once_after_lost_reply_keeps_data_domains_and_sibling');

    await page.setViewportSize({ width: 360, height: 760 });
    assert.match(await remove(solo).getAttribute('aria-label'), /Удалить проект/);
    await open(solo);
    assert.match(await by('#modal-title').innerText(), /Удалить проект/);
    assert.match(await form.innerText(), /последн/i);
    assert.ok(await by('#modal').evaluate((d) => d.scrollWidth <= d.clientWidth + 1));
    await choice('purge').check();
    for (const [tag, label] of [
      ['de', 'Projekt und Daten löschen'],
      ['en', 'Delete project and data'],
      ['ru', 'Удалить проект и данные'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await submit.innerText(), label);
      assert(await choice('purge').isChecked());
      assert.deepEqual([catalog, calls], [[], []]);
    }
    await submit.click();
    await remove(solo).waitFor({ state: 'detached' });
    sent(solo, true);
    assert.deepEqual(catalog, []);
    assert.deepEqual(
      projects.map((p) => p.id),
      [dev.id],
    );
    assert.equal(api.commands('lifecycle').length + api.commands('deploy').length, 0);
    api.jobs.push({
      id: 'busy',
      operation: 'deploy',
      state: 'running',
      target: dev.id,
      method: dev.method,
      started: Math.floor(Date.now() / 1000),
    });
    await hits(true);
    await page.reload();
    await by('[data-job=busy]').waitFor();
    await by('.deployment').first().waitFor();
    assert.ok(await remove(dev).isDisabled());
    await by('[aria-label="Почему нельзя удалить site:dev"]').click();
    await by('[role=tooltip]').filter({ hasText: 'текущего задания' }).waitFor();
    assert.deepEqual(calls, []);
    console.log('ok  remove_last_stopped_project_purge_without_domains_busy_instance_locked');

    await page.setViewportSize({ width: 1340, height: 900 });
    api.jobs[0].state = 'done';
    await hits(true);
    await page.reload();
    await by('.deployment').first().waitFor();
    await go('project/site%3Adev');
    await by('.projectHeader').waitFor();
    await open(dev);
    await choice('purge').check();
    // The owner opens a different dialog before the removal has finished.
    const finish = Promise.withResolvers();
    await page.route(
      nodeUrl + 'project-result',
      async (r) => {
        await finish.promise;
        return r.fallback();
      },
      { times: 1 },
    );
    await submit.click();
    await form.waitFor({ state: 'detached' });
    await by('#deploy-dock [data-state=running]').filter({ hasText: dev.id }).waitFor();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await by('[data-action=account]').first().click();
    const signOut = by('#modal[open] [data-action=sign-out]').first();
    await signOut.waitFor();
    finish.resolve();
    await by('#deploy-dock [data-state=done]')
      .filter({ hasText: 'Требует проверки' })
      .filter({ hasText: warning })
      .waitFor();
    assert.ok(await signOut.isVisible());
    await dismiss();
    await page.waitForURL(/#projects$/);
    await by('#view [data-id=deploy]').first().waitFor();
    sent(dev, true);
    assert.deepEqual(projects, []);
    api.check();
    await hits();
    console.log('ok  remove_committed_cleanup_warning_stays_visible_without_repeating_request');
  } finally {
    await page.close();
  }
};
