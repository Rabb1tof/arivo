// The server may finish issuing a credential after the user left the
// original confirmation. No test value may cross that UI/session boundary.
const assert = require('node:assert/strict');
const { origin } = require('./control_fixture.cjs');

module.exports = async function lateGrants(page, key, operations) {
  await page.setViewportSize({ width: 1366, height: 840 });
  const root = origin + '/api/v1/';
  const act = (name) => page.locator('[data-action="' + name + '"]:visible').first();
  const close = async () => {
    await page.keyboard.press('Escape');
    await page.locator('#modal[open]').waitFor({ state: 'hidden' });
  };
  await page.route(root + 'auth/logout', (r) => r.fulfill({ json: { ok: true } }));
  await page.route(root + 'panel/operations', (r) => r.fulfill({ json: { operations } }));
  const member = {
    id: 'viewer',
    version: 4,
    name: 'guest',
    pending: true,
    role: 'viewer',
    groups: [],
    policy: key.policy,
  };
  for (const [api, create, signout] of [
    [true, false, false],
    [true, false, true],
    [false, false, true],
    [false, false, false],
    [true, true, true],
    [false, true, false],
  ]) {
    const sentinel = 'suppressed-fixture-' + [api, create, signout].join('-');
    let resume;
    const hold = new Promise((resolve) => (resume = resolve));
    const url = root + 'panel/' + (api ? 'api-keys' : 'team');
    const writes = [];
    const deliver = async (route) => {
      const request = route.request().postDataJSON();
      if (request.action === 'list')
        return route.fulfill({
          json: api ? { keys: [key], operations } : { members: [member], groups: [], owner: 'qa' },
        });
      writes.push(request.action);
      await hold;
      return route.fulfill({ json: api ? { key, token: sentinel } : { member, code: sentinel } });
    };
    await page.route(url, deliver);
    try {
      await act(api ? 'manage-api' : 'members').click();
      await act(create ? 'grant-new' : 'grant-rotate').click();
      const source = create ? page.locator('dialog [data-form=access-policy]') : act('confirm');
      if (create) await page.locator('dialog [name=name]').fill('newentry');
      const submitted = await source.elementHandle();
      await Promise.all([
        page.waitForRequest(url),
        create ? source.locator('[type=submit]').click() : source.click(),
      ]);
      await close();
      if (signout) {
        await act('account').click();
        await page.locator('dialog [data-action=sign-out]').first().click();
        await page.locator('[data-form=handoff] [name=code]').fill('transition');
        await page.locator('[data-form=handoff] button').first().click();
        await page.locator('#side .brand').waitFor();
        // A same-URL navigation can reload WebKit and drop the held reply.
        // Keep the original document alive across the account switch.
        if (new URL(page.url()).hash !== '#settings')
          await page.locator('#side [data-action=go][data-id=settings]').click();
        await page.locator('.account-settings').waitFor();
      }
      await act('account').click();
      const replacement = await page.locator('#modal-title').elementHandle();
      resume();
      await page.waitForFunction((el) => !el.dataset.pending, submitted);
      assert.equal(await page.locator('#new-access').count(), 0);
      assert(await replacement.evaluate((el) => el.isConnected && el.closest('dialog').open));
      assert(
        !(await page.evaluate(
          (value) =>
            JSON.stringify([localStorage, sessionStorage, document.body.innerText]).includes(value),
          sentinel,
        )),
      );
      assert.deepEqual(writes, [
        api ? (create ? 'create' : 'rotate') : create ? 'invite' : 'reinvite',
      ]);
      await close();
    } finally {
      resume();
      await page.unroute(url, deliver);
    }
  }
  console.log(
    'ok  a late API key or invitation cannot replace a different dialog or appear in a later login',
  );
};
