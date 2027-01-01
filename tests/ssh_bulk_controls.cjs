// Exercise the real form with a delayed first receipt. No key material or
// network is involved, including during reconciliation of a lost response.
const assert = require('node:assert/strict');
const { origin } = require('./control_fixture.cjs');
const chooseInDialog = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function bulk(page, assertFit) {
  const rows = [1, 2].map((n) => ({
    id: 'key-' + n,
    name: 'Device ' + n,
    fingerprint: 'SHA256:fixture-' + n,
    uid: 20001,
    user: 'maria',
    login: 'maria',
    node: 'local',
    member: 'fixture-member',
    assignment: 'link-' + n,
    expires: 0,
  }));
  const root = origin + '/api/v1/';
  const by = (s) => page.locator(s);
  const act = (a) =>
    by('[data-action="' + a + '"]:visible')
      .first()
      .click();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const report = by('dialog[open]').getByText('Результат отзыва', { exact: true });
  let state;
  await page.route(root + 'panel/ssh-identities', (r) =>
    r.fulfill({ json: { assignments: state.remaining, pending: state.pending } }),
  );
  await page.route(root + 'nodes/local/ssh-key-plan', (r) => {
    const body = r.request().postDataJSON();
    const row = rows.find((item) => item.id === body.id);
    state.plans.push(body.id);
    return r.fulfill({
      json: {
        ...row,
        ...body,
        plan: 'checked' + state.plans.length,
        prepared: Math.floor(Date.now() / 1000),
      },
    });
  });
  await page.route(root + 'nodes/local/ssh-key-apply', async (r) => {
    const body = r.request().postDataJSON();
    const row = rows.find((item) => item.id === body.id);
    state.writes.push(body);
    if (state.writes.length === 1) {
      state.started();
      await state.wait;
      if (['lost', 'unknown'].includes(state.mode)) {
        state.pending = [{ ...row, request_id: body.request_id, action: 'revoke' }];
        return r.abort('failed');
      }
    }
    state.remaining = state.remaining.filter((r) => r.id !== body.id);
    return r.fulfill({ json: { ...row, action: 'revoke', applied: true } });
  });
  await page.route(root + 'panel/ssh-identity-review', (r) => {
    const body = r.request().postDataJSON();
    assert.equal(body.action, 'check');
    assert.equal(body.request_id, state.writes[0].request_id);
    state.reads++;
    if (state.mode === 'unknown') return r.fulfill({ json: { state: 'unconfirmed' } });
    state.pending = [];
    state.remaining = state.remaining.slice(1);
    return r.fulfill({ json: { state: 'confirmed' } });
  });
  for (const mode of ['escape', 'close', 'navigate', 'stop', 'lost', 'unknown']) {
    state = { mode, remaining: [...rows], writes: [], plans: [], pending: [], reads: 0 };
    state.wait = new Promise((resolve) => (state.resume = resolve));
    const started = new Promise((resolve) => (state.started = resolve));
    // Closing a completed report refreshes this directory. A second
    // navigation to the same hash would reload WebKit during that read.
    if (new URL(page.url()).hash !== '#ssh-users') await page.goto(origin + '/#ssh-users');
    await act('ssh-assignments');
    if (await report.isVisible()) await act('ssh-batch-list');
    await field('who').waitFor();
    await submit();
    await field('r0-0').check();
    await field('r0-1').check();
    await field('r0').selectOption('alex');
    await submit();
    await field('verified').check();
    await submit();
    await started;
    try {
      if (mode === 'escape') await page.keyboard.press('Escape');
      if (mode === 'close') await by('dialog [data-action=close]').first().click();
      if (mode === 'navigate') await page.goto(origin + '/#overview');
      if (mode === 'stop') {
        const before = page.viewportSize();
        await page.setViewportSize({ width: 320, height: 680 });
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        for (const [tag, what, button] of [
          ['de', 'Schlüssel 1 von 2', 'Nach dem aktuellen Schlüssel anhalten'],
          ['en', 'Key 1 of 2', 'Stop after the current key'],
          ['ru', 'Ключ 1 из 2', 'Остановить после текущего ключа'],
        ]) {
          await chooseInDialog(page, tag);
          const text = await by('dialog [data-ssh-batch] [role=status]').innerText();
          assert(text.includes(what) && text.includes('Device 1'), text);
          const stop = by('[data-action=ssh-batch-stop]');
          assert.equal(await stop.innerText(), button);
          assert.deepEqual(
            state.writes.map((row) => row.id),
            ['key-1'],
          );
          assert.deepEqual(state.plans, ['key-1', 'key-2']);
          await assertFit();
          await stop.scrollIntoViewIfNeeded();
          await captureScreen(page, 'ssh-bulk-stop-' + tag + '-320');
        }
        await act('ssh-batch-stop');
        assert(await by('dialog [data-action=ssh-batch-stop]').isDisabled());
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await page.setViewportSize(before);
      }
      if (['escape', 'close', 'navigate'].includes(mode)) {
        await by('dialog[open]').waitFor({ state: 'hidden' });
        if (mode === 'navigate') await page.goto(origin + '/#ssh-users');
        await act('ssh-assignments');
      }
    } finally {
      state.resume();
    }
    await report.waitFor();
    const stopped = ['stop', 'unknown'].includes(mode);
    assert.deepEqual(
      state.writes.map((item) => item.id),
      stopped ? ['key-1'] : ['key-1', 'key-2'],
    );
    assert.equal(new Set(state.writes.map((item) => item.request_id)).size, state.writes.length);
    assert.equal(state.reads, ['lost', 'unknown'].includes(mode) ? 1 : 0);
    assert.deepEqual(state.plans, stopped ? ['key-1', 'key-2'] : ['key-1', 'key-2', 'key-2']);
    const body = await by('dialog').innerText();
    assert.match(body, /Device 1/);
    assert.match(body, /Device 2/);
    if (stopped) assert.match(body, /Не отправлено/);
    if (mode === 'unknown') assert.match(body, /Нужна сверка/);
    if (!stopped) assert.equal(state.remaining.length, 0);
    await assertFit();
    await Promise.all([
      page.waitForResponse(root + 'nodes/local/ssh-users'),
      page.keyboard.press('Escape'),
    ]);
    await by('#view:not([aria-busy]) #ssh-page').waitFor();
  }
  console.log(
    'ok  bulk SSH revocation survives closing and navigation, honors explicit stop and reconciles without replay',
  );
};
