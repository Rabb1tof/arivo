const assert = require('node:assert/strict');
module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const act = (key) => by('[data-action="' + key + '"]:visible').first();
  const wide = page.viewportSize();
  const routes = /\/panel\/(?:release|check-release|release-track|start-release)$/;
  const current = '0.11.0-rc.1';
  const next = '0.12.0-rc.2';
  const requests = [];
  let track = 'installed',
    checked = true;
  let plan;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    if (op === 'release-track') {
      track = data.track;
      checked = false;
    }
    if (op === 'check-release') checked = true;
    if (op === 'start-release') {
      requests.push(data);
      plan = { version: next, track, steps: [{ id: 'local', name: 'Arivo', state: 'waiting' }] };
    }
    const available = !checked
      ? null
      : track === 'prerelease'
        ? next
        : track === 'stable'
          ? '0.3.3'
          : current;
    const newer = available === next;
    const release = {
      current,
      track,
      available,
      pinned: true,
      prerelease_supported: true,
      configured: true,
      official: true,
      checked: checked ? 1777000000 : 0,
      prerelease: true,
      available_prerelease: available !== '0.3.3',
      notes: available ? { version: available, changes: ['Проверка канала и подписи'] } : null,
      history: [],
    };
    const nodes = [
      {
        id: 'local',
        name: 'Основной',
        local: true,
        control: true,
        updates: true,
        version: current,
        online: true,
        update_available: newer,
      },
      {
        id: 'old',
        name: 'Старый агент',
        control: true,
        updates: true,
        version: '0.3.3',
        online: true,
        update_available: newer,
        track_unsupported: true,
      },
    ];
    return r.fulfill({ json: { release, nodes, plan, checks: true } });
  });
  try {
    await page.setViewportSize({ width: 2560, height: 1440 });
    await nav('overview');
    await nav('updates');
    assert.equal(await by('.release-hero').count(), 0);
    await act('arivo-versions').click();
    await page.waitForURL(/#updates\/panel$/);
    await by('.release-hero').waitFor();
    assert.equal(await by('#component-results').count(), 0);
    await by('#view [data-action=go][data-id=updates]')
      .filter({ hasText: 'К обновлениям' })
      .click();
    await act('arivo-versions').click();
    await page.waitForURL(/#updates\/panel$/);
    const select = by('.release-track [name=track]');
    assert.equal(await select.inputValue(), 'installed');
    assert.match(await by('.release-hero').innerText(), /Панель Arivo · Предрелиз/);
    assert.equal(await act('plan-release').count(), 0);
    await select.selectOption('stable');
    await by('.release-history')
      .getByText(/Стабильный выпуск · v0.3.3/)
      .waitFor();
    assert.equal(await act('plan-release').count(), 0);
    await select.selectOption('prerelease');
    await by('.release-state')
      .filter({ hasText: /Доступен предрелиз/ })
      .waitFor();
    assert.equal(await by('[name=target][value=old]').isDisabled(), true);
    assert.equal(await by('[name=target][value=old]').isChecked(), false);
    assert.match(await act('plan-release').innerText(), /Установить предрелиз/);
    await shot('release-tracks');
    await page.setViewportSize({ width: 375, height: 815 });
    await by('#view [data-action=go][data-id=updates]')
      .filter({ hasText: 'К обновлениям' })
      .click();
    await act('arivo-versions').click();
    await page.waitForURL(/#updates\/panel$/);
    await act('plan-release').waitFor();
    await assertNoOverflow(page);
    await shot('release-tracks-mobile');
    await act('plan-release').click();
    await by('dialog')
      .getByText(/может работать нестабильно/)
      .waitFor();
    await assertNoOverflow(page);
    await page.keyboard.press('Escape');
    assert.equal(requests.length, 0);
    await act('plan-release').click();
    await act('confirm').click();
    await by('#view')
      .getByText(/В очереди/)
      .first()
      .waitFor();
    assert.deepEqual(requests, [
      { track: 'prerelease', ids: ['local'], version: next, accept_prerelease: true },
    ]);
    assert.equal(await select.count(), 0);
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  explicit prerelease selection, older stable, blocked agents, mobile consent and single launch',
  );
};
