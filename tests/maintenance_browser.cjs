const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const act = (action, id) =>
    by(
      '[data-action="' + action + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible',
    ).first();
  const view = page.viewportSize();
  const field = (n) => by('dialog [name="' + n + '"]');
  const submit = () => by('dialog button[type=submit]').click();
  await nav('services');
  await act('service-filter', 'components').click();
  await act('software-check', 'inventory').click();
  await by('#component-results [data-action=component-detail]').first().waitFor({ timeout: 30000 });
  await by('#component-filters [name=kind]').selectOption('system');
  await by('#component-results').getByText('Запущенное ядро').waitFor();
  await shot('software-inventory');
  await act('job-open', 'inventory').click();
  await field('period').selectOption('week');
  await field('at').fill('09:15');
  await field('zone').fill('Europe/Moscow');
  await by('[data-next]').filter({ hasText: '15 9 * * 1-5' }).waitFor();
  assert.equal(await by('[data-next] span').count(), 3);
  await field('period').selectOption('cron');
  assert.equal(await field('cron').inputValue(), '15 9 * * 1-5');
  await field('title').fill('Снимок ПО по будням');
  await by('[data-next]').filter({ hasText: '15 9 * * 1-5' }).waitFor();
  await page.setViewportSize({ width: 375, height: 815 });
  await by('dialog [data-next]').scrollIntoViewIfNeeded();
  await assertNoOverflow(page);
  await shot('schedule-mobile');
  await submit();
  const job = by('[data-action=job-detail]').filter({ hasText: 'Снимок ПО по будням' });
  await job.click();
  await act('job-pause').click();
  await job.filter({ hasText: 'На паузе' }).waitFor();
  await assertNoOverflow(page);
  await job.click();
  await act('job-delete').click();
  await act('confirm').click();
  await job.waitFor({ state: 'detached' });
  await page.setViewportSize(view);
  await nav('updates');
  await act('software-check', 'updates').click();
  await by('#component-progress').filter({ hasText: 'проверено' }).waitFor({ timeout: 30000 });
  await shot('update-center');
  await nav('events');
  await by('.section-links [data-id=requests]').click();
  await act('request-settings').click();
  assert.equal(await field('enabled').isChecked(), false);
  await field('enabled').check();
  await field('identify').check();
  assert.equal(await field('full_ip').isChecked(), false);
  await submit();
  await by('[data-form=request-settings]').waitFor({ state: 'detached' });
  await nav('projects');
  await nav('events');
  await by('.section-links [data-id=requests]').click();
  const first = by('[data-action=request-detail]').first();
  await first.waitFor();
  await page.setViewportSize({ width: 360, height: 800 });
  await assertNoOverflow(page);
  await first.click();
  assert.ok(!(await by('dialog').innerText()).includes('arivo_k_'));
  assert.ok(
    (await by('dialog').innerText()).includes('×') ||
      (await by('dialog').innerText()).includes('…'),
  );
  await shot('http-history-mobile');
  await page.keyboard.press('Escape');
  await act('request-settings').click();
  await field('enabled').uncheck();
  await submit();
  await by('[data-form=request-settings]').waitFor({ state: 'detached' });
  await act('request-clear').click();
  await act('confirm').click();
  await first.waitFor({ state: 'detached' });
  await page.setViewportSize(view);
  console.log('ok  real_inventory_update_center_preview_schedule_pause_and_optional_incoming_log');
};
