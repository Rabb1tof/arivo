// Real renderer and event handlers with deterministic account and failure responses.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

async function entrySaveFailure(browser, blocked) {
  const page = await browser.newPage();
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const saved = [];
  const by = (s) => page.locator(s);
  try {
    if (blocked) {
      await page.addInitScript(() => {
        for (const key of ['localStorage', 'sessionStorage'])
          Object.defineProperty(window, key, {
            get() {
              throw new DOMException('Unavailable', 'SecurityError');
            },
          });
      });
    } else {
      await page.addInitScript(() => {
        if (!localStorage.getItem('arivo-language')) {
          localStorage.setItem('arivo-language', '../unknown');
          sessionStorage.setItem('arivo-entry-language', 'unknown');
        }
      });
    }
    let profile = 'ru';
    await page.route(origin + '/api/v1/auth/status', (r) =>
      r.fulfill({
        json: { registered: true, handoff: true, session: { owner: 'qa', language: profile } },
      }),
    );
    await page.route(origin + '/api/v1/auth/language', (r) => {
      const body = r.request().postDataJSON();
      saved.push(body);
      if (saved.length === 1) return r.fulfill({ status: 400, json: { error: 'Unavailable' } });
      profile = body.language;
      return r.fulfill({ json: body });
    });
    await page.goto(origin + '/');
    await by('html[lang=en] [data-language-picker=login] select').selectOption('de');
    await by('html[lang=de] [data-language-picker=login] select:enabled').waitFor();
    assert.deepEqual(saved, []);
    if (!blocked) {
      await page.reload();
      await by('html[lang=de] [data-language-picker=login] select').waitFor();
    }
    await by('[data-form=handoff] [name=code]').fill('sample');
    await by('[data-form=handoff] [type=submit]').click();
    await by('html[lang=de] .hero').waitFor();
    await by('#side [data-action=account-language]').click();
    await by('dialog [data-action=retry-language]').waitFor();
    assert.match(await by('dialog [role=status]').innerText(), /Sie sind angemeldet/);
    assert.deepEqual(saved, [{ language: 'de' }]);
    assert.equal(profile, 'ru');
    await by('dialog [data-action=retry-language]').press('Enter');
    await by('dialog [data-action=retry-language]').waitFor({ state: 'hidden' });
    await by('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(profile, 'de');
    assert.deepEqual(saved, [{ language: 'de' }, { language: 'de' }]);
    await page.keyboard.press('Escape');
    if (!blocked) {
      await page.reload();
      await by('html[lang=de] .hero').waitFor();
      assert.equal(saved.length, 2);
      assert.equal(await page.evaluate(() => localStorage.getItem('arivo-language')), 'de');
    }
    api.check();
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}

async function newerSelectionWins(browser) {
  const context = await browser.newContext();
  const [panel, login] = await Promise.all([context.newPage(), context.newPage()]);
  const [panelApi, loginApi] = await Promise.all([fixture(panel), fixture(login)]);
  context.setDefaultTimeout(7500);
  const waitSave = Promise.withResolvers();
  const loadCatalog = Promise.withResolvers();
  let profile = 'ru';
  const changes = [];
  const savePath = origin + '/api/v1/auth/language';
  try {
    await panel.route(origin + '/api/v1/auth/status', (r) =>
      r.fulfill({
        json: { registered: true, handoff: true, session: { owner: 'qa', language: profile } },
      }),
    );
    await panel.route(savePath, async (r) => {
      const body = r.request().postDataJSON();
      changes.push(body.language);
      await waitSave.promise;
      profile = body.language;
      await r.fulfill({ json: body });
    });
    const catalog = /\/i18n\/[0-9a-f]+\/locales\/de\/panel\.json$/;
    await panel.route(catalog, async (r) => {
      await loadCatalog.promise;
      await r.fallback();
    });
    await panel.goto(origin + '/');
    await panel.locator('[data-form=handoff] [name=code]').fill('sample');
    await Promise.all([
      panel.waitForRequest(catalog),
      panel.locator('[data-language-picker=login] select').selectOption('de'),
    ]);
    const loading = panel.waitForRequest(savePath);
    await panel.locator('[data-form=handoff] [type=submit]').click();
    await panel.locator('[data-form=handoff]').waitFor({ state: 'detached' });
    loadCatalog.resolve();
    await loading;
    // A delayed preference write must not block opening the panel.
    await panel.locator('html[lang=de] .hero').waitFor();
    await login.goto(origin + '/');
    await login.locator('html[lang=de] [data-language-picker=login] select').selectOption('en');
    await panel.locator('html[lang=en] .hero').waitFor();
    await panel.locator('#side [data-action=account-language]').click();
    waitSave.resolve();
    await panel.locator('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(profile, 'de');
    assert.equal(await panel.locator('html').getAttribute('lang'), 'en');
    await panel.reload();
    await panel.locator('html[lang=en] .hero').waitFor();
    const fresh = await context.newPage();
    const freshApi = await fixture(fresh);
    await fresh.goto(origin + '/');
    await fresh.locator('html[lang=en] [data-language-picker=login] select').waitFor();
    assert.equal(await fresh.evaluate(() => localStorage.getItem('arivo-language')), 'en');
    assert.equal(await fresh.evaluate(() => sessionStorage.getItem('arivo-entry-language')), null);
    // Retrying a failed catalog load from a sibling tab must not become
    // a preference write for the authenticated viewer.
    const russian = /\/i18n\/[0-9a-f]+\/locales\/ru\/panel\.json$/;
    await panel.route(russian, (r) => r.fulfill({ status: 503 }), { times: 1 });
    await Promise.all([
      panel.waitForResponse(russian),
      login.locator('[data-language-picker=login] select').selectOption('ru'),
    ]);
    await panel.locator('#side [data-action=account-language]').click();
    await panel.locator('dialog [data-action=retry-language]').click();
    await panel.locator('html[lang=ru] dialog [aria-pressed=true][data-id=ru]').waitFor();
    assert.equal(profile, 'de');
    assert.deepEqual(changes, ['de']);
    // A profile write parked in transit can still commit after the sibling
    // switched back to the old profile language. The visible option must
    // remain explicitly savable, even though its label is already active.
    const late = Promise.withResolvers();
    await panel.route(
      savePath,
      async (r) => {
        await late.promise;
        await r.fallback();
      },
      { times: 1 },
    );
    const choice = (tag) =>
      panel.locator('dialog [data-action=choose-language][data-id=' + tag + ']');
    try {
      await Promise.all([panel.waitForRequest(savePath), choice('en').click()]);
      await login.locator('[data-language-picker=login] select').selectOption('de');
      await panel.locator('html[lang=de] dialog [aria-pressed=true][data-id=de]').waitFor();
    } finally {
      late.resolve();
    }
    await panel.locator('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(profile, 'en');
    assert.deepEqual(changes, ['de', 'en']);
    assert.equal(await panel.locator('html').getAttribute('lang'), 'de');
    await Promise.all([panel.waitForRequest(savePath), choice('de').click()]);
    await panel.locator('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(profile, 'de');
    assert.deepEqual(changes, ['de', 'en', 'de']);
    assert.deepEqual(loginApi.commands('auth/language'), []);
    assert.deepEqual(freshApi.commands('auth/language'), []);
    for (const api of [panelApi, loginApi, freshApi]) api.check();
  } finally {
    waitSave.resolve();
    loadCatalog.resolve();
    await context.close();
  }
}

module.exports = async function profileLanguages(browser) {
  await entrySaveFailure(browser, false);
  await entrySaveFailure(browser, true);
  await newerSelectionWins(browser);
  const context = await browser.newContext({
    locale: 'de-DE',
    viewport: { width: 1440, height: 910 },
    hasTouch: true,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const peer = await context.newPage();
  peer.setDefaultTimeout(7500);
  const peerApi = await fixture(peer);
  const peerEntry = peer.locator('[data-language-picker=login] select');
  const peerLanguage = async (tag) => {
    await peer
      .locator('html[lang=' + tag + '] [data-language-picker=login] select:enabled')
      .waitFor();
    assert.equal(await peerEntry.inputValue(), tag);
  };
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
  let next = { owner: 'owner', language: 'de' };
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
    await waitEntry('de');
    assert.equal(await entry.getAttribute('aria-label'), 'Sprache');
    assert.equal(
      await anonymous.locator('option[value=de]').evaluate((el) => el.selected && !el.disabled),
      true,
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
    await page.reload();
    await waitEntry('ru');
    assert.equal(calls.length, 0);
    await peer.goto(origin + '/');
    await peerLanguage('ru');
    const peerDraft = peer.locator('[data-form=handoff] [name=code]');
    await peerDraft.fill('other-tab-draft');
    await page.setViewportSize({ width: 1440, height: 900 });
    await signIn();
    await by('.hero').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    assert.deepEqual(calls, [{ language: 'ru' }]);
    assert.equal(account.language, 'ru');
    assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-entry-language')), null);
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
    await peerLanguage('ru');
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    assert.match(await by('.language-status:visible').innerText(), /сохранение/);
    fail = false;
    await action('retry-language').click();
    await wait('de');
    assert.equal(account.language, 'de');
    await peerLanguage('de');
    assert.equal(await peerDraft.inputValue(), 'other-tab-draft');
    assert.equal(await peer.evaluate(() => sessionStorage.getItem('arivo-session')), null);
    await peerEntry.selectOption('ru');
    await peerLanguage('ru');
    await wait('ru');
    assert.equal(account.language, 'de');
    assert.deepEqual(await by('#deploy-form').evaluate((f) => Array.from(new FormData(f))), before);
    await peerEntry.selectOption('de');
    await peerLanguage('de');
    await wait('de');
    assert.equal(await peer.evaluate(() => sessionStorage.getItem('arivo-entry-language')), 'de');
    assert.equal(await peerDraft.inputValue(), 'other-tab-draft');
    assert.deepEqual(peerApi.commands('auth/language'), []);
    assert.equal(await display.locator('[lang=de]').innerText(), 'Deutsch');
    assert.match(await display.getAttribute('aria-label'), / · Deutsch$/);
    assert.match(await page.title(), /^Neues Projekt · panel-fixture · Arivo$/);
    assert.equal(await by('#head h1').innerText(), 'Neues Projekt');
    const projects = by('#side [data-action=go][data-id=projects]');
    assert.equal(await projects.locator('.navCaption').innerText(), 'Projekte');
    assert.equal(await projects.getAttribute('aria-label'), 'Projekte');
    assert.equal(await projects.getAttribute('data-rail'), 'Projekte');
    assert.deepEqual(calls, [{ language: 'ru' }, { language: 'de' }, { language: 'de' }]);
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
    await peerLanguage('en');
    assert.equal(await peer.evaluate(() => sessionStorage.getItem('arivo-entry-language')), null);
    await peer.reload();
    await peerLanguage('en');
    assert.equal(await peer.evaluate(() => localStorage.getItem('arivo-language')), 'en');
    peerApi.check();
    await peer.close();
    assert(await confirmHandle.evaluate((b) => b.isConnected));
    assert.equal(await confirm.innerText(), 'End all sessions');
    assert.match(await by('dialog[open]').innerText(), /all members/);
    assert.equal(await by('dialog [data-action=close]').last().innerText(), 'Cancel');
    assert.equal(calls.length, 4);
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
    assert.equal(calls.length, 6);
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
    assert.equal(calls.length, 6);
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
    await context.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('profile_languages');
