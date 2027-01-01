// Real owner and member sessions. Never capture the single-use invitation.
const assert = require('node:assert/strict');
const { randomBytes } = require('node:crypto');
const chooseInDialog = require('./dialog_language.cjs');
module.exports = async ({ page, browser, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const act = (name) =>
    by('[data-action="' + name + '"]:visible')
      .first()
      .click();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const viewport = page.viewportSize();
  const fit = async () => {
    await assertNoOverflow(page);
    assert(
      await by('dialog[open]').evaluate((d) => d.scrollWidth <= d.clientWidth + 1),
      'Team dialog overflows',
    );
  };
  await nav('settings');
  await act('members');
  await act('group-add');
  await field('name').fill('Дежурные');
  await by('dialog [name=zones][value=servers]').check();
  await by('dialog [data-limits] summary').click();
  await act('add-rule');
  await field('rule_operation').selectOption('node.storage');
  const writeRule = field('rule_operation').locator('option[value="node.save-storage"]');
  assert.deepEqual(await writeRule.evaluate((o) => [o.disabled, o.hidden]), [true, true]);
  await field('role').selectOption('operator');
  assert.deepEqual(await writeRule.evaluate((o) => [o.disabled, o.hidden]), [false, false]);
  await field('role').selectOption('viewer');
  await page.setViewportSize({ width: 320, height: 780 });
  await fit();
  await page.setViewportSize(viewport);
  await submit();
  await by('.team-group').filter({ hasText: 'Дежурные' }).waitFor();
  await act('group-change');
  assert.equal(await field('rule_operation').inputValue(), 'node.storage');
  assert.equal(await field('rule_mode').inputValue(), 'deny');
  await field('name').fill('Команда сайта');
  await submit();
  await by('[data-team-impact]').waitFor();
  await act('confirm');
  await by('.team-group').filter({ hasText: 'Команда сайта' }).waitFor();
  await act('grant-draft');
  await field('name').fill('reader');
  await field('role').selectOption('groups');
  await field('groups').check();
  await by('[data-inherited]').filter({ hasText: 'Команда сайта' }).waitFor();
  await page.setViewportSize({ width: 360, height: 800 });
  await fit();
  await shot('member-groups-mobile');
  await submit();
  await by('#delegation').filter({ hasText: 'Нужен код входа' }).waitFor();
  await act('grant-edit');
  await field('name').fill('team-reader');
  await field('role').selectOption('viewer');
  await field('project').fill('blog');
  await submit();
  await by('[data-team-impact]').filter({ hasText: 'reader → team-reader' }).waitFor();
  await fit();
  await act('confirm');
  await by('#delegation .team-sources summary').first().click();
  const rights = await by('#delegation .team-sources').first().innerText();
  assert.match(rights, /Команда сайта/);
  assert.match(rights, /Лично/);
  assert.match(rights, /blog/);
  await fit();
  await page.setViewportSize(viewport);
  await shot('team-rights');
  await act('team-check');
  await submit();
  await by('[data-check-result]')
    .filter({ hasText: 'Группа «Команда сайта» · Разрешено' })
    .waitFor();
  await field('operation').selectOption('lifecycle');
  await field('project').fill('blog');
  await submit();
  await by('[data-check-result]').filter({ hasText: 'Нет доступа' }).waitFor();
  const result = await by('[data-check-result] b').elementHandle();
  for (const [tag, label] of [
    ['de', 'Kein Zugriff'],
    ['en', 'No access'],
    ['ru', 'Нет доступа'],
  ]) {
    await chooseInDialog(page, tag);
    assert.equal(await result.innerText(), label);
    assert.equal(await field('operation').inputValue(), 'lifecycle');
    assert.equal(await field('project').inputValue(), 'blog');
    assert.equal(await field('instance').inputValue(), 'prod');
  }
  await fit();
  await page.keyboard.press('Escape');
  await act('members');
  await act('grant-rotate');
  await act('confirm');
  const code = await by('#new-access').inputValue();
  await page.keyboard.press('Escape');
  const visitor = await browser.newPage({ viewport: { width: 375, height: 820 } });
  visitor.setDefaultTimeout(7500);
  try {
    await visitor.goto(new URL('/', page.url()).href);
    await visitor.locator('[data-action=join-team]').click();
    const password = randomBytes(16).toString('hex');
    for (const [name, value] of Object.entries({
      name: 'team-reader',
      code,
      password,
      repeat: password,
    })) {
      await visitor.locator('[data-form=member-signin] [name="' + name + '"]').fill(value);
    }
    await visitor.locator('[data-form=member-signin] [type=submit]').click();
    await visitor.getByText('Server state', { exact: true }).waitFor();
    assert.equal(await visitor.locator('html').getAttribute('lang'), 'en');
    await visitor.locator('[data-action=go][data-id=settings]').last().click();
    await visitor.locator('.team-sources').filter({ hasText: 'Команда сайта' }).waitFor();
    assert.equal(await visitor.locator('[data-action=members]').count(), 0);
    await assertNoOverflow(visitor);
    await act('members');
    await act('group-delete');
    await by('[data-team-impact]').filter({ hasText: 'Завершится сеанс ·' }).waitFor();
    await page.setViewportSize({ width: 360, height: 780 });
    await fit();
    await shot('group-removal-mobile');
    const approval = await by('dialog [data-action=confirm]').elementHandle();
    for (const [tag, label] of [
      ['de', 'Sitzung wird beendet'],
      ['en', 'Session will end'],
      ['ru', 'Завершится сеанс'],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('[data-team-impact]').innerText();
      assert(
        text.includes(label) && text.includes('team-reader') && text.includes('Команда сайта'),
      );
      assert.doesNotMatch(text, /L-WEB-01/);
      assert(await approval.isEnabled());
      await fit();
    }
    await act('confirm');
    await by('#delegation').waitFor();
    assert.equal(await by('.team-group').count(), 0);
    await visitor.reload();
    await visitor.locator('[data-action=member-login]').waitFor();
    await act('grant-revoke');
    await by('dialog').getByText('Удалить участника из Arivo?').waitFor();
    await by('dialog')
      .getByText(/запись в Linux останутся/)
      .waitFor();
    await by('dialog [data-team-impact]')
      .filter({ hasText: 'SSH-ключи продолжат действовать' })
      .waitFor();
    assert.match(
      await by('dialog [data-team-impact]').innerText(),
      /Серверы → Доступ SSH → Выданные ключи/,
    );
    await fit();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, ssh, linux] of [
      ['de', 'SSH-Schlüssel funktionieren weiterhin', 'Linux-Konto'],
      ['en', 'SSH keys will still work', 'Linux account'],
      ['ru', 'SSH-ключи продолжат действовать', 'запись в Linux'],
    ]) {
      await chooseInDialog(page, tag);
      const text = await by('[data-team-impact]').innerText();
      for (const token of [ssh, linux, 'team-reader']) assert(text.includes(token), token);
      assert.doesNotMatch(text, /L-WEB-01/);
      await fit();
      await by('[data-team-impact] span').first().scrollIntoViewIfNeeded();
      await shot('team-remove-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await act('confirm');
    await by('#delegation').waitFor();
    assert.equal(await by('[data-action=grant-revoke]').count(), 0);
    await page.keyboard.press('Escape');
  } finally {
    await visitor.close();
    await page.setViewportSize(viewport);
  }
  console.log('ok  team_groups_drafts_individual_rights_and_preview_session_revoke');
};
