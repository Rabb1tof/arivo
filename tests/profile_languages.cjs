// Real renderer and event handlers with deterministic account and failure responses.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
module.exports = async function profileLanguages(browser) {
  const page = await browser.newPage({
    locale: 'de-DE',
    viewport: { width: 1440, height: 910 },
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const done = await startCoverage(page, 'profile-languages');
  const by = (selector) => page.locator(selector);
  const action = (id) => by('[data-action="' + id + '"]:visible').first();
  const option = (tag) =>
    by('[data-language-picker]:visible [data-action=choose-language][data-id="' + tag + '"]');
  const wait = async (tag) => {
    await by('html[lang="' + tag + '"]').waitFor({ state: 'attached' });
    await by('[data-language-picker]:visible [aria-pressed=true][data-id="' + tag + '"]').waitFor();
    await by('[data-language-picker]:visible [aria-busy=false]').first().waitFor();
  };
  const anonymous = by('[data-language-picker=login]');
  const entry = anonymous.locator('select');
  const waitEntry = async (tag) => {
    await by(
      'html[lang=' + tag + '] [data-language-picker=login] select[aria-busy=false]',
    ).waitFor();
    assert.equal(await entry.inputValue(), tag);
    assert(await entry.isEnabled());
  };
  const selectEntry = async (tag) => {
    await entry.focus();
    // A viewport change dismisses an open list. Let that event arrive before Enter.
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
    await page.keyboard.press('Enter');
    const list = by('#arivo-choices');
    const target = list.locator('[role=option][lang=' + tag + ']');
    await target.waitFor();
    assert.equal(await list.getAttribute('aria-label'), await entry.getAttribute('aria-label'));
    await page.keyboard.press('Home');
    const i = await target.evaluate((el) => Array.from(el.parentElement.children).indexOf(el));
    for (let n = 0; n < i; n++) await page.keyboard.press('ArrowDown');
    assert.equal(await list.getAttribute('aria-activedescendant'), await target.getAttribute('id'));
    await page.keyboard.press('Enter');
    await waitEntry(tag);
  };
  const error = [];
  page.on('pageerror', (e) => error.push(e.message));
  const calls = [];
  let account = null;
  let next = { owner: 'owner', language: 'ru' };
  let fail = false;
  let delay;
  const reply = (op, fn) =>
    page.route(origin + '/api/v1/' + op, (r) =>
      r.fulfill({ json: fn(r.request().postDataJSON()) }),
    );
  await reply('auth/status', () => ({
    registered: true,
    handoff: true,
    access_version: 8,
    session: account,
  }));
  await reply('auth/handoff', () => {
    account = next;
    return { ...account, token: (next.member ? 't' : 'q').repeat(43) };
  });
  await reply('auth/logout', () => {
    account = null;
    return { ok: true };
  });
  await reply('panel/inbox', () => ({ unread: 0, items: [], decisions: 0 }));
  await reply('nodes/local/package-requirements', () => ({ manager: 'apt', tools: [] }));
  const nodes = [];
  await reply('panel/my-access', () => ({ role: 'viewer', assignments: [], nodes }));
  await page.route(origin + '/api/v1/auth/language', async (route) => {
    const body = route.request().postDataJSON();
    calls.push(body);
    const viewer = account;
    if (delay) await delay;
    if (fail) return route.fulfill({ status: 400, json: { error: 'Fixture failure' } });
    viewer.language = body.language;
    await route.fulfill({ json: body });
  });
  const signIn = async () => {
    await by('[data-form=handoff] [name=code]').fill('demo');
    await by('[data-form=handoff] [type=submit]').click();
  };
  const delayedChange = async (tag) => {
    const held = Promise.withResolvers();
    delay = held.promise;
    await action('account-language').click();
    const endpoint = origin + '/api/v1/auth/language';
    const requesting = page.waitForRequest(endpoint);
    await option(tag).click();
    const request = await requesting;
    await by('[data-language-picker] .language-options[aria-busy=true]').waitFor();
    assert.equal(await option('de').getAttribute('aria-disabled'), 'true');
    await page.keyboard.press('Escape');
    await action('account').click();
    assert.equal(
      await by('dialog [data-language-picker], dialog [data-action=dialog-language]').count(),
      0,
    );
    return async (cancelled = false) => {
      delay = null;
      held.resolve();
      assert.equal((await request.response()) === null, cancelled);
    };
  };
  try {
    await page.route(
      origin + '/api/v1/auth/status',
      (r) => r.fulfill({ json: { registered: false, activation: true, access_version: 8 } }),
      { times: 1 },
    );
    await page.goto(origin + '/');
    await waitEntry('en');
    await page.route(
      /\/i18n\/[0-9a-f]+\/locales\/de\/panel\.json$/,
      (r) => r.fulfill({ status: 503, body: 'Unavailable' }),
      { times: 1 },
    );
    await entry.selectOption('de');
    await action('retry-language').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'en');
    assert.equal(await entry.inputValue(), 'en');
    assert.equal(calls.length, 0);
    await action('retry-language').click();
    await waitEntry('de');
    await by('[data-form=begin]').waitFor();
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [width, height] of [
      [320, 680],
      [840, 390],
      [1440, 940],
    ]) {
      await page.setViewportSize({ width, height });
      assert(
        await page.evaluate(
          () =>
            document.documentElement.scrollWidth <= innerWidth + 1 &&
            [
              ...document.querySelectorAll(
                '.fr-track,.fr-track li,.fr-track li span,#firstRunForm,h1,.fr-cover,.entry-language,.entry-language select',
              ),
            ].every(
              (el) =>
                el.scrollWidth <= el.clientWidth + 1 && el.scrollHeight <= el.clientHeight + 1,
            ),
        ),
        'first sign-in at 200% text · ' + width,
      );
    }
    await done(true);
    await page.reload();
    await waitEntry('en');
    assert.equal(await entry.getAttribute('aria-label'), 'Language');
    assert.equal(
      await anonymous.locator('option[value=de]').evaluate((el) => el.selected || el.disabled),
      false,
    );
    assert.equal(await anonymous.locator('[data-action=choose-language]').count(), 0);
    assert.deepEqual((await anonymous.locator('[lang]').allTextContents()).slice(0, 3), [
      'English',
      'Русский',
      'Deutsch',
    ]);
    await by('[data-form=handoff] [name=code]').fill('sample');
    for (const [w, h, tag] of [
      [1440, 900, 'de'],
      [768, 930, 'ru'],
      [390, 844, 'en'],
      [320, 660, 'de'],
      [660, 320, 'ru'],
    ]) {
      await page.setViewportSize({ width: w, height: h });
      await selectEntry(tag);
      assert.equal(await by('[data-form=handoff] [name=code]').inputValue(), 'sample');
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      assert(await entry.evaluate((el) => el === document.activeElement));
      const logo = await anonymous.locator('.fr-word').boundingBox();
      const select = await entry.boundingBox();
      assert(
        logo.x + logo.width < select.x &&
          Math.abs(logo.y + logo.height / 2 - select.y - select.height / 2) <= 1,
      );
      await captureScreen(page, 'language-login-' + w + '-' + tag);
    }
    await selectEntry('de');
    assert.equal(calls.length, 0);
    await page.setViewportSize({ width: 1440, height: 900 });
    await signIn();
    await by('.hero').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    assert.equal(await by('[data-language-picker]').count(), 0);
    assert.equal(await by('[data-action=account-language]').count(), 1);
    const rail = by('#side [data-action=rail]');
    if ((await rail.getAttribute('aria-expanded')) === 'true') await rail.click();
    const display = by('#side [data-action=account-language]');
    assert.equal(await display.getAttribute('aria-label'), 'Язык интерфейса · Русский');
    await display.press('Enter');
    await wait('ru');
    assert.equal(await by('#modal-title').innerText(), 'Язык интерфейса');
    await page.keyboard.press('Escape');
    assert(await display.evaluate((el) => document.activeElement === el));
    await rail.click();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await by('#head .quick-actions summary').press('Enter');
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          [
            ...document.querySelectorAll(
              '#head .pagebar,.overview-toolbar .mode button,#head .quick-actions .btn',
            ),
          ].every((el) => el.scrollWidth <= el.clientWidth + 1),
      ),
      'overview actions fit at 200% text',
    );
    await page.keyboard.press('Escape');
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(origin + '/#deploy');
    const draft = by('#deploy-form [name=project]');
    await draft.fill('application-draft');
    await by('#deploy-form [name=source]').fill('example:one');
    const handle = await draft.elementHandle();
    const before = await by('#deploy-form').evaluate((f) => Array.from(new FormData(f)));
    const server = await by('.nodeSelect').inputValue();
    const url = page.url();
    await display.click();
    await wait('ru');
    await captureScreen(page, 'language-profile-ru');
    fail = true;
    await option('de').click();
    await action('retry-language').waitFor();
    assert.equal(account.language, 'ru');
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    assert.match(await by('.language-status:visible').innerText(), /сохранение/);
    fail = false;
    await action('retry-language').click();
    await wait('de');
    assert.equal(account.language, 'de');
    assert.equal(await display.locator('[lang=de]').innerText(), 'Deutsch');
    assert.match(await display.getAttribute('aria-label'), / · Deutsch$/);
    assert.match(await page.title(), /^Neues Projekt · panel-fixture · Arivo$/);
    assert.equal(await by('#head h1').innerText(), 'Neues Projekt');
    const projects = by('#side [data-action=go][data-id=projects]');
    assert.equal(await projects.locator('.navCaption').innerText(), 'Projekte');
    assert.equal(await projects.getAttribute('aria-label'), 'Projekte');
    assert.equal(await projects.getAttribute('data-rail'), 'Projekte');
    assert.deepEqual(calls, [{ language: 'de' }, { language: 'de' }]);
    await page.keyboard.press('Escape');
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await by('.mobilebar [data-action=menu]').click();
    await by('body.open').waitFor();
    assert(
      await by('#side .navitem').evaluateAll(
        (items) => items.length > 0 && items.every((el) => el.scrollWidth <= el.clientWidth + 1),
      ),
      'German navigation fits at 200% text',
    );
    await page.keyboard.press('Escape');
    await by('body.open').waitFor({ state: 'detached' });
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1440, height: 900 });
    assert.equal(page.url(), url);
    assert.equal(await by('.nodeSelect').inputValue(), server);
    assert.deepEqual(await by('#deploy-form').evaluate((f) => Array.from(new FormData(f))), before);
    assert(await handle.evaluate((input) => input.isConnected));
    assert.equal(api.commands('deploy').length, 0);
    assert.equal(api.commands('preview').length, 0);
    // Let a real sidebar save finish while a confirmation is open.
    const finishEnglish = await delayedChange('en');
    await by('dialog [data-action=sign-out][data-id=all]').click();
    const confirm = by('dialog [data-action=confirm]');
    const confirmHandle = await confirm.elementHandle();
    assert.equal(
      await by('dialog [data-action=dialog-language], dialog [data-language-picker]').count(),
      0,
    );
    await finishEnglish();
    await by('html[lang=en] dialog[open]').waitFor();
    assert(await confirmHandle.evaluate((b) => b.isConnected));
    assert.equal(await confirm.innerText(), 'End all sessions');
    assert.match(await by('dialog[open]').innerText(), /all members/);
    assert.equal(await by('dialog [data-action=close]').last().innerText(), 'Cancel');
    assert.equal(calls.length, 3);
    await page.keyboard.press('Escape');
    assert.equal(await draft.inputValue(), 'application-draft');
    const finishRussian = await delayedChange('ru');
    const previous = account;
    await by('dialog [data-action=sign-out][data-id=""]').click();
    await waitEntry('en');
    next = { owner: 'viewer', member: 'c369ea38-52c0-421c-b506-836be241cad7', language: 'de' };
    await signIn();
    await wait('de');
    assert.equal(await by('#side [data-action=account]').count(), 0);
    assert.doesNotMatch(await page.title(), /panel-fixture/);
    await finishRussian(true);
    assert.equal(previous.language, 'ru');
    assert.equal(await by('html').getAttribute('lang'), 'de');
    await page.setViewportSize({ width: 320, height: 680 });
    await captureScreen(page, 'language-no-servers-de');
    await option('ru').tap();
    await wait('ru');
    assert.equal(account.language, 'ru');
    assert.equal(calls.length, 5);
    assert.equal(api.commands('deploy').length, 0);
    await done(true);
    await page.reload();
    await wait('ru');
    assert.match(await by('#view').innerText(), /Нет доступных серверов/);
    // A cached tab is not a verified account on an offline sign-in screen.
    await done(true);
    await page.route(
      origin + '/api/v1/auth/status',
      (r) => r.fulfill({ status: 503, json: { error: 'Offline' } }),
      { times: 1 },
    );
    await page.reload();
    await action('retry-auth').waitFor();
    await selectEntry('de');
    assert.equal(calls.length, 5);
    assert.equal(account.language, 'ru');
    await action('retry-auth').click();
    await wait('ru');

    // Revoking the final assignment removes the old sidebar and server name.
    // Restoring access must replace the standalone picker with the usual menu.
    await page.setViewportSize({ width: 1440, height: 900 });
    const restoreAccess = async () => {
      nodes.push({ id: 'local', name: 'Atlas', local: true, online: false, control: true });
      await done(true);
      await page.reload();
      await display.waitFor();
      await by('#view:not([aria-busy]) [name=member-node]').waitFor();
      assert.equal(await by('[data-language-picker]').count(), 0);
      assert.match(await page.title(), /Atlas/);
    };
    await restoreAccess();
    nodes.pop();
    await by('#side [data-action=go][data-id=settings]').click();
    await wait('ru');
    assert.equal(await by('[data-language-picker=standalone]').count(), 1);
    assert.equal(await by('[data-action=account-language]').count(), 0);
    assert(await by('#side').isHidden());
    assert.equal(await by('main').evaluate((el) => el.getBoundingClientRect().left), 0);
    assert.doesNotMatch(await page.title(), /Atlas/);
    await restoreAccess();
    await page.clock.install();
    const statusPath = origin + '/api/v1/auth/status';
    const savePath = origin + '/api/v1/auth/language';
    const changes = [];
    let checks = 0;
    page.on('request', (request) => {
      if (request.url() === savePath) changes.push(request.postDataJSON().language);
      if (request.url() === statusPath) checks++;
    });
    for (const result of ['applied', 'lost', 'other-member', 'unknown']) {
      const applied = result === 'applied';
      const tag = applied ? 'de' : 'en';
      const finish = Promise.withResolvers();
      await page.route(
        savePath,
        async (route) => {
          if (applied) account.language = route.request().postDataJSON().language;
          await finish.promise;
          await route.fulfill({ json: { language: tag } });
        },
        { times: 1 },
      );
      if (result === 'unknown') {
        await page.route(
          statusPath,
          async (route) => {
            await finish.promise;
            await route.fulfill({ json: { session: account } });
          },
          { times: 1 },
        );
      } else if (result === 'other-member') {
        await page.route(
          statusPath,
          (route) =>
            route.fulfill({
              json: { session: { ...account, language: tag, member: 'someone-else' } },
            }),
          { times: 1 },
        );
      }
      try {
        await display.click();
        await Promise.all([page.waitForRequest(savePath), option(tag).click()]);
        await page.keyboard.press('Escape');
        await Promise.all([page.waitForRequest(statusPath), page.clock.fastForward(16000)]);
        if (result === 'unknown') await page.clock.fastForward(16000);
        await display.click();
        await wait('de');
        assert.equal(await action('retry-language').isVisible(), !applied);
        assert.equal(await option('en').getAttribute('aria-disabled'), 'false');
        await page.keyboard.press('Escape');
      } finally {
        finish.resolve();
      }
    }
    assert.deepEqual(changes, ['de', 'en', 'en', 'en']);
    assert.equal(checks, 4);
    await display.click();
    await action('retry-language').press('Enter');
    await wait('en');
    assert.equal(account.language, 'en');
    assert.deepEqual(changes, ['de', 'en', 'en', 'en', 'en']);
    assert.equal(checks, 4);
    console.log('ok  a lost language reply is checked once and only an explicit retry saves again');
    assert.deepEqual(error, []);
    api.check();
    await done();
    console.log(
      'ok  profile isolation, language retry, late save after logout, no servers, draft and confirmation preserved',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('profile_languages');
