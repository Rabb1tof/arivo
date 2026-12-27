// Real browser sessions. Keep all generated credentials out of screenshots.
const assert = require('node:assert/strict');
const { randomUUID, randomBytes } = require('node:crypto');
module.exports = async ({ page, browser, nav, shot, assertNoOverflow }) => {
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const viewport = page.viewportSize();
  assert.equal(await by('#side [data-rail][data-action=go]').count(), 8);
  await nav('settings');
  await action('members').click();
  await action('grant-new').click();
  await field('name').fill('tester');
  await field('project').fill('shop');
  await field('instance').fill('dev');
  await field('zones').filter({ visible: true }).first().waitFor();
  await by('dialog [name=zones][value=logs]').check();
  await shot('invite-member');
  await submit();
  const invite = await by('#new-access').inputValue();
  await close();
  const visitor = await browser.newPage({ viewport: { width: 375, height: 820 } });
  const pass = randomBytes(16).toString('hex');
  try {
    await visitor.goto(new URL('/', page.url()).href);
    await visitor.locator('[data-action=join-team]').click();
    for (const [name, value] of Object.entries({
      name: 'tester',
      code: invite,
      password: pass,
      repeat: pass,
    }))
      await visitor.locator('[data-form=member-signin] [name="' + name + '"]').fill(value);
    await visitor.locator('[data-form=member-signin] [type=submit]').click();
    await visitor.locator('[data-action=go][data-id=settings]').last().waitFor();
    assert.equal(await visitor.locator('#side [data-rail][data-id=integrations]').count(), 0);
    await assertNoOverflow(visitor);
    await action('members').click();
    await action('grant-revoke').click();
    await action('confirm').click();
    await by('#delegation').waitFor();
    await close();
    await visitor.reload();
    await visitor.locator('[data-action=member-login]').waitFor();
  } finally {
    await visitor.close();
  }

  await nav('integrations');
  await action('manage-api').click();
  await action('grant-new').click();
  await field('name').fill('Agent');
  await action('grant-zones').click();
  assert.equal(await by('dialog [name=rights]:checked').count(), 1);
  assert.equal(await by('dialog [name=nodes]:checked').count(), 1);
  await shot('api-key');
  await page.setViewportSize({ width: 360, height: 800 });
  await assertNoOverflow(page);
  await by('dialog [data-review]').scrollIntoViewIfNeeded();
  await shot('api-key-mobile');
  await page.setViewportSize(viewport);
  await action('grant-full').click();
  assert(await by('dialog [name=packages][value=restic]').isChecked());
  await action('grant-no-packages').click();
  assert.equal(await by('dialog [name=packages]:checked').count(), 0);
  await action('grant-packages').click();
  assert((await by('dialog [name=packages]:checked').count()) > 10);
  assert.equal(await by('dialog [name=rights]:checked').count(), 4);
  assert.equal(await by('dialog [name=nodes]:checked').count(), 1);
  await field('mode').selectOption('ask');
  await field('full_spec').check();
  await submit();
  const token = await by('#new-access').inputValue();
  assert.ok(token.startsWith('arivo_k_'));
  await close();
  const api = await browser.newContext();
  try {
    const url = new URL('/api/v1/control/nodes/local/save-storage', page.url()).href;
    const r = await api.request.post(url, {
      headers: { Authorization: 'Bearer ' + token },
      data: { minutes: 5, request_id: randomUUID() },
    });
    assert.equal(r.status(), 202);
    await action('inbox').click();
    await action('read-all').click();
    await action('review-op').click();
    await by('dialog').getByText('Agent', { exact: true }).waitFor();
    await shot('approval');
    await action('decide-yes').click();
    await by('#inbox').waitFor();
    assert.equal(await by('[data-action=review-op]').count(), 0);
    await close();
    await action('manage-api').click();
    await action('grant-revoke').click();
    await action('confirm').click();
    await by('#delegation').waitFor();
    await close();
    const denied = await api.request.get(new URL('/api/v1/openapi.json', url).href, {
      headers: { Authorization: 'Bearer ' + token },
    });
    assert.equal(denied.status(), 401);
  } finally {
    await api.close();
  }
  console.log('ok  invite_scope_revoke_scoped_key_full_profile_and_human_approval');
};
