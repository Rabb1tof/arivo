const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
module.exports = async function dockerBrowser(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 800 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'docker-browser');
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  const by = (s) => page.locator(s);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const row = (name) => by('[data-service="docker:' + name + '"]');
  const states = ['running', 'restarting', 'paused', 'created', 'removing', 'dead', 'exited'];
  const names = ['frontend', 'worker', 'db', 'batch', 'old', 'bad', 'done'];
  const items = names.map((name, i) => ({
    name,
    id: 'docker:' + name,
    kind: 'docker',
    running: states[i] === 'running',
    state: states[i],
    description: 'demo/shop:1.' + i,
    docker: {
      id: 'abcd' + String(i).repeat(60),
      health: i === 0 ? 'unhealthy' : 'none',
      ports: [
        {
          port: 80,
          host: i === 0 ? 8080 : 18080,
          address: i === 0 ? '127.0.0.1' : '::1',
          protocol: 'tcp',
        },
      ],
    },
    manage: true,
    manageable: true,
    monitor: false,
  }));
  let current = {
    version: 1,
    docker_guard: true,
    warning: '',
    control: true,
    items,
    sources: { docker: { at: 1700000000, complete: true, available: true } },
  };
  let reads = 0,
    release,
    delayed;
  let mode = 'ok';
  const logs = [];
  const base = origin + '/api/v1/nodes/local/';
  await page.route(base + 'stream?services=1', (r) =>
    r.fulfill({
      contentType: 'text/event-stream',
      body:
        'data: ' +
        JSON.stringify({
          ts: Math.floor(Date.now() / 1000),
          services: {},
          inventory_version: current.version,
        }) +
        '\n\n',
    }),
  );
  await page.route(base + 'services', async (r) => {
    reads++;
    if (mode === 'delay') {
      const json = structuredClone(current);
      mode = 'ok';
      await new Promise((resolve) => {
        release = resolve;
        delayed();
      });
      await r.fulfill({ json });
      return;
    }
    if (mode === 'denied')
      return r.fulfill({ status: 403, json: { error: 'Нет доступа к списку' } });
    if (mode === 'timeout') return r.fulfill({ status: 503, json: { error: 'Нет ответа агента' } });
    return r.fulfill({ json: current });
  });
  await page.route(base + 'logs/**', (r) => {
    const url = new URL(r.request().url());
    const target = decodeURIComponent(url.pathname.split('/').pop());
    logs.push([target, url.searchParams.get('container')]);
    if (mode === 'blocked')
      return r.fulfill({ status: 403, json: { error: 'Нет доступа к журналу' } });
    if (['driver', 'empty'].includes(mode))
      return r.fulfill({
        contentType: 'text/event-stream',
        body:
          'data: ' +
          JSON.stringify({
            end: true,
            text: '',
            error: mode === 'driver' ? 'Драйвер none не хранит журнал' : '',
          }) +
          '\n\n',
      });
    return r.fulfill({
      contentType: 'text/event-stream',
      body:
        'data: ' +
        JSON.stringify({ text: 'INFO ' + target + '\n', end: false }) +
        '\n\ndata: {"end":true}\n\n',
    });
  });
  page.setDefaultTimeout(7500);
  try {
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    current.warning = 'No systemd data available.';
    current.warning_presentation = { key: 'server.services.empty_system', args: {} };
    current.sources.systemd = { available: false, complete: false };
    await page.goto(origin + '/#services');
    const note = by('#inventory-warning');
    await note.filter({ hasText: 'Нет данных systemd' }).waitFor();
    await action('account-language').click();
    const initialReads = reads;
    for (const [tag, warning] of [
      ['de', 'Keine systemd-Daten verfügbar.'],
      ['en', 'No systemd data available.'],
      ['ru', 'Нет данных systemd.'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').press('Enter');
      await by('html[lang=' + tag + '] dialog [aria-pressed=true][data-id=' + tag + ']').waitFor();
      assert.equal((await note.textContent()).trim(), warning);
      assert.equal(reads, initialReads);
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await page.goto(origin + '/#services/docker');
    await row('frontend').waitFor();
    await note.waitFor({ state: 'hidden' });
    current.warning = '';
    delete current.warning_presentation;
    delete current.sources.systemd;
    const search = by('#service-query');
    const worker = row('worker');
    const sync = action('sync-services');
    const pending = new Promise((resolve) => {
      delayed = resolve;
    });
    items[1].state = 'running';
    items[1].running = true;
    mode = 'delay';
    current.version++;
    await Promise.race([pending, page.waitForTimeout(7000)]);
    assert(release, 'expected automatic inventory refresh');
    current.version++;
    items[1].state = 'removing';
    items[1].running = false;
    await sync.click();
    await worker.filter({ hasText: 'Удаляется' }).waitFor();
    const response = page.waitForResponse((r) => r.url() === base + 'services');
    release();
    await response;
    await page.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))),
    );
    assert.match(await worker.innerText(), /Удаляется/);
    items[1].state = 'restarting';
    await sync.click();
    await worker.filter({ hasText: 'Перезапускается' }).waitFor();
    const before = reads;
    for (const [q, n] of [
      ['abcd', 7],
      ['abcd000', 1],
      ['demo/shop:1.0', 1],
      ['8080/udp', 0],
      ['80/tcp', 7],
      ['8080', 1],
    ]) {
      await search.fill(q);
      assert.equal(await by('[data-service]').count(), n);
    }
    assert.equal(reads, before);
    assert.match(await row('frontend').innerText(), /Запущен.*проверка Docker не прошла/);
    await search.clear();
    for (const name of names.slice(1, 6)) {
      await row(name).locator('[data-action=service-menu]').click();
      assert.equal(
        await by('dialog [data-action=service-power]').count(),
        Number(name === 'batch'),
      );
      await page.keyboard.press('Escape');
    }
    await row('done').locator('[data-action=service-menu]').click();
    await action('service-power').click();
    const pinned = await action('confirm').elementHandle();
    for (const [tag, state, health, title, verb] of [
      ['de', 'Läuft', 'fehlgeschlagen', 'done starten?', 'Starten'],
      ['en', 'Running', 'health check failed', 'Start done?', 'Start'],
      ['ru', 'Запущен', 'проверка Docker не прошла', 'Запустить done?', 'Запустить'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert.equal(await by('#modal-title').innerText(), title);
      assert.equal(await pinned.innerText(), verb);
      await page.setViewportSize({ width: 320, height: 740 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      assert(
        await page.evaluate(
          () =>
            document.documentElement.scrollWidth <= innerWidth + 1 &&
            [
              ...document.querySelectorAll(
                'dialog[open],dialog[open] [data-action=confirm],.svcTitle button,#docker-mode button',
              ),
            ].every((el) => el.scrollWidth <= el.clientWidth + 1),
        ),
        tag + ' · Docker controls at 200% text',
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 1366, height: 800 });
      const caption = await row('frontend').innerText();
      assert(caption.includes(state) && caption.includes(health), caption);
      assert.equal(
        await page.evaluate(
          async () => (await import('/language.js')).languageDiagnostics().missing,
        ),
        0,
      );
      assert.deepEqual(api.commands('service-control'), []);
    }
    const done = items.at(-1);
    done.docker.id = 'e'.repeat(64);
    await action('confirm').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('#view:not([aria-busy]) #service-list').waitFor();
    assert.deepEqual(api.commands('service-control'), []);
    for (const name of ['db', 'worker']) {
      await row(name).locator('[data-action=row-logs]').click();
      await by('#log-window .line').first().waitFor();
      await action('services-back').click();
      await row(name).waitFor();
    }
    logs.length = 0;
    for (const [width, height] of [
      [320, 740],
      [740, 320],
      [1366, 800],
    ]) {
      await page.setViewportSize({ width, height });
      await search.fill('8080/tcp');
      const button = row('frontend').locator('[data-action=row-logs]');
      assert(await button.isVisible());
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      await captureScreen(page, 'docker-search-' + width);
      if (width < 500) await button.tap();
      else if (width === 740) await button.press('Enter');
      else await button.click();
      await by('#log-window').filter({ hasText: 'docker:frontend' }).waitFor();
      await by('#pauseBtn').click();
      assert.match(await by('#live').innerText(), /Пауза/);
      const selected = await by('#log-window .line')
        .first()
        .evaluate((el) => {
          const selection = getSelection();
          selection.selectAllChildren(el);
          return selection.toString();
        });
      assert.match(selected, /docker:frontend/);
      await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
      assert.equal(await page.evaluate(() => getSelection().toString()), selected);
      await page.goBack();
      await row('frontend').waitFor();
      assert.equal(await search.inputValue(), '8080/tcp');
      assert(
        await row('frontend')
          .locator('.svcName')
          .evaluate((e) => e === document.activeElement),
      );
    }
    assert.deepEqual(logs, Array(3).fill(['docker:frontend', items[0].docker.id]));
    // Hold a real ReadableStream open so a late chunk can race pause and disposal.
    await page.evaluate(() => {
      const previous = window.fetch;
      window.restoreLogFetch = () => {
        window.fetch = previous;
      };
      window.fetch = (url, options) => {
        if (!String(url).includes('/logs/')) return previous(url, options);
        window.readerSignal = options.signal;
        return new Response(
          new ReadableStream({
            start(controller) {
              window.sendChunk = (text) =>
                controller.enqueue(
                  new TextEncoder().encode(
                    'data: ' + JSON.stringify({ text: text + '\n' }) + '\n\n',
                  ),
                );
              window.sendChunk('INFO selection');
            },
          }),
          { headers: { 'Content-Type': 'text/event-stream' } },
        );
      };
    });
    await row('frontend').locator('[data-action=row-logs]').click();
    const line = by('#log-window .line').first();
    await line.waitFor();
    await by('#pauseBtn').click();
    const copy = await line.evaluate((el) => {
      getSelection().selectAllChildren(el);
      window.sendChunk('WARN late');
      return getSelection().toString();
    });
    assert(await page.evaluate(() => window.readerSignal.aborted));
    await page.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))),
    );
    assert.equal(await page.evaluate(() => getSelection().toString()), copy);
    assert.doesNotMatch(await by('#log-window').innerText(), /late/);
    await by('#pauseBtn').click();
    await line.waitFor();
    assert(!(await page.evaluate(() => window.readerSignal.aborted)));
    await page.goBack();
    await row('frontend').waitFor();
    assert(await page.evaluate(() => window.readerSignal.aborted));
    await page.evaluate(() => window.restoreLogFetch());
    await row('frontend').locator('.svcName').click();
    await by('#service-management').waitFor();
    await captureScreen(page, 'docker-summary');
    assert.equal(await by('#service-chart').count(), 0);
    assert.match(await by('#view').innerText(), /demo\/shop:1\.0/);
    items[0].managed_by = 'site:prod';
    await page.route(origin + '/api/v1/panel/probe-list', (r) =>
      r.fulfill({
        json: {
          items: [
            {
              state: 'down',
              site: { host: 'shop.test' },
              last: { ok: false, status: 502, at: 1700000000 },
            },
          ],
        },
      }),
    );
    await action('retry').click();
    await by('#view').filter({ hasText: 'shop.test' }).waitFor();
    assert.match(await by('#view').innerText(), /проверка Docker не прошла/);
    items[0].docker.health = 'healthy';
    await action('retry').click();
    await by('#view').filter({ hasText: 'проверка Docker пройдена' }).waitFor();
    assert.match(await by('#view').innerText(), /shop.test.*Недоступно.*HTTP 502/);
    delete items[0].managed_by;
    items[0].docker.id = 'f'.repeat(64);
    await action('retry').click();
    await by('#view').filter({ hasText: 'Контейнер заменён' }).waitFor();
    await action('services-back').click();
    await row('frontend').waitFor();
    await search.clear();
    for (const [fixture, text] of [
      ['driver', 'Драйвер none'],
      ['blocked', 'Нет доступа к журналу'],
      ['empty', 'Журнал пуст'],
    ]) {
      mode = fixture;
      await row('frontend').locator('[data-action=row-logs]').click();
      await by('#live').filter({ hasText: text }).waitFor();
      await page.goBack();
      await row('frontend').waitFor();
    }
    mode = 'ok';
    // A card and a manual refresh can finish after their target disappears.
    let waiting = new Promise((resolve) => {
      delayed = resolve;
    });
    mode = 'delay';
    await row('frontend').locator('.svcName').click();
    await waiting;
    await page.goto(origin + '/#workload/docker%3Adb/' + items[2].docker.id);
    await by('#service-management').waitFor();
    release();
    assert.equal(await by('#view h2').first().innerText(), 'db');
    await action('services-back').click();
    await row('frontend').waitFor();
    const many = Array.from({ length: 48 }, (_, index) => ({
      ...items[0],
      name: 'extra-' + index,
      id: 'docker:extra-' + index,
      docker: { ...items[0].docker, id: (index + 1).toString(16).padStart(64, '0') },
    }));
    current.items = [...items, ...many];
    await sync.click();
    await row('extra-47').waitFor();
    await search.fill('extra-');
    const chosen = row('extra-43').locator('.svcName');
    await chosen.scrollIntoViewIfNeeded();
    await chosen.focus();
    const y = await page.evaluate(() => scrollY);
    assert(y > 100);
    await chosen.press('Enter');
    await by('#service-management').waitFor();
    await page.goBack();
    await chosen.waitFor();
    assert(await chosen.evaluate((el) => document.activeElement === el));
    assert(Math.abs(y - (await page.evaluate(() => scrollY))) < 5);
    await chosen.press('Enter');
    await by('#service-management').waitFor();
    current.items = items;
    await page.goBack();
    await search.waitFor();
    assert(await search.evaluate((el) => document.activeElement === el));
    await search.clear();
    await require('./compose_browser.cjs')(page, base, current, logs);
    const legacy = { ...items[0], docker: undefined, state: undefined, running: false };
    current = { ...current, items: [legacy], docker_guard: false };
    await action('sync-services').click();
    await row('frontend').filter({ hasText: 'Состояние не определено' }).waitFor();
    await row('frontend').locator('[data-action=service-menu]').click();
    assert.equal(
      await by('dialog [data-action=service-power],dialog [data-action=restart-service]').count(),
      0,
    );
    // Older agents can export by service name, but cannot honor a pinned
    // Docker ID. Do not send an empty ID in place of an omitted field.
    await by('dialog [data-action=download-source]').click();
    const [downloadRequest, exported] = await Promise.all([
      page.waitForRequest(base + 'service-log-export'),
      page.waitForEvent('download'),
      by('[data-form=download-logs] [type=submit]').click(),
    ]);
    assert.deepEqual(downloadRequest.postDataJSON(), { target: legacy.id, lines: 2000 });
    assert.equal(await exported.failure(), null);
    await by('dialog[open]').waitFor({ state: 'hidden' });
    current = { ...current, items, docker_guard: true };
    await action('sync-services').click();
    await row('done').waitFor();
    const available = current;
    const switching = {
      ...available,
      version: 0,
      items: [],
      control: false,
      busy: true,
      warning_presentation: { key: 'server.services.busy', args: {} },
      sources: { docker: { at: 1700000000, available: false, complete: false } },
    };
    current = switching;
    await action('sync-services').click();
    await note.filter({ hasText: 'Идёт операция с проектом' }).waitFor();
    assert.match(await row('frontend').innerText(), /требуется сверка/);
    assert.doesNotMatch(await note.innerText(), /Docker недоступен/);
    await row('frontend').locator('[data-action=service-menu]').click();
    const paused = by('dialog[open]');
    await paused.filter({ hasText: 'Идёт операция с проектом' }).waitFor();
    assert.doesNotMatch(await paused.innerText(), /Нужен исполнитель|arivo-broker/);
    assert.equal(
      await paused
        .locator('[data-action=service-power]:enabled,[data-action=restart-service]:enabled')
        .count(),
      0,
    );
    await page.keyboard.press('Escape');
    // The next snapshot must recover the list even when the operation
    // completed within the same second and the inventory version did not advance.
    current = available;
    await note.waitFor({ state: 'hidden' });
    assert.doesNotMatch(await row('frontend').innerText(), /требуется сверка/);
    current = switching;
    await page.goto(origin + '/#workload/docker%3Adb/' + items[2].docker.id);
    await by('#view').filter({ hasText: 'Идёт операция с проектом' }).waitFor();
    assert.doesNotMatch(await by('#view').innerText(), /Источник больше недоступен/);
    current = available;
    await by('#view [data-action=retry]').click();
    await by('#service-management').waitFor();
    await page.goto(origin + '/#services/docker');
    await row('frontend').waitFor();
    current = {
      ...current,
      items: [],
      sources: { docker: { at: 1700000001, available: true, complete: false } },
    };
    await action('sync-services').click();
    await by('#inventory-warning').filter({ hasText: 'неполный' }).waitFor();
    assert.equal(await by('[data-service]').count(), 7);
    mode = 'timeout';
    await action('sync-services').click();
    await by('#inventory-warning').filter({ hasText: 'устарели' }).waitFor();
    mode = 'ok';
    current.sources.docker.complete = true;
    await action('sync-services').click();
    await by('.empty').filter({ hasText: 'Контейнеров нет' }).waitFor();
    current.items = items;
    await action('sync-services').click();
    await row('frontend').waitFor();
    waiting = new Promise((resolve) => {
      delayed = resolve;
    });
    mode = 'delay';
    await sync.click();
    await waiting;
    await page.route(origin + '/api/v1/nodes/watch/services', (r) =>
      r.fulfill({
        json: {
          ...current,
          items: [{ ...items[6], name: 'other-server', id: 'docker:other-server' }],
        },
      }),
    );
    await by('.nodeSelect').selectOption('watch', { force: true });
    await by('.nodeSelect option[value=watch]:checked').waitFor({ state: 'attached' });
    assert.equal(page.url(), origin + '/#services/docker');
    await row('other-server').waitFor();
    release();
    await row('other-server').locator('[data-action=service-menu]').click();
    assert.equal(
      await by('dialog [data-action=service-power],dialog [data-action=restart-service]').count(),
      0,
    );
    assert.equal(await row('frontend').count(), 0);
    await page.keyboard.press('Escape');
    await by('.nodeSelect').selectOption('local', { force: true });
    await by('.nodeSelect option[value=local]:checked').waitFor({ state: 'attached' });
    assert.equal(page.url(), origin + '/#services/docker');
    await row('frontend').waitFor();
    const denyStream = (r) => r.fulfill({ status: 403, json: { error: 'Просмотр запрещён' } });
    await page.route(base + 'stream?services=1', denyStream);
    await row('frontend').locator('.svcName').click();
    await by('#view .empty').filter({ hasText: 'Нет доступа к списку' }).waitFor();
    assert.equal(await by('#service-management').count(), 0);
    await page.unroute(base + 'stream?services=1', denyStream);
    await page.goto(origin + '/#services/docker');
    await row('frontend').waitFor();
    mode = 'denied';
    await action('sync-services').click();
    await by('#view').filter({ hasText: 'Нет доступа' }).waitFor();
    assert.equal(await by('[data-service]').count(), 0);
    console.log(
      'ok  docker phases, exact ports, stale confirmation, touch, isolated ID logs, history and permission loss',
    );
    api.check();
    await hits();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('docker_browser');
