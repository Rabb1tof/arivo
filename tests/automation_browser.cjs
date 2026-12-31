const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize();
  const mobile = { width: 375, height: 815 };
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const input = (name) => by('dialog [name="' + name + '"]');
  const submit = (name) => by('[data-form="' + name + '"] button[type=submit]').click();
  const view = () => by('#view[aria-busy]').waitFor({ state: 'detached' });
  const close = () => page.keyboard.press('Escape');
  try {
    await nav('nodes');
    await act('profile-open', 'local').click();
    await by('#profiles-page').waitFor();
    await act('profile-edit').click();
    await input('name').fill('Рабочие серверы');
    await input('retention').fill('35');
    await input('alerts').check();
    await input('threshold0').fill('76');
    await input('backup').check();
    await act('profile-schedule').click();
    await by('#profile-dates').filter({ hasText: /\d/ }).waitFor();
    await input('backup').uncheck();
    await submit('profile-save');
    await act('profile-review').click();
    await by('#profile-comparison [value=retention]').waitFor();
    await by('#profile-comparison [value=alerts]').waitFor();
    await act('profile-exceptions').click();
    await by('dialog [value=alerts]').check();
    await submit('profile-skip');
    await by('#profile-comparison summary')
      .filter({ hasText: /исключения/ })
      .click();
    await by('#profile-comparison').getByText('Сохранено локальное исключение').waitFor();
    await page.setViewportSize(mobile);
    await by('#profile-comparison').scrollIntoViewIfNeeded();
    await assertNoOverflow(page);
    await shot('profile-exceptions-mobile');
    await by('#profile-comparison [value=retention]').check();
    await submit('apply-profile');
    assert.match(await by('dialog').innerText(), /35 дн/);
    assert.doesNotMatch(await by('dialog').innerText(), /Пороги оповещений/);
    const choose = require('./dialog_language.cjs');
    for (const [locale, field, days] of [
      ['de', 'Aufbewahrungsfristen', '35 T.'],
      ['en', 'Retention periods', '35 d'],
      ['ru', 'Сроки хранения', '35 дн.'],
    ]) {
      await choose(page, locale);
      const review = by('dialog [data-form=profile-confirm]');
      assert.equal(await review.locator('.grant-row b').innerText(), field);
      assert((await review.locator('.grant-row span').innerText()).includes(days));
      assert(await by('#profile-comparison [value=retention]').isChecked());
      await assertNoOverflow(page);
      if (locale === 'de') await shot('profile-confirm-de');
    }
    await submit('profile-confirm');
    await by('#profile-comparison')
      .getByText(/Нет изменений для применения/)
      .waitFor();
    await assertNoOverflow(page);
    await page.setViewportSize(wide);
    await by('#profiles-page .list-row [data-action=profile-edit]').first().click();
    await act('profile-delete').click();
    await act('confirm').click();
    await act('profile-review').waitFor({ state: 'detached' });

    await nav('jobs');
    await act('job-open', 'updates').click();
    await by('dialog [data-action=trigger-new]').click();
    await input('name').fill('Свободное место');
    await input('signal').selectOption('disk');
    await input('threshold').fill('85');
    await input('action').selectOption('cleanup');
    assert(await input('dry_run').isChecked());
    await act('trigger-test').click();
    await by('[data-rule-preview]')
      .filter({ hasText: /порог 85/ })
      .waitFor();
    await page.setViewportSize(mobile);
    await assertNoOverflow(page);
    const preview = by('dialog [data-rule-preview]');
    for (const [locale, threshold] of [
      ['de', 'Schwelle 85'],
      ['en', 'threshold 85'],
      ['ru', 'порог 85'],
    ]) {
      await choose(page, locale);
      assert((await preview.innerText()).includes(threshold));
      assert.equal(await input('name').inputValue(), 'Свободное место');
      await assertNoOverflow(page);
    }
    await shot('trigger-disk-mobile');
    await submit('trigger-save');
    await act('trigger-detail').click();
    await act('trigger-check').click();
    await by('#trigger-rules')
      .filter({ hasText: /порог 85/ })
      .waitFor();
    await act('trigger-detail').click();
    await act('trigger-pause').click();
    await by('#trigger-rules').filter({ hasText: 'На паузе' }).waitFor();
    await act('trigger-detail').click();
    await act('trigger-edit').click();
    assert.equal(await input('signal').inputValue(), 'disk');
    assert.equal(await input('threshold').inputValue(), '85');
    await close();
    await act('trigger-detail').click();
    await act('trigger-delete').click();
    await act('confirm').click();
    await act('trigger-detail').waitFor({ state: 'detached' });
    await page.setViewportSize(wide);

    await nav('jobs');
    await act('care-open').click();
    await submit('care-nodes');
    await by('[data-form=care-plan]').waitFor();
    await by('[data-form=care-plan] [name=minimum]').fill('1');
    await submit('care-plan');
    await by('[data-form=care-confirm]').waitFor();
    await act('care-edit').click();
    await submit('care-plan');
    await by('[data-form=care-confirm]').waitFor();
    await page.setViewportSize(mobile);
    await assertNoOverflow(page);
    await shot('maintenance-preview-mobile');
    await submit('care-confirm');
    await by('[data-current-plan]').waitFor();
    await assertNoOverflow(page);
    await page.setViewportSize(wide);
    await nav('overview');
    await view();
    console.log(
      'ok  real profiles and exceptions, test rule without writes, condition details and reviewed maintenance',
    );
  } finally {
    await page.setViewportSize(wide);
  }
};
