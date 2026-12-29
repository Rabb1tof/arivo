const assert = require('node:assert/strict');
module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const status = by('[data-package-outcome]');
  const system = { kernel: '6.8.0', checked: 1770120000, reboot_required: false };
  const result = {
    manager: 'apt',
    available: true,
    system,
    choices: [],
    updates: [],
    indexed: true,
  };
  const one = 'f'.repeat(40),
    two = '8'.repeat(40);
  const notices = [
    {
      title: 'Сервер · Доступно обновлений: 1\nnotes:prod · ' + one + ' → ' + two,
      kind: 'update',
      node: 'local',
    },
    {
      title: 'Проверено записей поддержки и безопасности · 1',
      kind: 'update',
      destination: 'security',
      node: 'local',
    },
    { title: 'Вход владельца · test-owner', kind: 'security' },
    { title: 'Установка остановлена · Недостаточно места', kind: 'error' },
    ...Array.from({ length: 7 }, (_, i) => ({
      title: 'Запуск задания ' + (i + 1),
      kind: 'schedule',
    })),
  ].map((row, i) => ({ ...row, id: 'notice-' + i, created: 1770120000 - i * 180, read: i > 2 }));
  const routes =
    /\/(?:nodes\/local\/(?:package-refresh|package-list|advisories|advisory-check)|panel\/inbox)$/;
  let releases = 0,
    unblock,
    scanned = false,
    finish;
  const hold = new Promise((r) => (unblock = r));
  const waitScan = new Promise((r) => (finish = r));
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'inbox') {
      if (data.action === 'read') notices.find((v) => v.id === data.id).read = true;
      return send({ items: notices, decisions: 0, unread: notices.filter((v) => !v.read).length });
    }
    if (op === 'advisories')
      return send({
        total: 0,
        items: [],
        totals: {},
        warnings: [],
        checked: 1770120000,
        offset: 0,
        vendor: 'Ubuntu',
        series: 'noble',
        vendor_state: scanned ? 'checked' : 'unavailable',
        vendor_error: scanned
          ? ''
          : 'Ubuntu · нет связи с источником. Локальная проверка выполнена.',
        notices: 32,
        instance_checks: [{ id: 'notes:prod', stopped: true, unavailable: true }],
      });
    if (op === 'advisory-check') {
      assert(data.vendor);
      await waitScan;
      scanned = true;
      return send({ vendor_state: 'checked', count: 1 });
    }
    if (op === 'package-list') return send(result);
    if (op === 'package-refresh') {
      releases++;
      assert(data.request_id);
      await hold;
      result.activity = { action: 'package-refresh', state: 'done', finished: 1770120200 };
      result.refreshed = 1770120200;
      return send({ refreshed: result.refreshed, manager: 'apt', updates: 0 });
    }
  });
  try {
    await page.setViewportSize({ width: 2560, height: 1440 });
    await nav('updates');
    await act('os-target').click();
    await act('package-sync').click();
    await act('confirm').click();
    await by('.os-busy').waitFor();
    assert.equal(await act('package-sync').count(), 0);
    await shot('packages-refresh');
    await nav('overview');
    await nav('updates');
    await act('os-target').click();
    await by('.os-busy').waitFor();
    assert.equal(releases, 1);
    unblock();
    await status.filter({ hasText: 'Список обновлён' }).waitFor();
    assert.match(await status.innerText(), /Доступных обновлений нет/);
    await shot('packages-done');
    result.activity = {
      state: 'failed',
      action: 'package-refresh',
      finished: 1770120300,
      message: 'Нет связи с репозиторием. Проверьте сеть и DNS сервера.',
    };
    await act('package-reload').click();
    await status.getByRole('alert').filter({ hasText: 'Нет связи с репозиторием' }).waitFor();
    assert.equal(releases, 1);
    await act('inbox').click();
    await by('#notice-list').waitFor();
    assert(!(await by('#notice-list').innerText()).includes(one));
    const bounds = await by('dialog').boundingBox();
    assert(bounds.width >= 430 && bounds.width <= 560 && bounds.x > 1900 && bounds.height <= 900);
    assert(await by('#inbox [aria-pressed=true]').evaluate((el) => el === document.activeElement));
    await assertNoOverflow(page);
    await shot('notifications-wide');
    await by('#notice-list details summary').first().click();
    assert((await by('#notice-list').innerText()).includes(one));
    await act('inbox', 'update').click();
    await by('#inbox [data-id=update][aria-pressed=true]').waitFor();
    await act('read-notice', 'notice-0').click();
    await act('read-notice', 'notice-0').waitFor({ state: 'hidden' });
    assert.equal(await by('.notice-item').count(), 2);
    await page.setViewportSize({ width: 360, height: 820 });
    await assertNoOverflow(page);
    assert(await by('dialog').evaluate((n) => n.scrollWidth <= n.clientWidth + 1));
    await shot('notifications-phone');
    await act('notice-open', 'notice-1').click();
    await page.waitForURL(/#updates\/security$/);
    await by('[data-security-sources]')
      .getByText(/Остановлены · 1/)
      .waitFor();
    assert(!(await by('#advisory-view').innerText()).includes('без ответа'));
    await act('advisory-scan').click();
    await by('dialog [name=vendor]').check();
    await by('dialog [type=submit]').click();
    await by('dialog [role=status]').filter({ hasText: 'Сверяем пакеты'.toLowerCase() }).waitFor();
    finish();
    await by('[data-security-sources]')
      .getByText(/получены бюллетени/)
      .waitFor();
    await assertNoOverflow(page);
    await shot('advisory-phone');
  } finally {
    unblock();
    finish();
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  repository refresh in flight across navigation, failures and empty results, PC alerts and stopped deployments',
  );
};
