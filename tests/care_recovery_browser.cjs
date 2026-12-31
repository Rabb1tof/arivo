// Isolate the UI decisions from the real service/agent tests. No operation
// reaches the fixture's executor in this scenario.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize(),
    by = (s) => page.locator(s);
  const click = (name) =>
    by('[data-action="' + name + '"]:visible')
      .first()
      .click();
  let recovery = 'unknown',
    cycle = 7;
  const sent = [];
  const routes = /\/panel\/care-(?:status|resume|start|stop)$/;
  const plan = () => ({
    id: 'reviewed',
    state: 'paused',
    risk: true,
    cycle,
    author: 'fixture',
    next: 0,
    start: Math.floor(Date.now() / 1000) - 60,
    end: Math.floor(Date.now() / 1000) + 3600,
    blocked: [],
    spec: { servers: [{ node: 'local' }], min_free_mib: 512 },
    servers: [
      {
        node: 'local',
        name: 'Сервер приложений',
        free: 2048 * 1024 * 1024,
        channels: [],
        services: [],
      },
    ],
    steps: [
      {
        kind: 'packages',
        index: 0,
        label: 'Update OS packages · 2',
        labels: {
          label: { key: 'server.care.packages', args: { count: 2 } },
          message: { key: 'server.care.unconfirmed', args: {} },
        },
        message: 'The result is unconfirmed.',
        state: 'failed',
        recovery,
      },
    ],
  });
  await page.route(routes, async (r) => {
    if (r.request().url().endsWith('/care-status')) return r.fulfill({ json: { plan: plan() } });
    const body = r.request().postDataJSON();
    sent.push({ action: r.request().url().split('/').pop(), body });
    cycle++;
    return r.fulfill({ json: plan() });
  });
  try {
    await nav('jobs');
    await click('care-open');
    await by('[data-care-recovery]').filter({ hasText: 'Результат не подтверждён' }).waitFor();
    await page.setViewportSize({ width: 360, height: 800 });
    await click('care-resume');
    await by('dialog')
      .getByText(/Сверить результат и продолжить/)
      .waitFor();
    await by('dialog')
      .getByText(/не повторяя команду/)
      .waitFor();
    assert.equal(sent.length, 0);
    await assertNoOverflow(page);
    await shot('maintenance-missing-result-mobile');
    const approval = await by('dialog [data-action=confirm]').elementHandle();
    await click('dialog-language');
    for (const [tag, warning] of [
      ['de', 'ohne den Befehl zu wiederholen'],
      ['en', 'without repeating the command'],
      ['ru', 'не повторяя команду'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert((await by('dialog').innerText()).includes(warning));
      const row = await by('[data-current-plan] .workflow-host .grant-row').first().textContent();
      assert(
        row.includes(
          {
            de: 'Betriebssystempakete aktualisieren · 2',
            ru: 'Обновить пакеты ОС · 2',
            en: 'Update OS packages · 2',
          }[tag],
        ),
      );
      assert(
        row.includes(
          { de: 'wiederholt den Befehl nicht', ru: 'Команду не повторяем', en: 'will not repeat' }[
            tag
          ],
        ),
      );
      assert(await approval.evaluate((el) => el.isConnected && el.closest('dialog').open));
      assert.equal(sent.length, 0);
      await assertNoOverflow(page);
    }
    await click('dialog-language');
    await click('confirm');
    await by('dialog').waitFor({ state: 'hidden' });
    assert.deepEqual(sent, [
      { action: 'care-resume', body: { id: 'reviewed', cycle: 7, confirm: true, impact: true } },
    ]);
    await page.setViewportSize(wide);
    for (const [type, notice] of [
      ['not_started', 'Команда не отправлялась исполнителю'],
      ['applied', 'только проверка результата'],
    ]) {
      await nav('jobs');
      recovery = type;
      await click('care-open');
      await by('[data-care-recovery]').filter({ hasText: notice }).waitFor();
      await click('care-resume');
      await by('dialog')
        .getByText(/Продолжить обслуживание/)
        .waitFor();
      await by('dialog').getByText(notice, { exact: false }).waitFor();
      await page.keyboard.press('Escape');
    }
    assert.equal(sent.length, 1);
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  maintenance separates uncertain delivery from verified non-start and postcheck-only recovery',
  );
};
