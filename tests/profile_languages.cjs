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
  const select = async (tag) => {
    await option(tag).press('Enter');
    await wait(tag);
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
  await reply('panel/my-access', () => ({ role: 'viewer', assignments: [], nodes: [] }));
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
  try {
    await page.route(
      origin + '/api/v1/auth/status',
      (r) => r.fulfill({ json: { registered: false, activation: true, access_version: 8 } }),
      { times: 1 },
    );
    await page.goto(origin + '/');
    await wait('en');
    await page.route(
      /\/i18n\/[0-9a-f]+\/locales\/de\/panel\.json$/,
      (r) => r.fulfill({ status: 503, body: 'Unavailable' }),
      { times: 1 },
    );
    await option('de').click();
    await action('retry-language').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'en');
    assert.equal(calls.length, 0);
    await action('retry-language').click();
    await wait('de');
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
                '.fr-track,.fr-track li,.fr-track li span,#firstRunForm,h1,.language-options,.language-options button',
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
    await wait('en');
    const anonymous = by('[data-language-picker=login]');
    assert.equal(await option('de').getAttribute('aria-pressed'), 'false');
    assert.equal(await option('de').getAttribute('aria-disabled'), 'false');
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
      await select(tag);
      assert.equal(await by('[data-form=handoff] [name=code]').inputValue(), 'sample');
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      assert(await option(tag).evaluate((el) => el === document.activeElement));
      await captureScreen(page, 'language-login-' + w + '-' + tag);
    }
    await select('de');
    assert.equal(calls.length, 0);
    await page.setViewportSize({ width: 1440, height: 900 });
    await signIn();
    await by('.hero').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          [
            ...document.querySelectorAll(
              '#head .pagebar,#head .mode button,#head .starter-actions .btn',
            ),
          ].every((el) => el.scrollWidth <= el.clientWidth + 1),
      ),
      'overview actions fit at 200% text',
    );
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
    await action('account').click();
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
    // Keep an existing confirmation dialog and its original subject.
    await action('account').click();
    await by('dialog [data-action=sign-out][data-id=all]').click();
    const confirm = by('dialog [data-action=confirm]');
    const confirmHandle = await confirm.elementHandle();
    await action('dialog-language').click();
    await select('en');
    assert(await confirmHandle.evaluate((b) => b.isConnected));
    assert.equal(await confirm.innerText(), 'End all sessions');
    assert.match(await by('dialog[open]').innerText(), /all members/);
    assert.equal(await by('dialog [data-action=close]').last().innerText(), 'Cancel');
    assert.equal(calls.length, 3);
    await page.keyboard.press('Escape');
    assert.equal(await draft.inputValue(), 'application-draft');
    const held = {};
    delay = new Promise((resolve) => {
      held.release = resolve;
    });
    await action('account').click();
    const requesting = page.waitForRequest(origin + '/api/v1/auth/language');
    await option('ru').click();
    await requesting;
    await by('[data-language-picker] .language-options[aria-busy=true]').waitFor();
    assert.equal(await option('de').getAttribute('aria-disabled'), 'true');
    const previous = account;
    await by('dialog [data-action=sign-out][data-id=""]').click();
    await wait('en');
    next = { owner: 'viewer', member: 'c369ea38-52c0-421c-b506-836be241cad7', language: 'de' };
    await signIn();
    await wait('de');
    assert.equal(await by('#side [data-action=account]').count(), 0);
    assert.doesNotMatch(await page.title(), /panel-fixture/);
    const settled = page.waitForResponse(origin + '/api/v1/auth/language');
    delay = null;
    held.release();
    await settled;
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
