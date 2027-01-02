// Run with an isolated Chromium installation. This fixture has no privileged socket.
const { spawn } = require('node:child_process');
const { randomBytes } = require('node:crypto');
const { createInterface } = require('node:readline');
const { once } = require('node:events');
const assert = require('node:assert/strict');
const path = require('node:path');
const assertNoOverflow = async (page) =>
  assert.ok(
    await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
    'horizontal overflow at ' + page.viewportSize().width,
  );

const { totp } = require('./otp.cjs');
const { captureScreen } = require('./ui_runner.cjs');
async function run(browser) {
  const win = process.platform === 'win32';
  const binary = process.argv[2] || 'target/debug/arivo';
  const child = spawn(
    win ? 'wsl.exe' : 'python3',
    [...(win ? ['-d', 'Ubuntu', '--exec', 'python3'] : []), 'tests/ui_fixture.py', binary],
    { stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true },
  );
  try {
    const consoleErrors = [];
    const data = await new Promise((resolve, reject) => {
      const stream = createInterface({ input: child.stdout });
      stream.once('line', (line) => resolve(JSON.parse(line)));
      child.once('exit', () => reject(Error('UI fixture not available')));
    });
    const context = await browser.newContext({
      viewport: { width: 1440, height: 940 },
      locale: 'ru-RU',
    });
    const page = await context.newPage();
    const saveCoverage = await require('./ui_coverage.cjs').startCoverage(page, 'browser');
    const by = (s) => page.locator(s);
    page.setDefaultTimeout(7500);
    page.on('pageerror', (err) => consoleErrors.push(err.message));
    let checkingInvalidCode = false;
    let expectedPackageError = '';
    const expectMissingIndex = () => {
      expectedPackageError = 'package-install-plan';
    };
    page.on('console', (msg) => {
      if (
        expectedPackageError &&
        msg.location().url.endsWith('/nodes/local/' + expectedPackageError) &&
        /Failed to load resource.*400/.test(msg.text())
      ) {
        expectedPackageError = '';
        return;
      }
      if (
        checkingInvalidCode &&
        msg.location().url.endsWith('/api/v1/auth/begin') &&
        /Failed to load resource.*400/.test(msg.text())
      )
        return;
      if (msg.type() === 'error') consoleErrors.push(msg.text().slice(0, 200));
    });
    const shot = (name) => captureScreen(page, name);
    const nav = async (k) => {
      await require('./navigate.cjs')(page, k);
      await page.waitForFunction(() => !document.querySelector('#view[aria-busy]'));
      assert.equal(await by('.page-error').count(), 0, 'page load failed: ' + k);
    };
    // WSL localhost forwarding can lag behind a successful in-guest health check.
    const maxAttempts = win ? 12 : 3;
    for (let n = 0; n < maxAttempts; n++) {
      try {
        await page.goto(data.url, { waitUntil: 'domcontentloaded' });
        break;
      } catch (e) {
        if (n === maxAttempts - 1 || !String(e).includes('ERR_CONNECTION_REFUSED')) throw e;
        await new Promise((r) => setTimeout(r, 500));
      }
    }
    await by('[name=code]').waitFor();
    const entryLanguage = async (tag) => {
      const select = by('[data-language-picker=login] select');
      await select.selectOption(tag);
      await by('html[lang=' + tag + '] [data-language-picker=login] select:enabled').waitFor();
      assert.equal(await select.inputValue(), tag);
    };
    const chooseLanguage = async (tag) => {
      const option = by(
        '[data-language-picker]:visible [data-action=choose-language][data-id="' + tag + '"]',
      );
      await option.press('Enter');
      await by('html[lang="' + tag + '"]').waitFor({ state: 'attached' });
      await by('[data-language-picker]:visible .language-options[aria-busy=false]').waitFor();
      assert.equal(await option.getAttribute('aria-pressed'), 'true');
    };
    assert.equal(await by('html').getAttribute('lang'), 'en');
    await by('h1').filter({ hasText: 'Create owner account' }).waitFor();
    await shot('activation-en');
    await entryLanguage('ru');
    await shot('activation');
    await by('[data-form=begin] [name=name]').fill('owner');
    await by('[name=code]').fill('expired-fixture');
    checkingInvalidCode = true;
    await by('[data-form=begin] button[type=submit]').click();
    await by('[data-form=begin] [role=alert]')
      .filter({ hasText: 'sudo arivo setup-code' })
      .waitFor();
    assert.equal(await by('[data-form=begin] [name=name]').inputValue(), 'owner');
    const invalid = by('[data-form=begin] [role=alert]');
    assert.match(await invalid.innerText(), /Код неверен/);
    await entryLanguage('de');
    assert.match(await invalid.innerText(), /ungültig.*sudo arivo setup-code/);
    await entryLanguage('en');
    assert.match(await invalid.innerText(), /invalid.*sudo arivo setup-code/);
    assert.equal(await by('[data-form=begin] [name=code]').inputValue(), 'expired-fixture');
    checkingInvalidCode = false;
    console.log('ok  browser_replaced_setup_code_explains_how_to_get_a_new_code');
    await by('[name=code]').fill(data.code);
    await entryLanguage('de');
    assert((await by('[name=code]').inputValue()) === data.code);
    await by('h1').filter({ hasText: 'Inhaberkonto' }).waitFor();
    await entryLanguage('ru');
    await by('[data-form=begin] button[type=submit]').click();
    await by('[data-action=enroll-mode][data-id=totp]').waitFor();
    await shot('sign-in-methods');
    await by('[data-action=enroll-mode][data-id=totp]').click();
    const secret = await by('details.enroll code').textContent();
    const password = randomBytes(18).toString('hex');
    await by('[data-form=activate] input[name=password]').fill(password);
    await by('[data-form=activate] input[name=otp]').fill(totp(secret));
    await by('[data-form=activate] button[type=submit]').click();
    await by('.hero').waitFor();
    await by('svg.spark path').first().waitFor({ state: 'attached' });
    assert.equal(await by('.metric').count(), 4);
    const otpStep = Math.floor(Date.now() / 30000);
    // The setup selection is saved only after successful activation.
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await by('#side [data-action=account-language]').click();
    await by('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(await by('dialog [data-action=retry-language]').isVisible(), false);
    await chooseLanguage('de');
    await shot('profile-language-de');
    await chooseLanguage('ru');
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    console.log('ok  setup language persists and owner profile saves on the live API');
    await page.setViewportSize({ width: 2560, height: 1280 });
    for (const expanded of [true, false]) {
      const rail = by('#side [data-action=rail]');
      assert.equal(await rail.getAttribute('aria-expanded'), String(expanded));
      const layout = await page.evaluate(() => {
        const side = document.querySelector('#side').getBoundingClientRect();
        const toggle = document.querySelector('#side [data-action=rail]').getBoundingClientRect();
        const hero = document.querySelector('.hero').getBoundingClientRect();
        return [
          hero.left - side.right,
          document.documentElement.clientWidth - hero.right,
          toggle.left >= side.left && toggle.right <= side.right,
          document.querySelector('#side').scrollWidth <=
            document.querySelector('#side').clientWidth + 1,
        ];
      });
      assert.ok(
        Math.abs(layout[0] - layout[1]) < 2 && layout[1] <= 60 && layout[2] && layout[3],
        'sidebar or dashboard width ' + JSON.stringify(layout),
      );
      await assertNoOverflow(page);
      if (!expanded) await shot('wide');
      await rail.click();
    }
    await page.setViewportSize({ width: 1440, height: 940 });
    console.log('ok  browser_wide_view_fills_2560_with_both_rail_states');
    await saveCoverage(true);
    await page.reload();
    await by('.hero').waitFor();
    assert.equal(await by('[data-form=login]').count(), 0);
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    const fresh = await page.context().newPage();
    await fresh.goto(data.url);
    await fresh.locator('[data-form=login]').waitFor();
    assert.equal(await fresh.locator('html').getAttribute('lang'), 'ru');
    assert.equal(await fresh.locator('[data-language-picker=login] select').inputValue(), 'ru');
    await fresh.close();
    assert.ok(
      await page.evaluate(
        () =>
          !localStorage.getItem('arivo-session') &&
          !!sessionStorage.getItem('arivo-session') &&
          !document.cookie.includes('arivo_'),
      ),
    );
    console.log('ok  browser_f5_preserves_tab_and_independent_tab_still_requires_login');
    const adjacent = new URL(data.url);
    adjacent.port = adjacent.port === '18080' ? '18081' : '18080';
    adjacent.pathname = '/api/v1/nodes/local/overview';
    const tabCookies = (await context.cookies()).filter((cookie) =>
      cookie.name.startsWith('arivo_'),
    );
    assert.ok(tabCookies.length > 0 && tabCookies.every((c) => c.httpOnly));
    assert.ok(
      !(await context.cookies(adjacent.href)).some((c) => c.name.startsWith('arivo_')),
      'A direct application on an adjacent port must not receive the panel cookie at an ordinary API path',
    );
    console.log('ok  ordinary_api_path_on_sibling_port_does_not_receive_a_panel_cookie');
    await shot('overview');
    await assertNoOverflow(page);
    await by('[data-plot=net]').hover();
    const tip = await by('#arivoSample').innerText();
    assert.ok(tip.includes('Входящий') && tip.includes('Исходящий'));
    console.log('ok  browser_activation_graphs_and_network_tooltip');
    for (const [sensor, label] of [
      ['cpu', 'Процессор'],
      ['ram', 'Память'],
      ['disk', 'Диск'],
    ]) {
      await by('svg[data-plot=' + sensor + ']').hover();
      await by('#arivoSample').filter({ hasText: label }).waitFor();
    }
    const net = by('[data-action=inspect][data-id=net]');
    await net.locator('svg[data-plot=net]').click();
    await by('[data-action=range][data-id="86400"]').click();
    await by('[data-action=range][data-id="86400"][aria-pressed=true]').waitFor();
    const chart = by('svg[data-detail=net][tabindex="0"]');
    await chart.focus();
    await page.keyboard.press('End');
    await by('#arivoSample').waitFor();
    assert.match(await by('#arivoSample').innerText(), /Исходящий/);
    await page.keyboard.press('ArrowLeft');
    assert.equal(await chart.getAttribute('aria-describedby'), 'arivoSample');
    await page.keyboard.press('Escape');
    await by('#arivoSample').waitFor({ state: 'hidden' });
    await by('[data-action=range][data-id="3600"]').click();
    await by('[data-action=range][data-id="3600"][aria-pressed=true]').waitFor();
    await by('[data-action=inspect][data-id=cpu]').click();
    const cpuChart = by('#detail svg[data-detail=cpu][tabindex="0"]');
    await cpuChart.press('End');
    const [measurement] = await Promise.all([
      page.waitForResponse((r) => r.url().endsWith('/nodes/local/cpu-interval')),
      cpuChart.press('Enter'),
    ]);
    assert(measurement.ok());
    assert.deepEqual((await measurement.json()).items, []);
    await by('#cpu-window')
      .getByText(/Нет сопоставимой истории/)
      .waitFor();
    assert.match(await by('#cpu-window').innerText(), /сервера · замер/);
    await by('#cpu-detail [data-id=usage]').click();
    await by('#overhead').getByText('Процесс панели · доля одного ядра').waitFor();
    await by('#overhead summary').click();
    await by('#overhead details')
      .getByText(/CPU·с \/ /)
      .waitFor();
    console.log('ok  browser_new_owner_pins_cpu_interval_without_service_history');
    await nav('overview');
    await by('.hero').waitFor();
    console.log('ok  browser_change_history_window_and_use_chart_by_keyboard');
    await by('[data-action=choose-image]').click();
    await by('[data-action=picture][data-id="5"]').click();
    await by('#scene.selectedArt').waitFor();
    const beforeWide = page.viewportSize();
    await page.setViewportSize({ width: 2560, height: 1440 });
    for (const width of [2560, 390, 1920]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 1440 });
      const art = await by('img#scene.selectedArt').evaluate((img) => ({
        natural: img.naturalWidth,
        displayed: img.clientWidth,
        card: img.parentElement.clientWidth,
        align: Math.abs(
          img.getBoundingClientRect().right - img.parentElement.getBoundingClientRect().right,
        ),
        fit: getComputedStyle(img).objectFit,
      }));
      assert.equal(art.fit, 'cover');
      assert.ok(
        art.displayed > 0 && art.displayed === Math.min(art.natural, art.card),
        JSON.stringify({ width, art }),
      );
      assert.ok(art.align < 2);
    }
    await page.setViewportSize(beforeWide);
    console.log('ok  browser_native_landscape_size_after_resize');
    await by('[data-action=rail]').click();
    await by('[data-action=mode][data-id=compact]').click();
    await by('.summary').waitFor();
    await by('[data-action=mode][data-id=panorama]').click();
    await by('.hero').waitFor();
    await by('.security-strip').waitFor();
    await nav('journal');
    await by('#view').filter({ hasText: 'Системный журнал доступен после установки' }).waitFor();
    await nav('services');
    await by('#service-rows').waitFor();
    await shot('services');
    await nav('projects');
    await by('[data-action=go][data-id=templates]').click();
    await by('#recipe-count').filter({ hasText: '24 из 24' }).waitFor();
    assert.equal(await by('.recipe-card').count(), 24);
    await shot('templates');
    const templateViewport = page.viewportSize();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await assertNoOverflow(page);
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize(templateViewport);
    await by('#recipe-catalog [name=category]').selectOption({ label: 'VPN и прокси' });
    assert.equal(await by('.recipe-card').count(), 7);
    await by('#recipe-catalog [name=query]').fill('прокси тг');
    assert.equal(await by('.recipe-card').count(), 1);
    assert.equal(await by('.recipe-card').getAttribute('data-id'), 'telemt');
    const category = by('#recipe-catalog [name=category]');
    const catalogQuery = by('#recipe-catalog [name=query]');
    const chooseForDraft = require('./draft_language.cjs');
    let recipeReads = 0;
    const watchRecipe = (request) => {
      if (/\/(?:templates|catalog-(?:check|apply)|deploy|preview)$/.test(request.url()))
        recipeReads++;
    };
    page.on('request', watchRecipe);
    const currentCard = await by('.recipe-card').elementHandle();
    for (const [tag, caption, description] of [
      ['de', 'VPN und Proxys', 'Persönlicher MTProxy'],
      ['en', 'VPN and proxies', 'Personal MTProxy'],
      ['ru', 'VPN и прокси', 'Персональный MTProxy'],
    ]) {
      await chooseForDraft(page, tag);
      assert.equal(await category.inputValue(), 'recipe.group_vpn');
      assert.equal(await category.locator('option:checked').innerText(), caption);
      assert.equal(await catalogQuery.inputValue(), 'прокси тг');
      assert(await currentCard.evaluate((el) => el.isConnected && el.dataset.id === 'telemt'));
      assert((await by('.recipe-copy').innerText()).includes(description));
      assert.equal(recipeReads, 0);
    }
    await chooseForDraft(page, 'de');
    await catalogQuery.fill('persönlicher MTProxy');
    assert.equal(await by('.recipe-card').getAttribute('data-id'), 'telemt');
    await catalogQuery.fill('');
    await category.selectOption('');
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await assertNoOverflow(page);
    assert(
      await by('.recipe-card').evaluateAll(
        (cards) =>
          cards.length === 24 && cards.every((card) => card.scrollWidth <= card.clientWidth + 1),
      ),
    );
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize(templateViewport);
    await category.selectOption('recipe.group_vpn');
    await catalogQuery.fill('впн тг');
    assert.equal(await by('.recipe-card').getAttribute('data-id'), 'telemt');
    await chooseForDraft(page, 'ru');
    assert.equal(recipeReads, 0);
    page.off('request', watchRecipe);
    await by('#recipe-catalog [name=query]').fill('amnezia');
    assert.equal(await by('.recipe-card').count(), 1);
    await by('.recipe-card').click();
    await by('.recipe-setup').filter({ hasText: 'AWG Easy' }).waitFor();
    assert.equal(await by('[name=clientPort]').inputValue(), '51822');
    assert.equal(await by('[name=publicClient]').isChecked(), false);
    const vpnPassword = by('[name="recipe.ADMIN_PASSWORD"]');
    assert.equal(await vpnPassword.getAttribute('type'), 'password');
    const generated = await vpnPassword.inputValue();
    assert(/^[0-9a-f]{64}$/.test(generated));
    page.on('request', watchRecipe);
    for (const [tag, caption] of [
      ['de', 'Externes Panel'],
      ['en', 'Third-party panel'],
      ['ru', 'Сторонняя панель'],
    ]) {
      await chooseForDraft(page, tag);
      assert((await by('.recipe-setup').innerText()).includes(caption));
      assert.equal(await by('[name=clientPort]').inputValue(), '51822');
      assert(!(await by('[name=publicClient]').isChecked()));
      assert(
        await vpnPassword.evaluate((el, v) => el.value === v && el.type === 'password', generated),
      );
      assert.equal(recipeReads, 0);
    }
    page.off('request', watchRecipe);
    await by('[data-action=editor-mode][data-id=pro]').click();
    assert((await vpnPassword.inputValue()) === generated);
    await by('[data-action=editor-mode][data-id=simple]').click();
    await page.setViewportSize({ width: 360, height: 800 });
    await assertNoOverflow(page);
    await shot('amnezia-mobile');
    await by('[data-action=go][data-id=templates]').click();
    await by('#recipe-count').waitFor();
    await assertNoOverflow(page);
    await by('.recipe-card[data-id=outline]').click();
    await by('[name=managerPort]').waitFor();
    assert.equal(await by('[name=managerPort]').inputValue(), '19091');
    await page.setViewportSize({ width: 1440, height: 940 });
    await nav('projects');
    console.log('ok  embedded_catalog_search_network_ports_mobile_and_fresh_credentials');
    await by('[data-id=deploy]').first().click();
    await by('#deploy-form[data-mode=simple]').waitFor();
    assert.equal(await by('[name=memory]').isVisible(), false);
    assert.equal(await by('[name=instance]').inputValue(), 'prod');
    await by('[data-action=source-kind][data-id=systemd]').click();
    await by('[name=project]').fill('test');
    await by('[name=source]').fill('worker');
    await shot('simple-project');
    await by('[data-action=editor-mode][data-id=pro]').click();
    await by('[name=memory]').fill('128');
    await by('[data-action=editor-mode][data-id=simple]').click();
    assert.equal(await by('[name=source]').inputValue(), 'worker');
    await by('[data-action=editor-mode][data-id=pro]').click();
    assert.equal(await by('[name=memory]').inputValue(), '128');
    console.log('ok  browser_simple_and_pro_editor_preserve_draft');
    assert.equal(await by('[name=build]').isVisible(), true);
    await by('[data-action=source-kind][data-id=compose]').click();
    assert.equal(await by('[name=service]').isVisible(), true);
    await by('[name=project]').fill('test');
    await by('.contextHelp').first().click();
    await page.keyboard.press('Escape');
    assert.equal(await by('[name=project]').inputValue(), 'test');
    await shot('deployment');
    console.log('ok  browser_switch_launch_method_and_keep_draft');
    for (const [pageName, element] of [
      ['nodes', '[data-action=invite]'],
      ['domains', '[data-action=add-domains]'],
      ['cleanup', '[data-action=preview-clean]'],
      ['traffic', '#view .card'],
      ['security', '#security-list'],
      ['alerts', '[data-form=rules]'],
      ['integrations', '.connectorgrid'],
    ]) {
      await nav(pageName);
      await by(element).first().waitFor();
      await assertNoOverflow(page);
      if (['nodes', 'alerts', 'integrations', 'cleanup'].includes(pageName)) await shot(pageName);
    }
    await nav('security');
    await by('#security-list').filter({ hasText: '127.0.0.1' }).waitFor();
    await by('#event-query').fill('owner');
    await by('#security-list .audit-meta').filter({ hasText: 'owner' }).first().waitFor();
    await shot('security');
    await by('#event-query').fill('вХод ВЛАДЕЛьцА');
    await by('#security-list .audit-row').filter({ hasText: 'Вход владельца' }).first().waitFor();
    await by('#event-query').fill('owner');
    const loginEvent = by('#security-list .audit-row')
      .filter({
        has: by('.audit-raw').filter({ hasText: 'Owner signed in · owner' }),
      })
      .first();
    await loginEvent.waitFor();
    await by('#side [data-action=account-language]').click();
    for (const [tag, caption, method] of [
      ['de', 'Eigentümer angemeldet', 'Passwort und 2FA'],
      ['en', 'Owner signed in', 'Password and 2FA'],
      ['ru', 'Вход владельца', 'Пароль и 2FA'],
    ]) {
      await chooseLanguage(tag);
      assert((await loginEvent.locator('b').first().textContent()).includes(caption));
      assert((await loginEvent.locator('.audit-meta').textContent()).includes(method));
      assert(
        (await loginEvent.locator('.audit-raw').textContent()).includes('Owner signed in · owner'),
      );
      assert.equal(await by('#event-query').inputValue(), 'owner');
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await nav('nodes');
    await by('[data-action=invite]').click();
    await by('dialog [name=name]').fill('extra-node');
    await by('dialog [name=address]').fill(data.agent);
    await by('dialog [name=local]').check();
    assert.equal(await by('dialog [name=control]').isChecked(), false);
    assert.equal(await by('dialog [name=updates]').isVisible(), false);
    await by('dialog [name=control]').check();
    await by('dialog [name=updates]').check();
    const invitations = [];
    const watchInvite = (request) => {
      if (request.url().endsWith('/panel/invite')) invitations.push(request.method());
    };
    page.on('request', watchInvite);
    await require('./dialog_language.cjs')(page, 'de');
    assert.equal(await by('[data-form=invite] [name=address]').inputValue(), data.agent);
    assert.equal(await by('[data-form=invite] [name=name]').inputValue(), 'extra-node');
    assert.ok(await by('[data-form=invite] [name=local]').isChecked());
    assert.ok(await by('[data-form=invite] [name=control]').isChecked());
    assert.ok(await by('[data-form=invite] [name=updates]').isChecked());
    assert.equal(invitations.length, 0);
    await by('[data-form=invite]').filter({ hasText: 'Serververwaltung erlauben' }).waitFor();
    await require('./dialog_language.cjs')(page, 'ru');
    await by('dialog [name=control]').uncheck();
    await by('dialog button[type=submit]').click();
    await by('#invitation').waitFor();
    assert.ok((await by('#invitation').inputValue()).trim().length > 64);
    assert.match(await by('dialog').innerText(), /Проверьте локальный туннель/);
    assert.ok((await by('dialog').innerText()).includes('TCP ' + data.agent.split(':').at(-1)));
    assert.equal(await by('#invite-ufw').count(), 0);
    assert.ok(!(await by('dialog pre').innerText()).includes('--updates'));
    assert.ok(!(await by('dialog pre').innerText()).includes('--control'));
    assert.ok(!(await by('dialog pre').innerText()).includes('curl'));
    assert.match(await by('dialog').innerText(), /Установите агент/);
    const originalInvite = await by('#invitation').inputValue();
    const originalCommand = await by('#agent-install-command').textContent();
    for (const language of ['en', 'de', 'ru']) {
      await require('./dialog_language.cjs')(page, language);
      assert.ok((await by('#invitation').inputValue()) === originalInvite);
      assert.ok((await by('#agent-install-command').textContent()) === originalCommand);
      assert.ok((await by('dialog').innerText()).includes('TCP ' + data.agent.split(':').at(-1)));
      assert.equal(await by('#invite-ufw').count(), 0);
    }
    assert.deepEqual(invitations, ['POST']);
    page.off('request', watchInvite);
    await page.keyboard.press('Escape');
    await by('#agent-connection summary').click();
    await by('[data-action=stop-fleet]').click();
    await by('dialog').filter({ hasText: 'приглашения' }).waitFor();
    await by('dialog [data-action=confirm]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    console.log('ok  browser_invite_defaults_to_observation_and_explicitly_closes_listener');
    await nav('domains');
    await by('[data-action=add-domains]').click();
    const names = Array.from(
      { length: 100 },
      (_, i) => 'host-' + String(i).padStart(3, '0') + '.arivo.test',
    );
    await by('dialog [name=names]').fill(names.join('\n'));
    await by('dialog [type=submit]').click();
    await by('[data-action=domain-tab][data-id=free]').filter({ hasText: '100' }).waitFor();
    await by('[data-action=domain-tab][data-id=zones]').click();
    await by('[name=zone]').fill('Demo.Test\nsecond.test');
    await by('[data-form=zone] button[type=submit]').click();
    await by('#toast').filter({ hasText: 'Зоны сохранены' }).waitFor();
    await by('[data-action=default-zone][data-id="second.test"]').click();
    await by('.zone-entry').first().filter({ hasText: 'second.test' }).waitFor();
    await shot('domain-zones');
    await by('[data-action=new-subdomain][data-id="demo.test"]').click();
    assert.equal(await by('dialog [name=zone]').inputValue(), 'demo.test');
    await by('dialog [name=prefix]').fill('site');
    await by('dialog [name=zone]').selectOption('second.test');
    await by('.hostname-preview').filter({ hasText: 'site.second.test' }).waitFor();
    await by('dialog [type=submit]').click();
    await by('[data-action=domain-tab][data-id=free]').filter({ hasText: '103' }).waitFor();
    await by('#domain-query').fill('site.second.test');
    assert.equal(await by('.domain-entry').count(), 1);
    await by('#domain-query').fill('');
    await shot('domain-list');
    await page.setViewportSize({ width: 390, height: 844 });
    await assertNoOverflow(page);
    await shot('domain-list-mobile');
    await page.setViewportSize({ width: 1440, height: 940 });
    await nav('projects');
    await by('[data-action=go][data-id=deploy]').click();
    await by('#deploy-form [name=project]').fill('example');
    await by('#deploy-form [name=zone]').selectOption('demo.test');
    await by('[data-action=use-host]').filter({ hasText: 'example.demo.test' }).click();
    assert.equal(await by('#deploy-form [name=domains]').inputValue(), 'example.demo.test');
    await by('#deploy-form [name=savedHost]').selectOption('host-075.arivo.test');
    assert.equal(await by('#deploy-form [name=domains]').inputValue(), 'host-075.arivo.test');
    console.log('ok  browser_address_book_without_any_project_and_multiple_zones_in_deployment');
    await nav('settings');
    await by('.section-links [data-id=addresses]').click();
    await by('[data-action=domain-zones]').click();
    await by('.zone-entry').first().filter({ hasText: 'second.test' }).waitFor();
    await nav('settings');
    await by('[data-action=go][data-id=usage]').click();
    await by('#overhead').waitFor();
    await nav('overview');
    await by('[data-action=go][data-id=events]').first().click();
    await by('#view').filter({ hasText: 'Журнал событий' }).waitFor();
    await nav('deliveries');
    await by('#view').filter({ hasText: 'Последние отправки' }).waitFor();
    await by('[data-action=go][data-id=integrations]').first().click();
    await by('.connectorgrid').waitFor();
    console.log('ok  browser_default_domain_events_usage_and_delivery_history');
    await require('./team_browser.cjs')({ page, browser, nav, shot, assertNoOverflow });
    await saveCoverage(true, 'controlled');
    await require('./delegation_browser.cjs')({ page, browser, nav, shot, assertNoOverflow });
    await saveCoverage(true, 'live');
    await by('[data-action=channel][data-id=telegram]').click();
    await by('dialog [name=secret]').waitFor();
    assert.equal(await by('dialog [name=delete_commands]').isChecked(), true);
    assert.equal(await by('dialog [name=charts]').isChecked(), false);
    await by('dialog [name=charts]').check();
    await shot('telegram-options');
    await page.keyboard.press('Escape');
    await by('[data-action=channel][data-id=webhook]').click();
    const endpoint = 'https://receiver.invalid/fixture-' + randomBytes(8).toString('hex');
    const messageLanguage = by('dialog [name=message_language]');
    assert.equal(await messageLanguage.inputValue(), 'en');
    await by('dialog [data-message-preview] [lang=en]')
      .filter({ hasText: 'Arivo · Connection test' })
      .waitFor();
    await by('dialog [name=secret]').fill(endpoint);
    await by('dialog button[type=submit]').click();
    await by('[data-action=test-channel][data-id=webhook]').waitFor();
    await by('[data-action=channel][data-id=webhook]').click();
    assert.equal(await by('dialog [name=secret]').inputValue(), '');
    assert.ok(!(await page.content()).includes(endpoint));
    assert.equal(await messageLanguage.inputValue(), 'en');
    await messageLanguage.selectOption('de');
    await by('dialog [data-message-preview] [lang=de]')
      .filter({ hasText: 'Verbindungstest' })
      .waitFor();
    await by('dialog button[type=submit]').click();
    await by('[data-message-language=webhook] [lang=de]').waitFor();
    await by('[data-action=channel][data-id=webhook]').click();
    assert.equal(await messageLanguage.inputValue(), 'de');
    assert.equal(await by('dialog [name=secret]').inputValue(), '');
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await page.keyboard.press('Escape');
    await by('[data-action=test-channel][data-id=webhook]').click();
    await by('dialog [data-message-preview] [lang=de]')
      .filter({ hasText: 'Verbindungstest' })
      .waitFor();
    assert.ok(!(await page.content()).includes(endpoint));
    await page.keyboard.press('Escape');
    await nav('deliveries');
    assert.equal(await by('.deliveryrow').count(), 0);
    console.log('ok  browser_preview_and_change_webhook_language_without_delivering');
    await nav('alerts');
    assert.equal(await by('[name=daily]').isDisabled(), true);
    await by('[name=summary-webhook]').check();
    await by('[name=daily]').check();
    assert.equal(await by('[name=at]').isDisabled(), false);
    await by('[name=summary-webhook]').uncheck();
    assert.equal(await by('[name=daily]').isDisabled(), true);
    assert.equal(await by('[name=daily]').isChecked(), false);
    await by('[name=summary-webhook]').check();
    await by('[name=daily]').uncheck();
    await by('[name=minutes]').fill('8');
    await by('[name=traffic_gb]').fill('75');
    await by('[data-form=rules] button[type=submit]').click();
    await by('#toast').filter({ hasText: 'Правила сохранены' }).waitFor();
    await nav('traffic');
    await by('#view').filter({ hasText: 'из 75 ГБ' }).waitFor();
    await nav('alerts');
    assert.equal(await by('[name=summary-webhook]').isChecked(), true);
    assert.equal(await by('[name=minutes]').inputValue(), '8');
    await nav('integrations');
    await by('[data-action=channel][data-id=webhook]').click();
    await by('dialog [data-action=disconnect]').click();
    await by('dialog [data-action=confirm]').click();
    await by('[data-action=test-channel][data-id=webhook]').waitFor({ state: 'detached' });
    await nav('alerts');
    await by('[data-form=rules]').waitFor();
    assert.equal(await by('[name=summary-webhook]').count(), 0);
    assert.equal(await by('[name=daily]').isDisabled(), true);
    assert.equal(await by('[name=at]').isDisabled(), true);
    console.log('ok  browser_summary_requires_connected_recipient');
    console.log('ok  browser_alert_routing_traffic_limit_and_redacted_channel_lifecycle');
    await nav('settings');
    await by('.section-links [data-id=metric-settings]').click();
    await by('[data-action=storage][data-id="5"]').click();
    await by('[data-action=storage][data-id="5"][aria-pressed=true]').waitFor();
    await nav('updates');
    await by('[data-action=arivo-versions]').click();
    await by('[data-action=check-release]').waitFor();
    await shot('updates');
    const versions = by('.release-history [data-release-version]');
    const allVersions = await versions.evaluateAll((rows) =>
      rows.map((el) => el.dataset.releaseVersion),
    );
    assert.ok(allVersions.length >= 37);
    assert.deepEqual(allVersions.slice(0, 3), ['0.20.0-rc.3', '0.20.0-rc.2', '0.20.0-rc.1']);
    assert.equal(allVersions.at(-1), '0.1.0');
    await by('.release-history details>summary').click();
    const logs = by('.release-history .release-changes');
    const latest = by('.release-history [data-release-version="0.20.0-rc.3"]');
    const rc2 = by('.release-history [data-release-version="0.20.0-rc.2"]');
    const rc1 = by('.release-history [data-release-version="0.20.0-rc.1"]');
    const previous = by('.release-history [data-release-version="0.19.0-rc.1"]');
    const prior = by('.release-history [data-release-version="0.18.1-rc.2"]');
    const first = by('.release-history [data-release-version="0.1.0"]');
    const unique = new Set(allVersions);
    assert.equal(unique.size, allVersions.length);
    for (const [tag, current, start, finish] of [
      [
        'de',
        'Vorabversion zum Testen.',
        'Vorabversion für Testinstallationen',
        'erste Version des Linux-Panels',
      ],
      [
        'en',
        'Prerelease for testing.',
        'Prerelease for test installations',
        'first Linux panel release',
      ],
      [
        'ru',
        'Предрелиз для проверки.',
        'Предрелиз для тестовых установок',
        'Первая версия панели для Linux',
      ],
    ]) {
      await by('#side [data-action=account-language]').click();
      await chooseLanguage(tag);
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      assert.equal(await logs.count(), allVersions.length);
      assert.equal(
        await logs.evaluateAll((lists, tag) => lists.every((el) => el.lang === tag), tag),
        true,
      );
      assert.ok((await latest.innerText()).includes(current));
      assert.match(
        await latest.innerText(),
        /SSH[\s\S]*Fail2ban[\s\S]*Traefik Dashboard[\s\S]*Docker/,
      );
      assert.match(await rc2.innerText(), /SSH[\s\S]*F5/);
      assert.ok((await rc1.innerText()).includes(current));
      assert.ok((await previous.innerText()).includes(current));
      assert.ok((await prior.innerText()).includes(start));
      assert.ok((await first.innerText()).includes(finish));
      assert.equal(await by('.release-history details[open]').count(), 1);
      assert.deepEqual(
        await versions.evaluateAll((rows) => rows.map((el) => el.dataset.releaseVersion)),
        allVersions,
      );
      if (tag === 'de') await shot('signed-history-installed-de');
    }
    await by('.release-history details>summary').click();
    console.log(
      'ok  installed_history_all_versions_keep_ids_and_order_across_live_profile_changes',
    );
    await nav('backups');
    await by('#view')
      .getByText(/Нужен исполнитель/)
      .waitFor();
    assert.equal(await by('[data-action=backup-start],[data-action=backup-setup]').count(), 0);
    await nav('overview');
    console.log('ok  browser_all_sections_and_storage_policy');
    // All mocked responses and induced transport failures stay in the
    // overall report. Follow-up flushes inside helpers keep the same phase.
    await saveCoverage(true, 'controlled');
    await require('./release_tracks.cjs')({ page, nav, shot, assertNoOverflow });
    // These scenarios supply the executor responses for an installed node.
    // Supply the corresponding local capabilities as well, never replacing
    // existing permissions or enabling access to an external Compose project.
    const executorRoute = /\/api\/v1\/(?:tab\/[^/]+\/)?panel\/nodes$/;
    const withExecutor = async (route) => {
      const nodes = await (await route.fetch()).json();
      const enabled = [
        'apps',
        'connections',
        'backups',
        'logs',
        'network',
        'services',
        'packages',
        'dpkg-recovery',
        'reboot',
        'firewall',
        'linux-users',
        'ssh',
        'clients',
        'cleanup',
        'host-cleanup',
        'mount',
        'git-write',
        'requests',
      ];
      await route.fulfill({
        json: nodes.map((n) =>
          n.local
            ? {
                ...n,
                broker: true,
                snapshot: { ...n.snapshot, privileges: n.snapshot?.privileges ?? { enabled } },
              }
            : n,
        ),
      });
    };
    await page.route(executorRoute, withExecutor);
    await nav('nodes');
    await require('./feedback_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./account_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await page.unroute(executorRoute, withExecutor);
    await nav('nodes');
    await saveCoverage(true, 'live');
    await require('./maintenance_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./automation_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await saveCoverage(true, 'controlled');
    const languageEvent = async () => {
      const stream = createInterface({ input: child.stdout });
      try {
        const result = once(stream, 'line', { signal: AbortSignal.timeout(7500) });
        child.stdin.write('language-event\n');
        const [line] = await result;
        const { id } = JSON.parse(line);
        assert.ok(Number.isSafeInteger(id) && id > 0);
        return 'event-' + id;
      } finally {
        stream.close();
      }
    };
    await require('./member_workflows_browser.cjs')({
      page,
      browser,
      nav,
      shot,
      assertNoOverflow,
      languageEvent,
    });
    await require('./care_recovery_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await page.route(executorRoute, withExecutor);
    await nav('nodes');
    await require('./catalog_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./network_templates_browser.cjs')({
      page,
      nav,
      shot,
      assertNoOverflow,
      saveCoverage,
    });
    await require('./personal_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./system_browser.cjs')({
      page,
      nav,
      shot,
      assertNoOverflow,
      expectRecoveryFailure: () => {
        expectedPackageError = 'package-configure';
      },
    });
    assert.equal(expectedPackageError, '');
    await require('./hardware_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./deploy_tools_browser.cjs')({
      page,
      nav,
      shot,
      assertNoOverflow,
      expectMissingIndex,
    });
    assert.equal(expectedPackageError, '');
    await require('./dependency_update_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./server_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./linux_browser.cjs')({ page, nav, shot, assertNoOverflow });
    await require('./client_browser.cjs')({ page, browser, nav, shot, assertNoOverflow });
    await require('./insights_browser.cjs')({ page, nav, shot, assertNoOverflow, saveCoverage });
    await require('./dependency_edit_browser.cjs')({
      page,
      nav,
      shot,
      assertNoOverflow,
      saveCoverage,
    });
    await page.unroute(executorRoute, withExecutor);
    await nav('nodes');
    await require('./migration_browser.cjs')({ page, nav, shot, assertNoOverflow, saveCoverage });
    await saveCoverage(true, 'live');
    await nav('settings');
    await by('.section-links [data-id=appearance]').click();
    await by('[data-action=palette][data-id="1"]').click();
    await by('[data-action=palette][data-id="1"][aria-pressed=true]').waitFor();
    await by('[data-action=base][data-id="1"]').click();
    await by('[data-action=base][data-id="1"].selected').waitFor();
    await by('[data-action=reset-colors]').click();
    await by('[data-action=base][data-id="0"].selected').waitFor();
    await by('[data-action=theme][data-id=light]').click();
    await by('html[data-theme=light]').waitFor();
    await shot('settings');
    await nav('overview');
    await page.setViewportSize({ width: 390, height: 844 });
    await by('#scene').waitFor();
    await assertNoOverflow(page);
    assert.ok(
      await page.evaluate(
        () =>
          document.querySelector('#head').getBoundingClientRect().bottom <=
          document.querySelector('#view .switchView').getBoundingClientRect().top + 1,
      ),
      'title overlaps mobile tabs',
    );
    await shot('phone');
    await page.setViewportSize({ width: 1280, height: 850 });
    await by('[data-action=choose-image]').click();
    await by('dialog [data-action=fit][data-id=stretch]').click();
    await by('dialog [data-change=upload]').setInputFiles(
      path.join(__dirname, '..', 'web', 'landscapes', '3.webp'),
    );
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await page.waitForFunction(() => {
      const current = document.querySelector(
        '#view:not([aria-busy]) img#scene.selectedArt.stretched',
      );
      return (
        current?.isConnected &&
        current.src.startsWith('blob:') &&
        current.complete &&
        current.naturalWidth > 0 &&
        getComputedStyle(current).objectFit === 'fill'
      );
    });
    // Cross a real TOTP boundary. Refresh must not consume a second code.
    if (Math.floor(Date.now() / 30000) === otpStep)
      await new Promise((resolve) => setTimeout(resolve, 30050 - (Date.now() % 30000)));
    await saveCoverage(true);
    await page.reload();
    await by('#scene.selectedArt').waitFor();
    assert.ok(Math.floor(Date.now() / 30000) > otpStep);
    console.log('ok  browser_reload_after_totp_step_does_not_log_out');
    await by('[data-action=account]').click();
    await by('dialog [data-action=sign-out]').first().click();
    await by('[data-form=login]').waitFor();
    assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-session')), null);
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await saveCoverage(true);
    await page.reload();
    await entryLanguage('de');
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[data-form=login] [name=password]').fill(password);
    await by('[data-form=login] [name=otp]').fill(totp(secret, 1));
    await by('[data-form=login] button[type=submit]').click();
    await by('#scene.selectedArt').waitFor();
    await by('#head .quick-actions summary').waitFor();
    assert.equal(await by('.overview-toolbar + .hero + section .metric').count(), 4);
    assert.equal(await by('html').getAttribute('lang'), 'de');
    await by('#side [data-action=account-language]').click();
    await by('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(await by('dialog [data-action=retry-language]').isVisible(), false);
    await page.keyboard.press('Escape');
    await saveCoverage(true);
    await page.reload();
    await by('#scene.selectedArt').waitFor();
    assert.equal(await by('[data-form=login]').count(), 0);
    assert.equal(await by('html').getAttribute('lang'), 'de');
    console.log('ok  browser_f5_immediately_after_totp_login_keeps_dashboard');
    assert.equal(await by('html').getAttribute('data-theme'), 'light');
    await by('[data-action=choose-image]').click();
    await by('dialog [data-action=use-current]').waitFor();
    assert.equal(
      await by('dialog [data-action=fit][data-id=stretch]').getAttribute('aria-pressed'),
      'true',
    );
    await by('dialog [data-action=picture][data-id="0"]').click();
    await by('#scene:not(.selectedArt)').waitFor();
    console.log('ok  browser_custom_panorama_fit_and_theme_survive_sign_in');
    assert.deepEqual(consoleErrors, []);
    if (!process.env.ARIVO_NO_PASSKEY_TEST) {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('WebAuthn.enable');
      const newAuthenticator = () =>
        cdp.send('WebAuthn.addVirtualAuthenticator', {
          options: {
            protocol: 'ctap2',
            transport: 'internal',
            hasResidentKey: true,
            hasUserVerification: true,
            isUserVerified: true,
            automaticPresenceSimulation: true,
          },
        });
      const firstAuthenticator = await newAuthenticator();
      await saveCoverage(true);
      await page.goto(data.url.replace('127.0.0.1', 'localhost'));
      await by('[data-form=login]').waitFor();
      // Reset only the throwaway fixture to permit this different test origin.
      child.stdin.write('reset\n');
      const line = await new Promise((resolve) =>
        createInterface({ input: child.stdout }).once('line', resolve),
      );
      const recovery = JSON.parse(line);
      await saveCoverage(true);
      await page.reload();
      await entryLanguage('ru');
      await by('[data-action=recover]').click();
      await by('[name=code]').fill(recovery.code);
      await by('[data-form=begin] button[type=submit]').click();
      async function cancelPrompt(method, selector) {
        await page.evaluate((key) => {
          const original = navigator.credentials[key].bind(navigator.credentials);
          navigator.credentials[key] = async (options) => {
            navigator.credentials[key] = original;
            if (!(options.publicKey.challenge instanceof Uint8Array)) throw Error('Bad challenge');
            throw new DOMException('User cancelled', 'NotAllowedError');
          };
        }, method);
        await by(selector).click();
        await by('#toast').filter({ hasText: 'Можно повторить' }).waitFor();
        await by(selector + ':not([data-pending])').waitFor();
      }
      assert.equal(await by('[data-action=activate-key]').isEnabled(), true);
      await shot('passkey-methods');
      await cancelPrompt('create', '[data-action=activate-key]');
      await by('[data-action=activate-key]').click();
      await by('.hero').waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('html[lang=ru] [data-action=passkey-login]').waitFor();
      await entryLanguage('ru');
      await cancelPrompt('get', '[data-action=passkey-login]');
      await by('[data-action=passkey-login]').click();
      await by('.hero').waitFor();
      console.log('ok  browser_passkey_registration_and_login');
      await nav('settings');
      assert.ok(await by('[data-action=remove-key]').isDisabled());
      assert.ok(await by('[data-action=manage-login][data-id=totp-on]').isDisabled());
      await by('[data-action=add-key]').click();
      await by('dialog [data-action=confirm-key]').click();
      await by('[data-form=save-method] [name=label]').fill('Second key');
      await cdp.send('WebAuthn.removeVirtualAuthenticator', firstAuthenticator);
      await newAuthenticator();
      await by('[data-form=save-method] button[type=submit]').click();
      await by('#toast').filter({ hasText: 'Ключ доступа добавлен' }).waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('[data-action=passkey-login]').click();
      await by('[data-action=add-key]').waitFor();
      await by('.auth-row').filter({ hasText: 'Second key' }).waitFor();
      const names = by('.auth-row:has([data-action=remove-key]) strong');
      const removals = by('[data-action=remove-key]');
      const keyIds = () => removals.evaluateAll((items) => items.map((item) => item.dataset.id));
      const ids = await keyIds();
      assert.equal(ids.length, 2);
      await by('#side [data-action=account-language]').click();
      for (const [tag, label] of [
        ['de', 'Passkey 1'],
        ['en', 'Passkey 1'],
        ['ru', 'Ключ доступа 1'],
      ]) {
        await chooseLanguage(tag);
        assert.deepEqual(await names.allTextContents(), [label, 'Second key']);
        assert.deepEqual(await keyIds(), ids);
      }
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      const byKey = async (input) => {
        await input.click();
        await by('dialog [data-action=confirm-key]').click();
        await by('[data-form=save-method]').waitFor();
      };
      const commit = () => by('[data-form=save-method] button[type=submit]').click();
      await byKey(by('[data-action=remove-key]').first());
      await commit();
      await by('[data-action=remove-key]:disabled').waitFor();
      assert.equal(await by('[data-action=remove-key]').count(), 1);
      assert.ok(await by('.auth-row').filter({ hasText: 'Second key' }).isVisible());
      const fresh = randomBytes(20).toString('hex');
      await byKey(by('[data-action=manage-login][data-id=password]'));
      await by('dialog [name=new_password]').fill(fresh);
      await by('dialog [name=repeat]').fill('mismatch');
      await commit();
      await by('dialog [role=alert]').filter({ hasText: 'Пароли не совпадают' }).waitFor();
      await by('dialog [name=repeat]').fill(fresh);
      await commit();
      await by('[data-action=manage-login][data-id=totp-on]:enabled').click();
      await by('dialog [name=password]').fill(fresh);
      await by('[data-form=confirm-owner] button[type=submit]').click();
      await by('dialog img.factor-qr').waitFor();
      const factor = await by('dialog [data-factor-key]').textContent();
      await by('dialog [name=otp]').fill(totp(factor));
      await commit();
      await by('[data-action=manage-login][data-id=totp-off]').waitFor();
      await shot('account-methods');
      await page.setViewportSize({ width: 390, height: 844 });
      await assertNoOverflow(page);
      await page.setViewportSize({ width: 1440, height: 940 });
      await byKey(by('[data-action=manage-login][data-id=totp-off]'));
      await commit();
      await by('[data-action=manage-login][data-id=totp-on]:enabled').waitFor();
      console.log('ok  browser_owner_manages_password_totp_and_keys_with_fresh_proof');
      await nav('overview');
      await by('.hero').waitFor();
      assert.deepEqual(consoleErrors, []);
      console.log('ok  browser_sign_in_with_a_second_passkey');
      await saveCoverage(true);
      await page.reload();
      await by('.hero').waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('[data-action=passkey-login]').waitFor();
      const next = new Promise((resolve) =>
        createInterface({ input: child.stdout }).once('line', resolve),
      );
      child.stdin.write('reset\n');
      const code = JSON.parse(await next).code;
      await saveCoverage(true);
      await page.reload();
      await entryLanguage('ru');
      await by('[data-action=recover]').click();
      await by('[name=code]').fill(code);
      await by('[data-form=begin] button[type=submit]').click();
      await by('[data-action=enroll-mode][data-id=password]').click();
      assert.equal(await by('[name=otp]').count(), 0);
      await by('[data-action=auth-methods]').click();
      await by('[data-action=enroll-mode][data-id=password]').click();
      const simple = randomBytes(24).toString('hex');
      await by('[name=password]').fill(simple);
      await by('[name=repeat]').fill('not matching');
      await by('[data-form=activate] button[type=submit]').click();
      await by('[role=alert]').filter({ hasText: 'Пароли не совпадают' }).waitFor();
      await by('[name=repeat]').fill(simple);
      await by('[data-form=activate] button[type=submit]').click();
      await by('.hero').waitFor();
      await by('[data-action=account]').click();
      await by('dialog [data-action=sign-out]').first().click();
      await by('[data-form=login]').waitFor();
      assert.equal(await by('[name=otp],[data-action=passkey-login]').count(), 0);
      await by('[name=password]').fill(simple);
      await by('[data-form=login] button[type=submit]').click();
      await by('.hero').waitFor();
      await saveCoverage(true);
      await page.reload();
      await by('.hero').waitFor();
      assert.deepEqual(consoleErrors, []);
      console.log('ok  browser_password_only_activation_login_and_refresh');
    }
    await saveCoverage();
    console.log('ok  browser_panorama_theme_mobile_and_no_exceptions');
  } finally {
    child.stdin.end();
  }
}
module.exports = run;
if (require.main === module) require('./ui_runner.cjs').main('browser');
