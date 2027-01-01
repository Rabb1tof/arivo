// Delayed backup reads and placement acknowledgements never authorize a new write.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');

module.exports = async function backupAndPlacement(browser) {
  const page = await browser.newPage({ viewport: { width: 1380, height: 910 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await require('./ui_coverage.cjs').startCoverage(page, 'backup-placement-controls');
  page.setDefaultTimeout(9000);
  const by = (s) => page.locator(s);
  const act = (name) => by('[data-action="' + name + '"]:visible').first();
  const go = (route) => page.goto(origin + '/#' + route);
  const writes = [];
  const choose = require('./dialog_language.cjs');
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  let unknown, acknowledge, lookupItems, unverified, changeDuringCreate;
  let refused = 0;
  const id = 'site:prod';
  const runtime = { running: false, release: 'a'.repeat(32), lineage: '8'.repeat(32) };
  let protocol = 2;
  let indexNotice = {};
  let destination = 'd'.repeat(64),
    location = '/fixture/local';
  await page.route(origin + '/api/v1/nodes/local/projects', (route) =>
    new URL(page.url()).hash.startsWith('#backups')
      ? route.fulfill({ json: [{ id, method: 'compose', runtime }] })
      : route.fallback(),
  );
  let hold,
    creating,
    failCheck = false;
  const snapshot = {
    id,
    created: 1770000000,
    checked: 1770000030,
    volumes: ['app'],
    exports: [],
    bytes: 1024,
    snapshot: 'b'.repeat(64),
    lineage: runtime.lineage,
  };
  const plan = {
    id: 'lost-launch',
    instance: id,
    mode: 'move',
    method: 'compose',
    source: 'local',
    domains: [],
    publish: 0,
    created: Math.floor(Date.now() / 1000),
    state: 'running',
    targets: [
      {
        node: 'edge',
        name: 'Edge',
        request_id: '91c9612d-a39a-4747-97a3-4baac271d679',
        state: 'running',
      },
    ],
  };
  await page.route(/\/nodes\/(local|edge)\/backup-[a-z]+$/, async (route) => {
    const [node, op] = route.request().url().split('/').slice(-2);
    if (op === 'backup-status') {
      if (hold && node === 'local') await hold;
      const request = route.request().postDataJSON();
      if (request.snapshot) {
        assert.deepEqual(request, { id, snapshot: snapshot.snapshot, limit: 1 });
        return route.fulfill({
          json: {
            destination,
            data_verification: true,
            backup_protocol: protocol,
            items: lookupItems ?? [{ ...snapshot, keep_allowed: true }],
          },
        });
      }
      return route.fulfill({
        json: {
          installed: true,
          executor: true,
          ...indexNotice,
          data_verification: true,
          backup_protocol: protocol,
          destination,
          local: '/fixture/' + node,
          settings: {
            kind: 'local',
            keep: 3,
            location: node === 'local' ? location : '/fixture/' + node,
            namespace: 'ci',
          },
          trials: [
            {
              id,
              key: 'arivo-check-' + 'a'.repeat(32),
              created: 1770000000,
              cleanup_pending: true,
            },
          ],
          items: [snapshot],
          instances: [
            {
              id,
              count: 1,
              lineage: snapshot.lineage,
              latest: snapshot.created,
              checked: snapshot.checked,
            },
          ],
          total: 1,
          offset: 0,
          next_offset: null,
          next_instances_offset: null,
        },
      });
    }
    if (op === unknown) {
      const body = route.request().postDataJSON();
      assert.equal(body.id, id);
      assert.equal(body.destination, destination);
      assert(body.confirm && body.request_id);
      if (op === 'backup-verify') assert.equal(body.snapshot, snapshot.snapshot);
      writes.push({ node, op });
      await acknowledge;
      return route.fulfill({
        status: 400,
        json: { state: 'unknown', error: 'Нет ответа исполнителя' },
      });
    }
    if (op === 'backup-create') {
      const body = route.request().postDataJSON();
      assert.equal(body.release, runtime.release);
      assert.equal(body.lineage, runtime.lineage);
      assert.equal(body.destination, destination);
      assert.equal(body.running, runtime.running);
      assert(body.confirm);
      if (changeDuringCreate) {
        changeDuringCreate = false;
        refused++;
        runtime.release = 'f'.repeat(32);
        return route.fulfill({
          status: 400,
          json: { code: 'backup_reconfirm', error: 'Das Sicherungsziel hat sich geändert.' },
        });
      }
      snapshot.retention_pending = !creating && !unknown && !snapshot.index_pending;
      snapshot.checked = 0;
      if (creating) await creating;
      else if (!failCheck && !unknown && !snapshot.index_pending) snapshot.checked = 1770000030;
    }
    if (op === 'backup-verify') {
      const body = route.request().postDataJSON();
      assert.equal(body.snapshot, snapshot.snapshot);
      assert.equal(body.id, id);
      assert.equal(body.destination, destination);
      assert(body.confirm && !body.keep);
      writes.push({ node, op });
      if (failCheck)
        return route.fulfill({ status: 400, json: { error: 'Временная ошибка проверки' } });
      if (unverified)
        return route.fulfill({
          json: { item: { ...snapshot, checked: 0 }, result: { data_verified: true } },
        });
      delete snapshot.index_pending;
      snapshot.checked = 1770000040;
      return route.fulfill({
        json: {
          item: snapshot,
          result: { data_verified: true, services: 1, volumes: 1, databases: 0 },
        },
      });
    }
    if (op === 'backup-trim') {
      const body = route.request().postDataJSON();
      assert.equal(body.destination, destination);
      assert.equal(body.id, id);
      assert.equal(body.snapshot, snapshot.snapshot);
      assert(body.confirm && body.request_id);
      snapshot.retention_pending = false;
    }
    writes.push({ node, op });
    if (op === 'backup-refresh')
      return route.fulfill({ json: { destination, items: lookupItems ? [] : [snapshot] } });
    return route.fulfill({
      json: op === 'backup-trim' ? { trimmed: true, item: snapshot } : snapshot,
    });
  });
  await page.route(origin + '/api/v1/panel/placements', (route) => route.fulfill({ json: plan }));
  const fields = async () => {
    for (const key of ['password', 'repeat'])
      await by('dialog [name=' + key + ']').fill('temporary-fixture-password');
    await by('dialog [name=stored]').check();
  };
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    for (const action of ['backup-setup', 'backup-start', 'backup-restore', 'backup-discard']) {
      await go('backups');
      const opened = await act(action).elementHandle();
      let release;
      hold = new Promise((resolve) => {
        release = resolve;
      });
      const sent = page.waitForRequest(origin + '/api/v1/nodes/local/backup-status');
      await opened.click();
      await sent;
      // Use the ordinary server picker while the old read is outstanding.
      await by('.nodeSelect').selectOption('edge', { force: true });
      await by('#view').getByText('/fixture/edge', { exact: true }).waitFor();
      assert.equal(new URL(page.url()).hash, '#backups');
      release();
      hold = null;
      await page.waitForFunction((button) => !button.dataset.pending, opened);
      assert.equal(await by('dialog[open]').count(), 0, action);
      assert.deepEqual(writes, []);
      await by('.nodeSelect').selectOption('local', { force: true });
      await by('#view').getByText('/fixture/local', { exact: true }).waitFor();
      assert.equal(new URL(page.url()).hash, '#backups');
    }

    // Navigation has changed the URL but the old dialog has not closed yet.
    await go('backups');
    await act('backup-setup').click();
    await fields();
    await by('[data-form=backup-storage]').evaluate((form) => {
      location.hash = '#overview';
      form.requestSubmit();
    });
    await by('.hero').waitFor();
    assert.deepEqual(writes, []);
    await go('backups');
    await act('backup-discard').click();
    await act('confirm').evaluate((button) => {
      location.hash = '#overview';
      button.click();
    });
    await by('.hero').waitFor();
    assert.deepEqual(writes, []);

    await go('backups');
    await act('backup-setup').click();
    await fields();
    assert.match(await by('#modal-title').innerText(), /panel-fixture.*local/);
    for (const [tag, label] of [
      ['de', 'Prüfen und verbinden'],
      ['en', 'Check and connect'],
      ['ru', 'Проверить и подключить'],
    ]) {
      await choose(page, tag);
      assert.equal(await by('dialog [type=submit]').innerText(), label);
      for (const field of ['password', 'repeat'])
        assert(
          await by('dialog [name=' + field + ']').evaluate(
            (el) => el.type === 'password' && el.value === 'temporary-fixture-password',
          ),
        );
      assert(await by('dialog [name=stored]').isChecked());
      assert.equal(await by('dialog [name=kind]').inputValue(), 'local');
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      assert(
        await page.evaluate(() =>
          [
            document.documentElement,
            document.querySelector('.backup-page'),
            document.querySelector('dialog[open]'),
          ].every((el) => el.scrollWidth <= el.clientWidth + 1),
        ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 1380, height: 910 });
      assert.deepEqual(writes, []);
    }
    await by('dialog [type=submit]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(writes, [{ node: 'local', op: 'backup-save' }]);
    writes.length = 0;
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await act('backup-start').click();
    await by('dialog')
      .getByText(/останется остановленным/)
      .waitFor();
    runtime.running = true;
    await by('dialog [type=submit]').click();
    await by('dialog')
      .getByText(/приложение будет недоступно/)
      .waitFor();
    assert.deepEqual(writes, []);
    const request = Promise.withResolvers();
    hold = request.promise;
    const pending = page.waitForRequest(origin + '/api/v1/nodes/local/backup-status');
    await by('dialog [type=submit]').click();
    await pending;
    await choose(page, 'de');
    assert.match(await by('dialog [data-progress]').innerText(), /Speicher und laufendes Release/);
    destination = 'e'.repeat(64);
    location = '/fixture/replacement';
    request.resolve();
    hold = null;
    await by('dialog')
      .getByText(/fixture\/replacement/)
      .waitFor();
    assert.match(await by('dialog').innerText(), /Es wurde nichts kopiert/);
    await choose(page, 'en');
    assert.match(await by('dialog').innerText(), /Nothing was copied/);
    await choose(page, 'ru');
    assert.equal(
      await by('dialog [type=submit]').innerText(),
      'Подтвердить новые условия и создать копию',
    );
    assert.deepEqual(writes, []);
    runtime.release = 'c'.repeat(32);
    await by('dialog [type=submit]').click();
    await by('dialog')
      .getByText(/cccccccccccc/)
      .waitFor();
    assert.deepEqual(writes, []);
    // A changed target after preflight must require fresh consent, even
    // when the response is in a different language from the panel.
    changeDuringCreate = true;
    await by('dialog [type=submit]').click();
    await by('dialog')
      .getByText(/ffffffffffff/)
      .waitFor();
    assert.equal(refused, 1);
    assert.deepEqual(writes, []);
    await by('dialog [name=verify]').uncheck();
    await by('dialog [type=submit]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(writes, [{ node: 'local', op: 'backup-create' }]);

    await page.setViewportSize({ width: 320, height: 740 });
    await act('backup-trim').waitFor();
    assert.match(await by('#view').innerText(), /Данные проверены/);
    for (const [notice, expected] of [
      [{ unreadable_snapshot: 'c'.repeat(64) }, /Очистка всего хранилища приостановлена/],
      [{ partial_index: true }, /Проверен отдельный снимок/],
    ]) {
      indexNotice = notice;
      await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
      await by('#view').getByText(expected).waitFor();
      assert.equal(await act('backup-trim').count(), 0);
      assert(await act('backup-restore').isEnabled());
      assert(await act('backup-start').isEnabled());
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    }
    indexNotice = {};
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await act('backup-trim').click();
    await act('confirm').waitFor();
    assert.match(await by('dialog').innerText(), /fixture\/replacement/);
    assert.match(await by('dialog').innerText(), /этой установки/);
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await page.keyboard.press('Escape');
    assert.equal(writes.length, 1);
    await act('backup-trim').click();
    await act('confirm').click();
    await act('backup-trim').waitFor({ state: 'hidden' });
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-trim'],
    );
    writes.length = 0;
    failCheck = true;
    await act('backup-start').click();
    await by('dialog [type=submit]').click();
    await by('dialog').getByRole('button', { name: 'Повторить проверку' }).waitFor();
    assert.equal(await by('[data-form=backup-create]').count(), 0);
    assert.match(await by('dialog').innerText(), /Копия сохранена/);
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    for (const tag of ['en', 'de', 'ru']) {
      await choose(page, tag);
      assert.equal(
        await by('[data-form=backup-recover]').getAttribute('data-id'),
        snapshot.snapshot,
      );
      assert.equal(await by('[data-form=backup-create]').count(), 0);
      assert.deepEqual(
        writes.map((r) => r.op),
        ['backup-create', 'backup-verify'],
      );
    }
    failCheck = false;
    await by('dialog [type=submit]').click();
    await act('backup-finish').click();
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify', 'backup-verify'],
    );
    for (const verify of [false, true]) {
      writes.length = 0;
      snapshot.index_pending = true;
      failCheck = verify;
      await by('#view[aria-busy]').waitFor({ state: 'detached' });
      await act('backup-start').click();
      await by('dialog [name=verify]').setChecked(verify);
      await by('dialog [type=submit]').click();
      const retry = by('dialog').getByRole('button', { name: 'Сверить и проверить снимок' });
      await retry.waitFor();
      assert((await by('dialog').innerText()).includes(snapshot.snapshot));
      assert.equal(await by('[data-form=backup-create]').count(), 0);
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      failCheck = false;
      await retry.click();
      await act('backup-finish').click();
      assert.deepEqual(
        writes.map((r) => r.op),
        verify
          ? ['backup-create', 'backup-verify', 'backup-verify']
          : ['backup-create', 'backup-verify'],
      );
    }
    writes.length = 0;
    snapshot.index_pending = true;
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await act('backup-start').click();
    await by('dialog [name=verify]').uncheck();
    await by('dialog [type=submit]').click();
    await by('dialog').getByRole('button', { name: 'Сверить и проверить снимок' }).waitFor();
    await act('backup-finish').click();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await by('#backup-progress').filter({ hasText: snapshot.snapshot }).waitFor();
    assert(await act('backup-start').isDisabled());
    assert(await act('backup-restore').isDisabled());
    delete snapshot.index_pending;
    for (const match of [
      [],
      [{ ...snapshot, id: 'other:prod' }],
      [{ ...snapshot, snapshot: 'c'.repeat(64) }],
    ]) {
      lookupItems = match;
      await act('backup-read').click();
      await by('dialog')
        .getByText(/Снимок пока не найден/)
        .waitFor();
      assert((await by('dialog').innerText()).includes(snapshot.snapshot));
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await page.keyboard.press('Escape');
      assert(await act('backup-start').isDisabled());
    }
    // The target can appear behind the first page after indexing.
    lookupItems = [snapshot];
    await act('backup-read').click();
    await by('#backup-progress').waitFor({ state: 'hidden' });
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', ...Array(4).fill('backup-refresh')],
    );
    lookupItems = undefined;
    writes.length = 0;
    unverified = true;
    await act('backup-start').click();
    await by('dialog [type=submit]').click();
    await by('dialog')
      .getByText(/Результат проверки неизвестен/)
      .waitFor();
    await act('backup-finish').click();
    unverified = false;
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await act('backup-read').click();
    await by('#backup-progress').waitFor({ state: 'hidden' });
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify', 'backup-refresh'],
    );
    writes.length = 0;
    snapshot.index_pending = true;
    unknown = 'backup-verify';
    await act('backup-start').click();
    await by('dialog [type=submit]').click();
    await by('dialog')
      .getByText(/Результат проверки неизвестен/)
      .waitFor();
    assert((await by('dialog').innerText()).includes(snapshot.snapshot));
    await act('backup-finish').click();
    unknown = null;
    delete snapshot.index_pending;
    // A changed revision of the same location cannot confirm the receipt.
    destination = '7'.repeat(64);
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await act('backup-read').click();
    await by('dialog')
      .getByText(/Настройки хранилища изменились/)
      .waitFor();
    await page.keyboard.press('Escape');
    assert(await act('backup-start').isDisabled());
    await act('backup-read').click();
    await by('dialog').getByRole('button', { name: 'Разрешить новую копию' }).click();
    await by('#backup-progress').waitFor({ state: 'hidden' });
    assert(!(await act('backup-start').isDisabled()));
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify', 'backup-refresh', 'backup-refresh'],
    );
    for (const [action, operation] of [
      ['backup-start', 'backup-create'],
      ['backup-start', 'backup-verify'],
      ['backup-restore', 'backup-verify'],
    ]) {
      for (const closed of [false, true]) {
        await by('#view[aria-busy]').waitFor({ state: 'detached' });
        writes.length = 0;
        // A previous successful verification isn't the missing receipt for this attempt.
        if (action === 'backup-restore') snapshot.checked = 1770000040;
        unknown = operation;
        let release;
        acknowledge = new Promise((resolve) => {
          release = resolve;
        });
        await act(action).click();
        const form = await by('dialog[open] form').elementHandle();
        if (action === 'backup-restore') {
          const keep = by('dialog [name=keep]');
          await keep.check();
          if (!closed) {
            for (const tag of ['de', 'en', 'ru']) {
              await choose(page, tag);
              assert(await keep.isChecked());
              assert.equal(await by('dialog [name=instance]').inputValue(), id);
              assert.equal(
                await by('[data-form=backup-recover]').getAttribute('data-id'),
                snapshot.snapshot,
              );
              assert.deepEqual(writes, []);
            }
          }
        }
        const sent = page.waitForRequest(origin + '/api/v1/nodes/local/' + operation);
        await by('dialog [type=submit]').click();
        const request = await sent;
        if (action === 'backup-restore') assert.equal(request.postDataJSON().keep, true);
        if (closed) {
          await page.keyboard.press('Escape');
          await by('dialog[open]').waitFor({ state: 'hidden' });
        }
        release();
        await page.waitForFunction((f) => !f.dataset.pending, form);
        const note =
          operation === 'backup-create'
            ? /Результат создания неизвестен/
            : /Результат проверки неизвестен/;
        if (closed) {
          assert.equal(await by('dialog[open]').count(), 0);
          assert.doesNotMatch(
            await by('#toast').innerText(),
            /Не удалось создать|Повторите проверку/,
          );
        } else {
          assert.match(await by('dialog').innerText(), note);
          assert.equal(await by('dialog [type=submit],dialog form').count(), 0);
          assert.doesNotMatch(
            await by('dialog').innerText(),
            /Повторить проверку|Повторите проверку/,
          );
          assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
          await act('backup-finish').click();
        }
        await by('#backup-progress').filter({ hasText: note }).waitFor();
        assert(await act('backup-start').isDisabled());
        const expected =
          action === 'backup-start' && operation === 'backup-verify'
            ? ['backup-create', 'backup-verify']
            : [operation];
        assert.deepEqual(
          writes.map((r) => r.op),
          expected,
        );
        if (closed && operation === 'backup-create') {
          // A new repository has no evidence about the original operation.
          destination = 'f'.repeat(64);
          location = '/fixture/third';
          await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
          await by('#view').getByText(location, { exact: true }).waitFor();
          await by('#backup-progress')
            .filter({ hasText: /прежнего хранилища/ })
            .waitFor();
          assert.match(await by('#backup-progress').innerText(), /Обновить список/);
          assert(await act('backup-start').isDisabled());
          assert(await act('backup-restore').isDisabled());
        }
        unknown = null;
        await act('backup-read').click();
        await by('#backup-progress').waitFor({ state: 'hidden' });
        assert.deepEqual(
          writes.map((r) => r.op),
          [...expected, 'backup-refresh'],
        );
        assert(!(await act('backup-start').isDisabled()));
      }
    }
    console.log(
      'ok  HTTP 400 unknown backup, verification and retained trial require review without resubmission',
    );
    const closedCreation = async (afterClose) => {
      writes.length = 0;
      let release;
      creating = new Promise((resolve) => {
        release = resolve;
      });
      await by('#view[aria-busy]').waitFor({ state: 'detached' });
      await act('backup-start').click();
      const form = await by('dialog [data-form=backup-create]').elementHandle();
      const sent = page.waitForRequest(origin + '/api/v1/nodes/local/backup-create');
      await by('dialog [type=submit]').click();
      await sent;
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await afterClose();
      release();
      creating = null;
      await page.waitForFunction((f) => !f.dataset.pending, form);
    };
    const inFlight = [];
    const logRequest = (request) => {
      const op = new URL(request.url()).pathname.split('/').pop();
      if (op === 'backup-create' || op === 'backup-verify') inFlight.push(op);
    };
    page.on('request', logRequest);
    await closedCreation(async () => {
      assert(await act('backup-start').isDisabled());
      assert.match(await by('#backup-progress').innerText(), /Создаём копию/);
      await page.setViewportSize({ width: 1366, height: 840 });
      const draft = require('./draft_language.cjs');
      for (const [tag, label] of [
        ['de', 'Sicherung wird erstellt'],
        ['en', 'Creating backup'],
        ['ru', 'Создаём копию'],
      ]) {
        await draft(page, tag);
        assert((await by('#backup-progress').innerText()).includes(label));
        assert(await act('backup-start').isDisabled());
        assert.deepEqual(inFlight, ['backup-create']);
        assert.deepEqual(writes, []);
      }
    });
    page.off('request', logRequest);
    assert.deepEqual(inFlight, ['backup-create', 'backup-verify']);
    assert.deepEqual(writes, [
      { node: 'local', op: 'backup-create' },
      { node: 'local', op: 'backup-verify' },
    ]);
    await by('#view')
      .getByText(/Данные проверены/)
      .waitFor();
    await closedCreation(async () => {
      await act('backup-setup').click();
      await by('dialog [name=password]').fill('new-draft');
    });
    assert.equal(await by('dialog [name=password]').inputValue(), 'new-draft');
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify'],
    );
    await page.keyboard.press('Escape');
    await closedCreation(async () => {
      await go('overview');
      await by('.hero').waitFor();
    });
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify'],
    );
    assert.equal(new URL(page.url()).hash, '#overview');
    await go('backups');
    await by('#view').getByText(location, { exact: true }).waitFor();
    await closedCreation(async () => {
      await by('.nodeSelect').selectOption('edge', { force: true });
      await by('#view').getByText('/fixture/edge', { exact: true }).waitFor();
      await by('.nodeSelect').selectOption('local', { force: true });
      await by('#view').getByText(location, { exact: true }).waitFor();
    });
    assert.deepEqual(writes, [{ node: 'local', op: 'backup-create' }]);
    await by('#backup-progress')
      .filter({ hasText: /Проверка не запущена/ })
      .waitFor();
    await by('[data-backup-row]').getByText('Этот снимок нужно проверить').waitFor();
    await act('backup-restore').click();
    await by('dialog [type=submit]').click();
    await act('backup-finish').click();
    assert.deepEqual(
      writes.map((r) => r.op),
      ['backup-create', 'backup-verify'],
    );
    await by('#backup-progress').waitFor({ state: 'hidden' });
    await closedCreation(async () => {
      // Logging out and signing in under the same name cannot authorize
      // another request belonging to the former browser session.
      await page.evaluate(() => window.dispatchEvent(new Event('session-ended')));
    });
    assert.deepEqual(writes, [{ node: 'local', op: 'backup-create' }]);
    console.log(
      'ok  a saved snapshot only retries verification, dialog close continues, server/session changes stop follow-ups',
    );
    // The session-ended event returns the public screen to English. Start
    // the next scenario in the fixture owner's restored Russian session.
    assert.equal(await by('html').getAttribute('lang'), 'en');
    await hits(true);
    await page.reload();
    await by('#view').getByText(location, { exact: true }).waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    assert.deepEqual(writes, [{ node: 'local', op: 'backup-create' }]);
    writes.length = 0;
    runtime.lineage = 'f'.repeat(32);
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await by('#view')
      .getByText(/Другая установка/)
      .waitFor();
    protocol = undefined;
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await by('#view')
      .getByText(/Обновите агент и исполнитель/)
      .waitFor();
    for (const action of [
      'backup-setup',
      'backup-start',
      'backup-restore',
      'backup-read',
      'backup-trim',
    ])
      assert.equal(await act(action).count(), 0);
    assert.deepEqual(writes, []);
    console.log(
      'ok  a retention warning does not repeat the backup; legacy agents keep read-only history',
    );
    await go('placement/lost-launch');
    await by('#placement-state [data-state=running]').waitFor();
    plan.state = plan.targets[0].state = 'unknown';
    await by('#placement-state [data-state=unknown]').waitFor();
    assert.equal(await act('stop-source').count(), 0);
    assert.match(await by('#placement-state').innerText(), /Повторного запуска не будет/);
    assert.match(await by('#deploy-dock [data-state=unknown]').innerText(), /Требует проверки/);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    plan.state = plan.targets[0].state = 'done';
    await act('placement-detail').click();
    await act('stop-source').waitFor();
    await by('#deploy-dock [data-state=done]').waitFor();
    assert.equal(api.commands('panel/placement-start').length, 0);
    assert.equal(api.commands('panel/placement-stop').length, 0);
    let stops = 0;
    await page.route(origin + '/api/v1/panel/placement-stop', (r) => {
      stops++;
      plan.state = 'unknown';
      return r.fulfill({ status: 400, json: { state: 'unknown', error: 'Проверьте сервер' } });
    });
    await act('stop-source').click();
    await act('confirm').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    const state = by('#placement-state');
    await state.getByText('Проверить исходный инстанс').waitFor();
    assert.equal(await act('stop-source').count(), 0);
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await state.locator('[data-target=edge][data-state=done]').waitFor();
    assert.match(await state.innerText(), /Остановка не подтверждена/);
    assert.equal(await state.locator('[data-action=stop-source]').count(), 0);
    assert.equal(await state.locator('[data-action=open-placement][data-id=local]').count(), 1);
    assert.equal(stops, 1);
    console.log(
      'ok  an unknown stop keeps the destination confirmed and routes to the source for review',
    );
    api.check();
    await hits();
    console.log(
      'ok  backup forms stay with the reviewed server and placement reconciliation does not redeploy',
    );
  } finally {
    await page.close();
  }
};
