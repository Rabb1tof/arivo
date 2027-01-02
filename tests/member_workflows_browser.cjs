// Real owner and two group-backed operators on the temporary loopback panel.
// The only running rule is in dry-run mode. No system installations are requested.
const assert = require('node:assert/strict');
const path = require('node:path');
const { randomBytes } = require('node:crypto');

module.exports = async ({ page, browser, nav, assertNoOverflow, languageEvent }) => {
  const locator = (p, name, id = '') =>
    p
      .locator('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible')
      .first();
  const act = (p, name, id = '') => locator(p, name, id).click();
  const value = (p, name) => p.locator('dialog [name="' + name + '"]');
  const submit = (p, form) => p.locator('[data-form="' + form + '"] [type=submit]').click();
  const submitOwner = () => submit(page, 'access-policy');
  const memberPages = [];
  const errors = [];
  const mobile = { width: 360, height: 800 },
    wide = { width: 1440, height: 940 };
  const capture = async (p, name) => {
    await assertNoOverflow(p);
    if (await p.locator('dialog[open]').count())
      assert(
        await p.locator('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'workflow dialog overflow',
      );
    if (process.env.ARIVO_SCREENSHOTS)
      await p.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, name + '.png') });
  };
  const group = async (name, zones, change) => {
    await act(page, 'members');
    await act(page, 'group-add');
    await value(page, 'name').fill(name);
    if (change) {
      await value(page, 'role').selectOption('operator');
      await page.locator('dialog [name=rights][value=change]').check();
      await value(page, 'mode').selectOption('allow');
    }
    await act(page, 'grant-none');
    for (const zone of zones)
      await page.locator('dialog [name=zones][value="' + zone + '"]').check();
    for (const box of await value(page, 'nodes').all()) await box.check();
    await submitOwner();
    await page.locator('dialog .team-group').filter({ hasText: name }).waitFor();
    await page.keyboard.press('Escape');
  };
  const visit = async (name, groupName, split) => {
    await act(page, 'members');
    await act(page, 'grant-new');
    await value(page, 'name').fill(name);
    if (split) {
      await act(page, 'grant-none');
      await page.locator('dialog [name=zones][value=servers]').check();
    } else await value(page, 'role').selectOption('groups');
    await page
      .locator('dialog label')
      .filter({ hasText: groupName })
      .locator('[name=groups]')
      .check();
    await submitOwner();
    const code = await page.locator('#new-access').inputValue();
    await page.keyboard.press('Escape');
    const p = await browser.newPage({ viewport: wide, locale: 'ru-RU' });
    memberPages.push(p);
    p.setDefaultTimeout(9500);
    p.on('pageerror', (e) => errors.push(e.message));
    p.on('response', (response) => {
      const u = new URL(response.url());
      if (u.pathname.includes('/api/v1/') && response.status() >= 400)
        errors.push([u.pathname.split('/').pop(), response.status()]);
    });
    await p.goto(new URL('/', page.url()).href);
    await act(p, 'join-team');
    const password = randomBytes(16).toString('hex');
    for (const [key, val] of Object.entries({ name, password, repeat: password, code })) {
      await p.locator('[data-form=member-signin] [name="' + key + '"]').fill(val);
    }
    await submit(p, 'member-signin');
    await act(p, 'go', 'workflows');
    await p.locator('#member-workflows').waitFor();
    return p;
  };
  const initiate = async (p, form, action) => {
    const response = p.waitForResponse(
      (r) => r.url().endsWith('/panel/' + action) && r.request().method() === 'POST',
    );
    await submit(p, form);
    const answer = await response;
    const body = answer.request().postDataJSON(),
      result = await answer.json();
    assert.match(body.request_id, /^[0-9a-f-]{36}$/);
    assert.equal(result.operation_id, body.request_id);
    assert.equal(answer.status(), 202);
    assert.equal(result.state, 'pending');
    await p.locator('[data-workflow-pending]').waitFor();
    return result.operation_id;
  };
  const decide = async (id, approve) => {
    await act(page, 'inbox');
    await act(page, 'review-op', id);
    await act(page, approve ? 'decide-yes' : 'decide-no', id);
    await page.locator('#inbox').waitFor();
    await page.keyboard.press('Escape');
  };
  try {
    await nav('settings');
    await group('Автоправила', ['servers', 'triggers', 'profiles', 'maintenance', 'updates'], true);
    await group('Раздельные права', ['triggers'], false);
    const operator = await visit('work-operator', 'Автоправила', false);
    const reader = await visit('work-reader', 'Раздельные права', true);
    const setLanguage = async (target, tag) => {
      const url = target.url();
      const position = await target.locator('.nodeSelect').inputValue();
      await act(target, 'account-language');
      const selected = target.locator(
        'dialog[open] [data-action=choose-language][data-id="' + tag + '"]',
      );
      const before = await target.locator('html').getAttribute('lang');
      if (before !== tag) {
        const [response] = await Promise.all([
          target.waitForResponse((r) => r.url().endsWith('/auth/language')),
          selected.click(),
        ]);
        assert.equal(response.status(), 200);
        assert.deepEqual(response.request().postDataJSON(), { language: tag });
      }
      await target
        .locator('html[lang="' + tag + '"] dialog[open] [aria-pressed=true][data-id="' + tag + '"]')
        .waitFor();
      await target.keyboard.press('Escape');
      await target.locator('dialog[open]').waitFor({ state: 'hidden' });
      assert.equal(target.url(), url);
      assert.equal(await target.locator('.nodeSelect').inputValue(), position);
    };
    const people = [page, operator, reader];
    const tags = () => Promise.all(people.map((p) => p.locator('html').getAttribute('lang')));
    const switchAll = (...choices) => Promise.all(people.map((p, i) => setLanguage(p, choices[i])));
    assert.deepEqual(await tags(), ['ru', 'en', 'en']);
    await switchAll('en', 'ru', 'de');
    assert.deepEqual(await tags(), ['en', 'ru', 'de']);
    await switchAll('ru', 'de', 'en');
    await Promise.all([operator.reload(), reader.reload()]);
    await Promise.all([operator, reader].map((p) => p.locator('#member-workflows').waitFor()));
    assert.deepEqual(await tags(), ['ru', 'de', 'en']);
    const event = await languageEvent();
    const entry = (p) => p.locator('[data-notice="' + event + '"]');
    await Promise.all(
      people.map(async (p) => {
        await act(p, 'inbox');
        await p.locator('#notice-list').waitFor();
      }),
    );
    const heading = (p) => entry(p).locator('.notice-body>b').first();
    await heading(page)
      .filter({ hasText: 'Доступен каталог шаблонов Winter · ÄÖÜ · 2 изменения' })
      .waitFor();
    await heading(operator)
      .filter({ hasText: 'Vorlagenkatalog Winter · ÄÖÜ verfügbar · 2 Änderungen' })
      .waitFor();
    assert.equal(await entry(reader).count(), 0);
    assert.ok(!(await reader.locator('#notice-list').innerText()).includes('Winter'));
    await entry(page).locator('[data-action=read-notice]').click();
    await page.locator('[data-notice="' + event + '"]:not(.unread)').waitFor();
    assert.ok(await entry(operator).locator('[data-action=read-notice]').isVisible());
    await Promise.all(people.map((p) => p.keyboard.press('Escape')));
    await switchAll('ru', 'ru', 'ru');
    console.log(
      'ok  one real catalog record reaches two authorized readers in their own languages and preserves separate read receipts',
    );
    console.log(
      'ok  three simultaneous account languages follow identity without changing route or target',
    );
    // The operator's one assignment includes both the rule and its source.
    await act(operator, 'trigger-new');
    assert.equal(await value(operator, 'signal').inputValue(), 'disk');
    assert.equal(await value(operator, 'action').inputValue(), 'notify');
    assert.equal(await value(operator, 'service').count(), 0);
    await value(operator, 'name').fill('Диск рабочего сервера');
    await act(operator, 'trigger-test');
    await operator.locator('[data-rule-preview]').filter({ hasText: 'порог' }).waitFor();
    await capture(operator, 'member-rule-desktop');
    // Lose the first response after the hub has persisted the request.
    // The form must reuse its UUID so the owner receives one proposal.
    let original;
    await operator.route(
      /\/panel\/trigger-save$/,
      async (route) => {
        const reply = await route.fetch();
        original = (await reply.json()).operation_id;
        await route.abort('failed');
      },
      { times: 1 },
    );
    await submit(operator, 'trigger-save');
    await operator.locator('dialog [role=alert]').filter({ hasText: /\S/ }).waitFor();
    const ticket = await initiate(operator, 'trigger-save', 'trigger-save');
    assert.equal(ticket, original);
    await setLanguage(operator, 'de');
    assert.deepEqual(await tags(), ['ru', 'de', 'ru']);
    await setLanguage(operator, 'ru');
    await operator
      .locator('[data-workflow-pending]')
      .filter({ hasText: 'владельца · 1' })
      .waitFor();
    assert.equal(await locator(operator, 'trigger-detail').count(), 0);
    await operator.setViewportSize(mobile);
    await capture(operator, 'member-rules-mobile');
    await decide(ticket, true);
    await act(operator, 'retry');
    await locator(operator, 'trigger-detail').waitFor();
    await act(operator, 'trigger-detail');
    assert.equal(await locator(operator, 'trigger-delete').count(), 0);
    await operator.keyboard.press('Escape');
    // Separate grants to read the server and rule must never combine.
    await reader.setViewportSize(mobile);
    await act(reader, 'retry');
    await reader.locator('#trigger-rules').waitFor();
    assert.equal(await locator(reader, 'trigger-detail').count(), 0);
    assert.equal(await locator(reader, 'trigger-new').count(), 0);
    assert.equal(await locator(reader, 'member-workflow', 'profiles').count(), 0);
    assert.equal(await locator(reader, 'member-workflow', 'care').count(), 0);
    await capture(reader, 'member-rules-readonly');
    await act(operator, 'member-workflow', 'profiles');
    await act(operator, 'profile-edit');
    await value(operator, 'name').fill('Профиль оператора');
    await value(operator, 'minutes').selectOption('1');
    await submit(operator, 'profile-save');
    await operator
      .locator('#profiles-page .list-row')
      .filter({ hasText: 'Профиль оператора' })
      .locator('[data-action=profile-review]')
      .click();
    await act(operator, 'profile-exceptions');
    await operator.locator('dialog [name=skip][value=metrics]').check();
    await capture(operator, 'member-profile-mobile');
    const exception = await initiate(operator, 'profile-skip', 'profile-exceptions');
    await decide(exception, false);
    await act(operator, 'member-workflow', 'care');
    await submit(operator, 'care-nodes');
    await operator.locator('[data-form=care-plan] [name=minimum]').fill('1');
    await submit(operator, 'care-plan');
    await operator.locator('[data-form=care-confirm]').waitFor();
    await operator.locator('#toast.show').waitFor({ state: 'hidden' });
    await capture(operator, 'member-plan-mobile');
    const care = await initiate(operator, 'care-confirm', 'care-start');
    await decide(care, false);
    assert.deepEqual(errors, []);
    // Delete fixture objects through their ordinary owner screens.
    await nav('jobs');
    await locator(page, 'trigger-detail').waitFor();
    await page
      .locator('#trigger-rules [data-action=trigger-detail]')
      .filter({ hasText: 'Диск рабочего сервера' })
      .click();
    await act(page, 'trigger-delete');
    await act(page, 'confirm');
    await page
      .locator('#trigger-rules [data-action=trigger-detail]')
      .filter({ hasText: 'Диск рабочего сервера' })
      .waitFor({ state: 'detached' });
    await nav('nodes');
    await act(page, 'profile-open', 'local');
    await page
      .locator('#profiles-page .list-row')
      .filter({ hasText: 'Профиль оператора' })
      .locator('[data-action=profile-edit]')
      .click();
    await act(page, 'profile-delete');
    await act(page, 'confirm');
    await page
      .locator('#profiles-page .list-row')
      .filter({ hasText: 'Профиль оператора' })
      .waitFor({ state: 'detached' });
  } finally {
    for (const p of memberPages) await p.close();
  }
  await nav('settings');
  await act(page, 'members');
  for (const name of ['work-operator', 'work-reader']) {
    await page
      .locator('dialog article.grant-row')
      .filter({ hasText: name })
      .locator('[data-action=grant-revoke]')
      .click();
    await act(page, 'confirm');
    await page.locator('#delegation').waitFor();
  }
  for (const name of ['Автоправила', 'Раздельные права']) {
    await page
      .locator('dialog .team-group')
      .filter({ hasText: name })
      .locator('[data-action=group-delete]')
      .click();
    await act(page, 'confirm');
    await page.locator('#delegation').waitFor();
  }
  await page.keyboard.press('Escape');
  await nav('overview');
  console.log(
    'ok  group automation rights, private rules, separate grants, approval flow, profile changes and maintenance preview',
  );
};
