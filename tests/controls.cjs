// UI-only contracts. Normal and installed end-to-end tests still run separately.
const assert = require('node:assert/strict');
const path = require('node:path');
const { withPage } = require('./ui_runner.cjs');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');

async function withAppearancePage(browser, check) {
  const engine = browser.browserType();
  if (engine.name() !== 'webkit') return withPage(browser, 1380, 910, check);
  // WebKit's private contexts reject IndexedDB File writes. Let Playwright
  // create a fresh temporary profile and remove it when the context closes.
  const context = await engine.launchPersistentContext('', {
    headless: true,
    viewport: { width: 1380, height: 910 },
    locale: 'ru-RU',
  });
  try {
    await check(context.pages()[0] || (await context.newPage()));
  } finally {
    await context.close();
  }
}

async function run(browser) {
  await require('./language_controls.cjs')(browser);
  await require('./profile_languages.cjs')(browser);
  await require('./pseudo_language.cjs')(browser);
  await require('./channel_languages.cjs')(browser);
  await require('./package_languages.cjs')(browser);
  await require('./event_languages.cjs')(browser);
  await require('./release_languages.cjs')(browser);
  await require('./docker_browser.cjs')(browser);
  await require('./basic_access.cjs')(browser);
  await require('./basic_launch.cjs')(browser);
  await require('./basic_system.cjs')(browser);
  await require('./source_logs.cjs')(browser);
  await require('./diagnostics_browser.cjs')(browser);
  await require('./server_observation.cjs')(browser);
  await require('./connection_usage.cjs')(browser);
  await require('./launch_impact.cjs')(browser);
  await require('./first_step_dns.cjs')(browser);
  await require('./domain_languages.cjs')(browser);
  await require('./compose_link.cjs')(browser);
  await require('./deployment_review_controls.cjs')(browser);
  await require('./cleanup_controls.cjs')(browser);
  await require('./automation_regression.cjs')(browser);
  await require('./ssh_identity_controls.cjs')(browser);
  await require('./ssh_admin_browser.cjs')(browser);
  await require('./navigation_controls.cjs')(browser);
  await require('./operations_review_controls.cjs')(browser);
  await require('./update_review_controls.cjs')(browser);
  await require('./template_tag_controls.cjs')(browser);
  await require('./node_route_controls.cjs')(browser);
  await require('./dashboard_controls.cjs')(browser);
  await require('./backup_placement_controls.cjs')(browser);
  await require('./ssh_protection_browser.cjs')(browser);
  await require('./ssh_ports_browser.cjs')(browser);
  await withAppearancePage(browser, async (page) => {
    const api = await fixture(page);
    const shot = async (label) => {
      if (process.env.ARIVO_SCREENSHOTS)
        await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
    };
    const hits = await startCoverage(page, 'controls');
    page.setDefaultTimeout(11000);
    const by = (selector) => page.locator(selector);
    const act = (name, id) =>
      by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '')).first();
    const field = (name, root = 'dialog') => by(root + ' [name="' + name + '"]');
    const submit = async (root = 'dialog') => by(root + ' button[type=submit]').click();
    const ready = async () => by('#view[aria-busy]').waitFor({ state: 'detached' });
    async function nav(id) {
      await require('./navigate.cjs')(page, id);
      await ready();
      assert.equal(await by('.page-error').count(), 0);
    }
    async function confirm() {
      await by('dialog [data-action=confirm]').click();
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await ready();
    }
    async function dismiss() {
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
    }

    await page.goto(origin + '/#settings');
    await field('code', '[data-form=handoff]').fill('transition');
    await submit('[data-form=handoff]');
    await act('go', 'addresses').click();
    await act('panel-addresses').click();
    await page.waitForURL(/#domains\/panel$/);
    await act('access-confirm').click();
    await act('access-confirm').waitFor({ state: 'detached' });
    assert.equal(api.commands('panel/access-confirm').length, 1);
    await field('domain', '[data-form=access-stage]').fill('New.Example.Test');
    await submit('[data-form=access-stage]');
    await by('dialog').filter({ hasText: '127.0.0.1:8731' }).waitFor();
    assert.equal(
      await by('dialog a').getAttribute('href'),
      'https://new.example.test/#domains/panel',
    );
    await by('dialog .local-domain-hint [data-action=help]').click();
    assert.match(
      await by('dialog .help-popup[role=tooltip]').textContent(),
      /new.example.test.*hosts/,
    );
    await page.keyboard.press('Escape');
    assert.ok(await by('dialog[open]').isVisible());
    await dismiss();
    await act('access-mode', 'cancel').click();
    assert.equal(api.commands('panel/access-mode').length, 0);
    await confirm();
    assert.deepEqual(api.commands('panel/access-mode'), [{ mode: 'cancel' }]);
    console.log('ok  browser_contract_confirm_handoff_then_cancel_pending_domain');
    await by('#toast.show').waitFor({ state: 'hidden' });
    await shot('panel-names');
    await page.setViewportSize({ width: 390, height: 844 });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    await page.setViewportSize({ width: 1380, height: 910 });
    await act('panel-primary', 'other.arivo.test').click();
    await confirm();
    assert.equal(api.commands('panel/access-domain').at(-1).action, 'primary');
    await act('panel-primary', 'panel.arivo.test').click();
    await confirm();
    await by('[name=redirect_panel]').click();
    await confirm();
    await by('[name=redirect_panel]:checked').waitFor();
    assert.equal(api.commands('panel/access-domain').at(-1).enabled, true);
    await by('[name=redirect_panel]').click();
    await confirm();
    await act('panel-unlink', 'other.arivo.test').click();
    await confirm();
    await act('panel-unlink', 'other.arivo.test').waitFor({ state: 'detached' });
    assert.equal(api.commands('panel/access-domain').at(-1).action, 'remove');
    assert.equal(await by('.panel-names a').count(), 1);
    console.log('ok  panel_domains_promote_redirect_and_detach_only_an_alias');
    api.firewall({ target: '@panel', ports: [80, 443] });
    await field('domain', '[data-form=access-stage]').fill('new.example.org');
    await submit('[data-form=access-stage]');
    const rules = by('.firewall-review');
    await rules.filter({ hasText: '80, 443' }).waitFor();
    assert.ok(!api.commands('route-firewall').at(-1).confirmation);
    await rules.getByRole('button', { name: 'Пропустить' }).click();
    await by('#modal [data-panel-check]').filter({ hasText: 'ответила эта панель' }).waitFor();
    await dismiss();
    await act('probe-panel').click();
    await by('#view [data-panel-check]').filter({ hasText: '192.0.2.2' }).waitFor();
    await act('retry-https').click();
    assert.equal(api.commands('retry-https').length, 0);
    await confirm();
    assert.ok(api.commands('retry-https').at(-1).confirm);
    await act('probe-panel').click();
    await by('#view [data-panel-check]').filter({ hasText: 'ответила эта панель' }).waitFor();
    await act('review-ports', '@panel').click();
    await rules.getByText('Открыть порты').click();
    await rules.filter({ hasText: 'UFW разрешает' }).waitFor();
    assert.equal(api.commands('route-firewall').at(-1).confirmation, 'approved-plan');
    await rules.getByText('Готово').click();
    api.firewall(null);
    await act('domain-tab', 'all').click();
    await act('verify-domain', 'new.example.org').click();
    await by('.check-result').filter({ hasText: 'ответила эта панель' }).waitFor();
    await act('domain-tab', 'panel').click();
    await act('access-mode', 'cancel').click();
    await confirm();
    await nav('settings');
    await act('go', 'addresses').click();
    const publicIP = by('[name=public_ip]');
    assert.ok(await publicIP.isChecked());
    await publicIP.click();
    await dismiss();
    assert.ok(await publicIP.isChecked());
    assert.equal(api.commands('panel/access-ip').length, 0);
    for (const enabled of [false, true]) {
      await publicIP.click();
      await confirm();
      assert.equal(await publicIP.isChecked(), enabled);
      assert.deepEqual(api.commands('panel/access-ip').at(-1), { enabled });
      assert.equal(await act('panel-addresses').count(), 1);
    }
    console.log('ok  browser_domain_firewall_consent_dns_retry_and_independent_public_ip_toggle');
    api.externalProxy(true);
    await nav('overview');
    await nav('settings');
    await act('go', 'addresses').click();
    await act('access-mode', 'direct').waitFor();
    assert.equal(await publicIP.count(), 0);
    api.externalProxy(false);
    await nav('overview');
    const shortcut = by('#home-projects tr[data-id="site:prod"] .icon.service-link');
    for (const width of [1380, 2269]) {
      await page.setViewportSize({ width, height: width === 2269 ? 1208 : 910 });
      const box = await shortcut.boundingBox();
      const svg = await shortcut.locator('svg').boundingBox();
      assert.equal(box.width, 38);
      assert.equal(box.height, 38);
      const offsets = [
        svg.x + svg.width / 2 - box.x - box.width / 2,
        svg.y + svg.height / 2 - box.y - box.height / 2,
      ];
      assert.ok(
        offsets.every((n) => Math.abs(n) < 0.6),
        'service shortcut center offset ' + offsets,
      );
      assert.equal(await shortcut.getAttribute('href'), 'https://app.example.test');
      if (width === 2269) await shot('overview-shortcut');
    }
    await page.setViewportSize({ width: 1380, height: 910 });
    console.log('ok  overview_open_service_icon_centered_at_desktop_and_wide_width');
    const longDomain = 'www.' + 'service-'.repeat(6) + 'abc.example.test';
    api.useLongDomain(longDomain);
    await nav('projects');
    await nav('overview');
    assert.equal(await shortcut.getAttribute('href'), 'https://' + longDomain);
    assert.ok(
      await shortcut.evaluate((b) => {
        const rect = b.getBoundingClientRect();
        const cell = b.closest('td').getBoundingClientRect();
        return rect.width === 38 && rect.right <= cell.right && rect.left >= cell.left;
      }),
    );
    api.useLongDomain(undefined);
    await by('[data-action=range][data-id="21600"][aria-pressed=true]').first().waitFor();
    await act('range', '3600').first().click();
    await by('[data-action=range][data-id="3600"][aria-pressed=true]').first().waitFor();
    console.log('ok  browser_default_graph_period_is_six_hours');
    for (const fail of [false, true]) {
      await nav('projects');
      await nav('overview');
      await shortcut.waitFor();
      api.chartGap(fail);
      const fetch = page.waitForResponse(
        (r) => r.url().endsWith('/history') && r.request().postDataJSON().series === 'host',
      );
      await act('inspect', 'cpu').click();
      await page.waitForURL(/#monitor$/);
      await ready();
      const response = await fetch;
      assert.equal(response.status(), fail ? 503 : 200);
      await page.mouse.move(8, 8);
      const pause = by('#detail .history-gap');
      await pause.waitFor({ state: 'visible' });
      await page.waitForFunction(
        (missing) => {
          const curve =
            document.querySelector('#detail path[vector-effect]')?.getAttribute('d') || '';
          return (
            document.querySelectorAll('#detail .history-pause').length === missing &&
            (missing === 2 || (curve.match(/C/g) || []).length >= 5)
          );
        },
        fail ? 2 : 1,
      );
      assert.equal(await by('#detail .history-pause').count(), fail ? 2 : 1);
      if (!fail) await shot('measured-gap');
    }
    console.log('ok  browser_recovers_missing_pushes_and_keeps_real_gaps_visible');
    await nav('settings');
    await act('go', 'appearance').click();
    await by('[data-change=word]').uncheck();
    await by('body.noCaption').waitFor();
    const accent = by('[data-change=accent]');
    await accent.fill('#010101');
    await accent.blur();
    await ready();
    // WebKit commits color inputs on blur. Finish the edit before
    // checking the contrast-adjusted value, as a keyboard user would.
    const lineColor = by('[data-change=line][data-id="0"]');
    await lineColor.focus();
    await lineColor.fill('#121212');
    await lineColor.blur();
    const colors = await page.evaluate(() => ({
      graph: document.documentElement.style.getPropertyValue('--graph0'),
      accent: document.documentElement.style.getPropertyValue('--cta'),
    }));
    assert.equal(colors.accent, '#010101');
    assert.match(colors.graph, /^#[0-9a-f]{6}$/i);
    assert.notEqual(colors.graph, '#121212');
    await nav('overview');
    await act('choose-image').click();
    const chooseFile = by('dialog [data-change=upload]');
    // File extensions do not supply a MIME type on every WebKit host.
    const sample = {
      name: '2.webp',
      mimeType: 'image/webp',
      buffer: require('node:fs').readFileSync(
        path.join(__dirname, '..', 'web', 'landscapes', '2.webp'),
      ),
    };
    // WebKit also routes local object URLs through the HTTP fixture.
    await page.route('blob:' + origin + '/*', (route) =>
      route.request().resourceType() === 'image' ? route.continue() : route.fallback(),
    );
    // Simulate denied IndexedDB access, then a transaction aborted by the browser.
    await page.evaluate(() => {
      const opened = IDBFactory.prototype.open;
      IDBFactory.prototype.open = function () {
        IDBFactory.prototype.open = opened;
        const request = {};
        queueMicrotask(() => request.onerror());
        return request;
      };
    });
    await chooseFile.setInputFiles(sample);
    await by('dialog [role=alert]').filter({ hasText: 'открыть хранилище изображений' }).waitFor();
    await page.evaluate(() => {
      const write = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (...args) {
        IDBObjectStore.prototype.put = write;
        const request = write.apply(this, args);
        this.transaction.abort();
        return request;
      };
    });
    await chooseFile.setInputFiles([]);
    await chooseFile.setInputFiles(sample);
    await by('dialog [role=alert]').filter({ hasText: 'сохранить изображение' }).waitFor();
    await chooseFile.setInputFiles([]);
    await chooseFile.setInputFiles(sample);
    await by('#scene.selectedArt').waitFor();
    assert(
      await by('#scene.selectedArt').evaluate(
        (img) => img.complete && img.naturalWidth > 0 && img.src.startsWith('blob:'),
      ),
    );
    console.log('ok  browser_contract_image_storage_errors_are_recoverable');
    await act('choose-image').click();
    await act('fit', 'stretch').click();
    await act('use-current').click();
    await by('#scene.selectedArt').waitFor();
    await act('choose-image').click();
    assert.equal(await act('fit', 'stretch').getAttribute('aria-pressed'), 'true');
    await dismiss();
    console.log('ok  browser_contract_contrast_title_and_reuse_custom_image');

    await page.setViewportSize({ width: 390, height: 820 });
    await by('.mobilebar [data-action=menu]').click();
    await by('body.open').waitFor();
    await page.keyboard.press('Escape');
    await by('body.open').waitFor({ state: 'detached' });
    await page.setViewportSize({ width: 1380, height: 910 });
    await act('about').click();
    await by('dialog').filter({ hasText: 'Меньше накладных расходов. Больше контроля.' }).waitFor();
    await dismiss();
    await act('rail').click();
    const nodeMenu = by('[data-change=node]');
    await nodeMenu.click();
    const menu = by('#arivo-choices');
    await menu.waitFor();
    assert.match(
      await menu.locator('[aria-selected=true]').innerText(),
      /^panel-fixture\s+В сети$/,
    );
    await shot('server-choices');
    await page.keyboard.press('End');
    await page.keyboard.press('Home');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Escape');
    assert.equal(await nodeMenu.inputValue(), 'local');
    await nodeMenu.click();
    await page.setViewportSize({ width: 1366, height: 840 });
    await menu.waitFor({ state: 'detached' });
    await nodeMenu.click();
    await by('#side [data-rail][data-id=overview]').focus();
    await menu.waitFor({ state: 'detached' });
    await nodeMenu.click();
    await page.evaluate(() => window.scrollBy(0, 120));
    await menu.waitFor({ state: 'detached' });
    await page.evaluate(() => window.scrollTo(0, 0));
    await page.setViewportSize({ width: 1380, height: 910 });
    await nodeMenu.click();
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    await menu.waitFor({ state: 'detached' });
    await ready();
    assert.equal(await nodeMenu.inputValue(), 'local');
    console.log('ok  select_dismisses_on_resize_scroll_focus_change_and_view_replacement');
    await page.goto(origin + '/#project/site%3Aprod');
    const stop = by('#view [data-action=stop][data-id="site:prod"]');
    await stop.click();
    assert.match(await by('dialog[open]').innerText(), /site:prod.*panel-fixture/);
    await dismiss();
    let release;
    const delayed = new Promise((resolve) => (release = resolve));
    const nodesUrl = origin + '/api/v1/panel/nodes';
    await page.route(
      nodesUrl,
      async (route) => {
        await delayed;
        await route.fallback();
      },
      { times: 1 },
    );
    const switching = page.waitForRequest(nodesUrl);
    await nodeMenu.press('Enter');
    await page.keyboard.type('edge');
    await page.keyboard.press('Enter');
    await switching;
    assert.equal(await stop.count(), 0, 'old project controls while switching servers');
    release();
    console.log('ok  server_change_disposes_old_lifecycle_actions_before_any_network_reply');
    console.log('ok  themed_server_list_typeahead_arrows_and_escape');
    await by('.hero h2').filter({ hasText: 'edge-fixture' }).waitFor();
    assert.equal(await by('.security-strip').count(), 0);
    await nav('security');
    await by('#security-list').filter({ hasText: 'Данные об источнике не записаны' }).waitFor();
    await by('#event-query').fill('2001:db8::8');
    assert.equal(await by('.audit-row').count(), 1);
    const ssh = by('.audit-row').first();
    assert.match(await ssh.innerText(), /alice.+2001:db8::8.+54123/);
    await ssh.locator('summary').click();
    assert.ok((await ssh.innerText()).includes('Failed password for invalid user'));
    await by('#event-query').clear();
    await by('#source-select').selectOption('firewall');
    assert.equal(await by('.audit-row').count(), 1);
    assert.match(await by('.audit-row').innerText(), /192\.0\.2\.90.+443/);
    console.log('ok  browser_ssh_firewall_metadata_and_legacy_agent_without_summary');
    await page.route(
      origin + '/api/v1/nodes/edge/security',
      (r) =>
        r.fulfill({
          json: {
            sources: false,
            ssh_unavailable: true,
            items: [
              { ts: 1770000000, kind: 'firewall', outcome: 'blocked', ip: '192.0.2.90', port: 443 },
            ],
          },
        }),
      { times: 1 },
    );
    await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
    const warning = by('#view .offline').filter({ hasText: 'Не удалось прочитать журнал SSH' });
    await warning.waitFor();
    await by('#source-select').selectOption('ssh');
    assert.equal(await by('#security-list').innerText(), '');
    assert(await warning.isVisible());
    await by('#source-select').selectOption('firewall');
    assert.match(await by('#security-list').innerText(), /192\.0\.2\.90/);
    await by('#view [data-action=retry]').click();
    await by('#security-list').filter({ hasText: 'alice' }).waitFor();
    assert.equal(await warning.count(), 0);
    console.log(
      'ok  unavailable SSH history retains firewall events and a manual read restores it',
    );
    await nav('nodes');
    await by('.fleet-summary').filter({ hasText: 'Вся инфраструктура' }).waitFor();
    assert.equal(await by('.fleet-value').count(), 4);
    await shot('infrastructure');
    await page.waitForResponse((response) => response.url().endsWith('/panel/nodes'), {
      timeout: 17000,
    });
    await by('#fleet-count').filter({ hasText: 'В сети' }).waitFor();
    console.log('ok  browser_fleet_summary_and_individual_hosts');
    await act('switch-node', 'local').click();
    await by('.hero h2').filter({ hasText: 'panel-fixture' }).waitFor();
    await nav('nodes');
    await act('invite').click();
    await field('name').fill('lab');
    await by('dialog [data-action=help]').click();
    await by('.help-popup')
      .filter({ hasText: 'Управление подтвердите на агенте при подключении' })
      .filter({ hasText: 'удалять приложения и данные' })
      .waitFor();
    await page.keyboard.press('Escape');
    assert.ok(await by('dialog[open]').isVisible());
    await by('.help-popup').waitFor({ state: 'detached' });
    assert.equal(await field('name').inputValue(), 'lab');
    await field('control').check();
    await field('updates').check();
    await submit();
    await act('copy-agent-command').click();
    await by('html[data-command-copy=ok]').waitFor();
    assert.equal(await by('html[data-copy=ok]').count(), 0);
    await act('copy-invite').click();
    await by('html[data-copy=ok]').waitFor();
    assert.match(await by('dialog pre').innerText(), /join --control --updates/);
    assert.match(
      await by('dialog pre').innerText(),
      /releases\/download\/v0\.17\.0-rc\.1\/install\.sh/,
    );
    assert.doesNotMatch(await by('dialog pre').innerText(), /latest/);
    assert.match(await by('dialog').innerText(), /Предрелиз/);
    await by('#invite-ufw').filter({ hasText: 'вход на этот порт закрыт' }).waitFor();
    assert.match(await by('dialog').innerText(), /на панели нужен входящий TCP 8732/i);
    assert.match(await by('#invite-ufw').innerText(), /Проверить IP/);
    await dismiss();
    await act('revoke', 'watch').click();
    await dismiss();
    assert.equal(api.commands('panel/revoke').length, 0);
    await act('revoke', 'watch').click();
    await confirm();
    assert.deepEqual(api.commands('panel/revoke'), [{ id: 'watch' }]);
    console.log('ok  browser_contract_mobile_menu_node_selection_invite_and_revocation');

    await nav('projects');
    await act('go', 'deploy').click();
    const input = (name) => field(name, '#deploy-form');
    await input('project').fill('shop');
    await require('./source_controls.cjs')({ page, api, by, act, input, submit, shot });
    await require('./access_controls.cjs')({ page, api, by, act, input, submit, shot });
    await act('editor-mode', 'pro').click();
    await input('source').fill('example:1');
    await by('#container-ports summary').click();
    await act('add-binding').click();
    await input('bind-host').fill('51820');
    await input('bind-target').fill('51820');
    await input('bind-protocol').selectOption('udp');
    assert.equal(await input('bind-public').isChecked(), false);
    await input('bind-public').check();
    await submit('#deploy-form');
    await by('#map-preview')
      .getByText(/51820.*UDP/)
      .waitFor();
    assert.deepEqual(api.commands('preview').at(-1).config.ports, [
      { host: 51820, target: 51820, protocol: 'udp', public: true },
    ]);
    assert.equal(api.commands('deploy').length, 0);
    await act('remove-binding').click();
    assert.equal(await by('#map-preview').textContent(), '');
    await act('editor-mode', 'simple').click();
    console.log('ok  docker_udp_explicit_public_preview_and_revoke');
    await act('source-kind', 'git').click();
    await act('editor-mode', 'pro').click();
    await input('repo').fill('https://example.test/team/shop.git');
    await act('use-host').click();
    assert.equal(await input('domains').inputValue(), 'shop.example.test');
    await act('detect').click();
    await act('choose-detected', 'systemd:package.json').click();
    assert.equal(await input('method').inputValue(), 'systemd');
    assert.equal(await input('start').inputValue(), 'npm start');
    await act('choose-detected', 'docker:Dockerfile').click();
    assert.equal(await input('method').inputValue(), 'docker');
    assert.equal(await input('start').inputValue(), '');
    assert.equal(await input('source').inputValue(), 'Dockerfile');
    await act('choose-detected', 'compose:compose.yaml').click();
    await input('port').fill('8080');
    await input('bind').fill('18080');
    await input('expose').check();
    assert.equal(await input('publish').inputValue(), '8080');
    await input('publish').fill('18088');
    const resume = api.holdPreview();
    await Promise.all([
      page.waitForRequest((req) => req.url().endsWith('/preview')),
      act('preview').click(),
    ]);
    await input('bind').fill('18081');
    resume();
    await by('#toast').filter({ hasText: 'Настройки изменились' }).waitFor();
    assert.equal(await by('#map-preview').innerText(), '');
    await input('bind').fill('18080');
    await act('preview').click();
    await by('#map-preview').filter({ hasText: '127.0.0.1:18080' }).waitFor();
    assert.match(await by('#map-preview').innerText(), /IP:18088/);
    assert.equal(api.commands('preview').at(-1).config.publish, 18088);
    await input('expose').uncheck();
    assert.equal(await by('#map-preview').innerText(), '');
    assert.equal(await input('publish').isVisible(), false);
    console.log('ok  browser_public_and_loopback_ports_are_independent_and_invalidate_preview');
    await act('choose-detected', 'systemd:go.mod').click();
    assert.equal(await input('start').inputValue(), 'exec ./server');
    assert.equal(await input('bind').inputValue(), '');
    assert.equal(await by('#map-preview').innerText(), '');
    assert.equal(api.commands('detect').at(-1).branch, 'main');
    assert.equal(api.commands('detect').at(-1).git_access, undefined);
    assert.equal(api.commands('deploy').length, 0);
    await input('cpu').fill('300');
    await act('editor-mode', 'simple').click();
    await submit('#deploy-form');
    await by('#deploy-form[data-mode=pro]').waitFor();
    assert.equal(await input('cpu').inputValue(), '300');
    assert.equal(api.commands('deploy').length, 0);
    console.log('ok  browser_invalid_advanced_option_opens_pro_without_sending');
    console.log('ok  browser_contract_git_suggestions_clear_incompatible_commands_and_preview');

    await nav('projects');
    await by('button.dName[data-id="site:prod"]').click();
    await by('dt')
      .filter({ hasText: /^\/api$/ })
      .waitFor();
    assert.equal(
      await by('dt')
        .filter({ hasText: /^\/api$/ })
        .locator('..')
        .locator('dd')
        .innerText(),
      'api:5000',
    );
    assert.equal(
      await by('dt')
        .filter({ hasText: /^\/api\/v2$/ })
        .locator('..')
        .locator('dd')
        .innerText(),
      'next:8000',
    );
    const open = by('.projectHeader .service-link');
    assert.equal(await open.getAttribute('href'), 'https://app.example.test');
    assert.equal(await open.getAttribute('target'), '_blank');
    assert.equal(await open.getAttribute('rel'), 'noopener noreferrer');
    const originalSize = page.viewportSize();
    const instance = by('.projectHeader [data-change=switch-instance]');
    assert.equal(await instance.getAttribute('aria-label'), 'Инстанс');
    for (const width of [2560, 1440, 375, 320]) {
      await page.setViewportSize({ width, height: 800 });
      const positions = await by('.project-toolbar').evaluate((toolbar) => {
        const rect = (selector) => toolbar.querySelector(selector).getBoundingClientRect();
        const rows = ['.projectTitle', 'select', '.service-link', '[data-id=projects]'].map(rect);
        return {
          centers: rows.map((r) => r.top + r.height / 2),
          heights: rows.slice(1).map((r) => r.height),
          fits: rows.every((r) => r.left >= 0 && r.right <= innerWidth && r.width > 0),
          beforeLinks: rows[1].right < rows[2].left,
          aboveLinks: rows[1].bottom < rows[2].top,
        };
      });
      assert.ok(positions.fits);
      if (width >= 1440) {
        assert.ok(positions.beforeLinks);
        assert.ok(Math.max(...positions.centers) - Math.min(...positions.centers) < 1);
        assert.ok(Math.max(...positions.heights) - Math.min(...positions.heights) < 1);
      } else {
        assert.ok(positions.aboveLinks);
        assert.ok(Math.abs(positions.centers[2] - positions.centers[3]) < 1);
      }
    }
    await page.setViewportSize(originalSize);
    console.log('ok  instance selection stays with its project and aligns with service actions');
    await act('instance-domains', 'site:prod').click();
    assert.equal(await field('host').inputValue(), 'app.example.test');
    assert.equal(await field('alias').inputValue(), 'keep.example.test');
    await dismiss();
    await by('[data-change=switch-instance]').click();
    await menu.locator('[role=option]').filter({ hasText: 'dev' }).click();
    await act('publish-port', 'site:dev').waitFor();
    assert.equal(await open.count(), 0);
    // A task can complete while the old project is still on screen. Hold
    // the replacement response so this also exercises a slow server.
    {
      let release;
      const snapshot = new Promise((resolve) => {
        release = resolve;
      });
      const endpoint = origin + '/api/v1/nodes/local/projects';
      await page.route(
        endpoint,
        async (route) => {
          await snapshot;
          return route.fallback();
        },
        { times: 1 },
      );
      try {
        await Promise.all([
          page.waitForRequest(endpoint),
          page.evaluate(() => window.dispatchEvent(new Event('background-refresh'))),
        ]);
        const old = act('publish-port', 'site:dev');
        assert(await old.evaluate((e) => !!e.closest('[inert]')));
        await old.focus();
        assert(!(await old.evaluate((e) => e === document.activeElement)));
        assert.equal(await by('dialog[open]').count(), 0);
      } finally {
        release();
      }
      await ready();
      assert(
        !(await act('publish-port', 'site:dev').evaluate((e) => e.closest('[inert]') !== null)),
      );
    }
    await act('publish-port', 'site:dev').click();
    assert.equal(await field('publish').inputValue(), '8080');
    await dismiss();
    await act('check-project', 'site:dev').click();
    await by('#version-review').filter({ hasText: 'ffffffffffff' }).waitFor();
    assert.match(await by('#version-review').innerText(), /aaaaaaaaaaaa/);
    await dismiss();
    assert.equal(api.commands('deploy').length, 0);
    await act('update-git', 'site:dev').click();
    assert.match(await by('dialog[open]').innerText(), /ветки dev/);
    await dismiss();
    assert.equal(api.commands('deploy').length, 0);
    console.log('ok  browser_service_domain_and_private_sibling_never_link_to_internal_endpoint');
    await act('redeploy', 'site:dev').click();
    assert.equal(await input('instance').inputValue(), 'dev');
    assert.equal((await input('paths').inputValue()).trim(), '/api api:5000\n/api/v2 next:8000');
    console.log('ok  browser_saved_routes_on_project_and_redeploy');
    assert.equal(await input('method').isDisabled(), true);
    await act('project-metrics', 'site:dev').click();
    // The URL changes before the previous chart is replaced. Wait for the
    // selected series, so a still-idle view cannot satisfy ready() early.
    const [jobs] = await Promise.all([
      page.waitForResponse(
        (r) => r.url().endsWith('/history') && r.request().postDataJSON().series === 'docker:jobs',
      ),
      by('[data-change=metric-target]').selectOption('docker:jobs'),
    ]);
    assert.equal(jobs.status(), 200);
    await page.waitForURL(/docker%3Ajobs$/);
    await ready();
    assert.equal(api.commands('history').at(-1).series, 'docker:jobs');
    await nav('domains');
    assert.match(
      await by('details pre').first().textContent(),
      /@path0 path \/api\/v2 \/api\/v2\/\*/,
    );
    assert.ok((await by('details pre').nth(1).textContent()).includes('location ^~ /api/ {'));
    console.log('ok  browser_external_proxy_routes_match_path_segments');
    await by('summary.tipSummary').click();
    await by('pre').filter({ hasText: 'proxy_pass http://127.0.0.1:8080' }).waitFor();
    const domainAnchor = by('.domain-entry[data-host="app.example.test"] b a');
    assert.ok(
      await domainAnchor.evaluate((a) => {
        const icon = a.querySelector('svg').getBoundingClientRect();
        const bounds = a.getBoundingClientRect();
        return (
          icon.left > bounds.left + 30 &&
          Math.abs(icon.top + icon.height / 2 - bounds.top - bounds.height / 2) < 1
        );
      }),
    );
    await act('verify-domain', 'app.example.test').click();
    await by('.check-result').filter({ hasText: 'Внешний прокси недоступен' }).waitFor();
    assert.equal(await act('retry-https').count(), 0);
    await act('verify-domain', 'app.example.test').click();
    await by('.check-result').filter({ hasText: 'HTTPS · HTTP 204' }).waitFor();
    await page.route(
      origin + '/api/v1/nodes/local/domain-check',
      (r) => r.fulfill({ json: { local: true, addresses: [], http_status: 200, tls: true } }),
      { times: 1 },
    );
    await act('verify-domain', 'app.example.test').click();
    const localCert = by('[data-host="app.example.test"] .check-result');
    await localCert
      .filter({ hasText: 'Сертификат на сервере действителен · HTTPS · HTTP 200' })
      .waitFor();
    await localCert.locator('[data-action=help]').click();
    assert.match(await by('.help-popup[role=tooltip]').innerText(), /app\.example\.test.*hosts/);
    await page.keyboard.press('Escape');
    console.log('ok  local_domain_certificate_status_and_client_trust_tooltip');
    await act('edit-domain', 'app.example.test').click();
    await field('host').fill('shop.example.test');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(api.commands('bind-domains')[0].domains, [
      'shop.example.test',
      'keep.example.test',
    ]);
    console.log('ok  browser_contract_switch_instance_and_source_preserve_sibling_domain');
    await act('bind').click();
    await field('id').selectOption('site:dev');
    await field('host').fill('Example.test');
    await act('add-name').click();
    await field('alias').fill('example.TEST');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'дважды' }).waitFor();
    assert.equal(api.commands('bind-domains').length, 1);
    await field('alias').fill('www.EXAMPLE.test');
    await act('primary-name').click();
    await act('add-name').click();
    await field('alias').last().fill('drop.test');
    await by('dialog [data-action=drop-name]').last().click();
    assert.equal(await field('host').inputValue(), 'www.example.test');
    await field('redirect_aliases').check();
    assert.equal(await by('dialog [role=alert]').textContent(), '');
    await page.setViewportSize({ width: 390, height: 844 });
    assert.ok(await by('dialog[open]').evaluate((d) => d.scrollWidth <= d.clientWidth + 1));
    await shot('application-names-mobile');
    await page.setViewportSize({ width: 1380, height: 910 });
    await shot('application-names');
    assert.equal(await field('redirect_aliases').isChecked(), true);
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    const savedNames = api.commands('bind-domains').at(-1);
    assert.deepEqual(savedNames.domains, ['www.example.test', 'example.test']);
    assert.equal(savedNames.redirect_aliases, true);
    assert.equal(savedNames.id, 'site:dev');
    console.log('ok  browser_edit_multiple_domains_reorder_and_reject_duplicates');
    await act('edit-domain', 'app.example.test').click();
    await field('savedHost').selectOption('other.arivo.test');
    assert.equal(await field('host').inputValue(), 'app.example.test');
    assert.equal(await field('alias').last().inputValue(), 'other.arivo.test');
    await dismiss();
    console.log('ok  browser_selecting_free_domain_preserves_existing_primary');
    await act('add-domains').click();
    const group = Array.from(
      { length: 100 },
      (_, i) => 'site-' + String(i).padStart(3, '0') + '.example.test',
    );
    await field('names').fill(group.join('\n') + '\nSITE-001.EXAMPLE.TEST');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await act('domain-tab', 'free')
      .filter({ hasText: /10[1-9]/ })
      .waitFor();
    assert.equal(api.commands('bind-domains').length, 2);
    await act('domain-tab', 'free').click();
    await by('[data-action=domain-tab][data-id=free][aria-pressed=true]').waitFor();
    await ready();
    await by('#domain-query').fill('site-');
    await by('.address-select').filter({ hasText: 'из 100' }).waitFor();
    assert.equal(await by('.domain-entry').count(), 25);
    await act('domain-page', 'next').click();
    await by('[data-host="site-025.example.test"]').waitFor();
    await act('domain-page', 'prev').click();
    await by('[data-host="site-000.example.test"] input').check();
    await act('clear-names').click();
    await act('select-free').click();
    await shot('bulk-assignment');
    const stagedBeforeBulk = api.commands('panel/access-stage').length;
    await by('[data-action=assign-picked]').filter({ hasText: '100' }).waitFor();
    await act('assign-picked').click();
    await field('target').selectOption('@panel');
    await submit();
    await by('dialog [role=alert]').filter({ hasText: 'один домен' }).waitFor();
    assert.equal(api.commands('panel/access-stage').length, stagedBeforeBulk);
    await field('target').selectOption('site:dev');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await page.waitForURL(/#domains\/app$/);
    await ready();
    assert.deepEqual(api.commands('bind-domains').at(-1).domains, group);
    console.log('ok  browser_import_100_free_names_select_across_pages_and_assign_once');
    await act('domain-tab', 'all').click();
    await by('[data-host="site-000.example.test"]').waitFor();
    await act('assign-name', group[0]).click();
    await field('target').selectOption('@panel');
    await submit();
    await by('dialog a').filter({ hasText: group[0] }).waitFor();
    assert.equal(api.commands('panel/access-stage').at(-1).domain, group[0]);
    await dismiss();
    await act('access-mode', 'cancel').click();
    await confirm();
    await act('domain-tab', 'all').click();
    await by('[data-host="site-000.example.test"]').waitFor();
    await act('use-zone', group[0]).click();
    await act('default-zone', group[0]).click();
    await act('remove-zone', group[0]).click();
    await confirm();
    await act('domain-tab', 'all').click();
    await act('forget-name', group[0]).click();
    await confirm();
    await by('[data-host="site-000.example.test"]').waitFor({ state: 'detached' });
    await by('#domain-query').fill('site-099');
    assert.equal(await by('.domain-entry').count(), 1);
    console.log('ok  browser_free_name_panel_handoff_and_zones_without_changing_primary');
    await nav('projects');
    await act('edit-project', 'site:prod').click();
    await input('alias').waitFor();
    assert.equal(await input('alias').inputValue(), 'keep.example.test');
    await act('drop-name').click();
    await by('#deploy-form [type=submit]').filter({ hasText: 'Сохранить адреса' }).click();
    await page.waitForURL(/#project\/site%3Aprod/);
    const changedDomains = api.commands('bind-domains').at(-1);
    assert.deepEqual(changedDomains.previous_domains, ['app.example.test', 'keep.example.test']);
    assert.deepEqual(changedDomains.domains, ['app.example.test']);
    assert.deepEqual(
      api
        .commands('panel/domain-catalog')
        .filter((x) => x.action === 'add')
        .at(-1).names,
      ['keep.example.test'],
    );
    console.log('ok  browser_project_domain_edit_releases_alias_without_redeploy');

    await require('./service_sort.cjs')(page, nav);
    await nav('services');
    await act('sync-services').click();
    await by('[data-service="docker:weather"]').waitFor();
    await act('service-menu', 'docker:jobs').click();
    await by('dialog[open]').waitFor();
    assert.equal(await by('dialog .service-link').count(), 0);
    await dismiss();
    await act('service-menu', 'docker:front').click();
    assert.equal(await by('dialog .service-link').getAttribute('href'), 'https://app.example.test');
    await by('dialog [data-action=service-view][data-id="docker:front"]').click();
    await by('#service-chart').waitFor();
    assert.equal(await by('#view .service-link').getAttribute('href'), 'https://app.example.test');
    await nav('services');
    console.log('ok  browser_only_primary_managed_service_links_to_the_application');
    await act('service-menu', 'docker:weather').click();
    await act('download-source', 'docker:weather').click();
    await by('[data-form=download-logs]').filter({ hasText: 'docker:weather' }).waitFor();
    await dismiss();
    assert.equal(api.commands('service-log-export').length, 0);
    await act('service-menu', 'docker:weather').click();
    await act('restart-service').click();
    assert.equal(api.commands('service-restart').length, 0);
    // The dialog closes before the restart request reaches the server.
    const [restart] = await Promise.all([
      page.waitForResponse(
        (r) => r.request().method() === 'POST' && r.url().endsWith('/service-restart'),
      ),
      confirm(),
    ]);
    assert.equal(restart.status(), 200);
    assert.deepEqual(
      api.commands('service-restart').map(({ id }) => id),
      ['docker:weather'],
    );
    assert.ok(api.commands('services').some((v) => v.refresh));
    await act('service-menu', 'docker:weather').click();
    await act('show-logs', 'docker:weather').click();
    await by('#live').filter({ hasText: '503' }).waitFor();
    await by('#live').filter({ hasText: 'Поток остановлен' }).waitFor();
    await by('#log-window').filter({ hasText: 'last line' }).waitFor();
    assert.equal(api.commands('logs').length, 2);
    // Controlled visibility changes reproduce what a suspended browser tab reports.
    for (const hidden of [true, false]) {
      await page.evaluate((value) => {
        if (value) Object.defineProperty(document, 'hidden', { value: true, configurable: true });
        else delete document.hidden;
        document.dispatchEvent(new Event('visibilitychange'));
      }, hidden);
      await by('#live')
        .filter({ hasText: hidden ? 'Пауза' : 'Поток остановлен' })
        .waitFor();
    }
    assert.equal(api.commands('logs').length, 3);
    async function downloadLog(target) {
      await by('#save-logs').click();
      await field('lines').selectOption('500');
      const [download] = await Promise.all([
        page.waitForEvent('download'),
        submit('[data-form=download-logs]'),
      ]);
      assert.match(download.suggestedFilename(), /^arivo-.*\.log$/);
      const contents = require('node:fs').readFileSync(await download.path(), 'utf8');
      assert.equal(contents, 'fixture · ' + target + ' · 500\n');
    }
    await downloadLog('docker:weather');
    await nav('journal');
    await downloadLog('server:journal');
    await act('go', 'panel-logs').click();
    await by('.logCard').waitFor();
    await downloadLog('panel:arivo');
    assert.deepEqual(
      api
        .commands('log-export')
        .slice(-2)
        .map((d) => d.target),
      ['server:journal', 'panel:arivo'],
    );
    console.log('ok  browser_logs_download_snapshots_from_container_host_and_panel');
    await require('./journal_controls.cjs')(page, nav);
    await nav('traffic');
    await by('.flowrow').filter({ hasText: 'weather' }).waitFor();
    await act('iface', 'eth1').click();
    await by('button.selected[data-id=eth1]').waitFor();
    assert.equal(api.commands('traffic').at(-1).iface, 'eth1');
    console.log('ok  browser_contract_confirm_restart_reconnect_logs_and_switch_interface');

    await nav('cleanup');
    await act('protection').click();
    await by('.help-popup[role=tooltip]').filter({ hasText: 'резервные копии' }).waitFor();
    await page.keyboard.press('Escape');
    await act('preview-clean').click();
    await by('dialog .cleanFile').filter({ hasText: 'previous.log.gz' }).waitFor();
    assert.ok(!(await by('dialog').innerText()).includes('skip.tmp'));
    await act('remove-files').click();
    await dismiss();
    assert.equal(api.commands('cleanup-run').length, 0);
    await act('preview-clean').click();
    await act('remove-files').click();
    await confirm();
    assert.deepEqual(
      api.commands('cleanup-run').map((r) => r.confirmed),
      ['preview-hash'],
    );
    console.log('ok  browser_contract_cleanup_requires_confirmation_and_the_reviewed_fingerprint');

    await nav('integrations');
    await act('test-channel', 'webhook').click();
    await dismiss();
    assert.equal(api.commands('panel/test-channel').length, 0);
    await act('test-channel', 'webhook').click();
    await confirm();
    await by('.deliveryrow').filter({ hasText: 'Ошибка' }).waitFor();
    await by('.delivery-body summary').click();
    assert.match(await by('.delivery-body').innerText(), /site:prod/);
    await act('retry-delivery', 'webhook:41').click();
    await by('.deliveryrow').filter({ hasText: 'Отправлено' }).waitFor();
    assert.deepEqual(api.commands('panel/test-channel'), [{ channel: 'webhook', node: 'local' }]);
    assert.deepEqual(api.commands('panel/retry-delivery'), [{ channel: 'webhook', id: 41 }]);
    console.log('ok  browser_contract_cancel_test_notification_and_retry_a_failed_delivery');
    await nav('integrations');
    await act('channel', 'telegram').click();
    assert.equal(await field('delete_commands').isChecked(), true);
    assert.equal(await field('charts').isChecked(), false);
    assert.equal(await field('chart_hours').inputValue(), '6');
    await field('chart_hours').selectOption('168');
    await field('delete_commands').uncheck();
    await field('charts').check();
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await ready();
    assert.equal(api.commands('panel/channel-set').at(-1).config.secret, '');
    await act('channel', 'telegram').click();
    assert.equal(await field('delete_commands').isChecked(), false);
    assert.equal(await field('charts').isChecked(), true);
    await field('delete_commands').check();
    assert.equal(await field('chart_hours').inputValue(), '168');
    await shot('telegram-preferences');
    await dismiss();
    console.log('ok  browser_telegram_cleanup_and_charts_are_independent_and_keep_token');
    await act('channel', 'discord').click();
    assert.equal(await field('delete_commands').count(), 0);
    assert.equal(await field('chart_hours').inputValue(), '6');
    await field('chart_hours').selectOption('24');
    assert.equal(await field('charts').isChecked(), false);
    await field('charts').check();
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await ready();
    assert.equal(api.commands('panel/channel-set').at(-1).config.charts, true);
    await act('channel', 'discord').click();
    assert.equal(await field('charts').isChecked(), true);
    assert.equal(await field('chart_hours').inputValue(), '24');
    assert.equal(api.commands('panel/channel-set').at(-1).config.chart_hours, 24);
    console.log('ok  browser_telegram_and_discord_default_to_six_hours_and_save_independently');
    await shot('discord-settings');
    await dismiss();
    console.log('ok  browser_discord_images_are_optional_and_delivery_details_keep_lines');

    await nav('updates');
    await by('[data-change=update-checks]').uncheck();
    // The check triggers a second request and replaces the whole view. Wait
    // for the new release data before reading labels or measuring the layout.
    await Promise.all([
      page.waitForResponse(
        (response) => response.url().endsWith('/panel/release') && response.ok(),
      ),
      act('check-release').click(),
    ]);
    await ready();
    assert.deepEqual(api.commands('panel/update-checks'), [{ enabled: false }]);
    assert.equal(api.commands('panel/check-release').length, 1);
    assert.equal(await by('[name=target][value=watch]').isDisabled(), true);
    assert.equal(await by('[name=target][value=watch]').isChecked(), false);
    assert.equal(await by('[name=target][value=local]').isChecked(), true);
    await by('.release-changes').first().filter({ hasText: 'Выбор способа установки' }).waitFor();
    assert.equal(await by('.release-history img').count(), 0);
    await shot('release-available');
    await page.setViewportSize({ width: 390, height: 844 });
    await by('.release-state').waitFor();
    const bounds = await by('.release-hero').evaluate((hero) => {
      const version = hero.querySelector('.release-versions strong').getBoundingClientRect();
      const state = hero.querySelector('.release-state').getBoundingClientRect();
      return {
        bottom: version.bottom,
        top: state.top,
        visible: version.height > 0 && state.height > 0,
      };
    });
    assert.ok(bounds.visible && bounds.top >= bounds.bottom, 'Release status overlaps the version');
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    await page.setViewportSize({ width: 1380, height: 910 });
    await by('[name=target][value=edge]').uncheck();
    await by('#update-count').filter({ hasText: '· 1' }).waitFor();
    await by('[name=target][value=edge]').check();
    // This fixture has exactly the installed and offered versions.
    // The full-history fixture also exercises additional, collapsed entries.
    assert.equal(await by('.release-history summary').count(), 0);
    assert.deepEqual(
      await by('.release-edition').evaluateAll((rows) =>
        rows.map((el) => el.dataset.releaseVersion),
      ),
      ['0.2.0', '0.1.0'],
    );
    await by('.release-edition[data-release-version="0.1.0"]')
      .getByText('Первая версия панели')
      .waitFor();
    assert.equal(api.commands('panel/start-release').length, 0);
    assert.equal(await act('plan-release').innerText(), 'Обновить до 0.2.0');
    await act('plan-release').click();
    await by('dialog').filter({ hasText: 'Панель и локальный агент → Edge' }).waitFor();
    await dismiss();
    assert.equal(api.commands('panel/start-release').length, 0);
    await act('plan-release').click();
    await confirm();
    await by('#view span.gold')
      .filter({ hasText: /^Обновление$/ })
      .waitFor();
    assert.deepEqual(api.commands('panel/start-release'), [
      { ids: ['local', 'edge'], version: '0.2.0' },
    ]);
    assert.equal(await act('plan-release').isDisabled(), true);
    // Polling observes the simulated failure without a second install request.
    await act('retry-upgrade').click();
    assert.equal(api.commands('panel/retry-release').length, 0);
    await confirm();
    await by('#view .good').filter({ hasText: 'Готово' }).first().waitFor();
    assert.equal(api.commands('panel/retry-release').length, 1);
    assert.deepEqual(api.commands('panel/retry-release')[0], {
      plan_id: 'managed-queue',
      generation: 3,
      step: 0,
      server: 'local',
      version: '0.2.0',
      track: 'installed',
    });
    await act('rollback-panel').click();
    await by('dialog')
      .filter({ hasText: 'права и расписания сохранятся' })
      .filter({ hasText: 'Отозванные ключи останутся недействительными' })
      .waitFor();
    await confirm();
    assert.equal(api.commands('panel/rollback-panel').length, 1);
    console.log('ok  browser_contract_rollout_order_observer_exclusion_retry_and_rollback');
    api.historicRollout();
    await nav('updates');
    await by('.release-state').filter({ hasText: 'Установлена последняя версия' }).waitFor();
    assert.equal(await by('.release-versions b').innerText(), '0.2.0');
    assert.doesNotMatch(await by('#view').innerText(), /Обновление (до |завершено · )0\.1\.6/);
    assert.equal(await act('plan-release').count(), 0);
    await shot('current-release');
    console.log('ok  browser_completed_old_plan_hidden_after_cli_upgrade');
    await nav('projects');
    api.setLan({
      wsl: true,
      address: '172.20.100.4:8731',
      alias: '192.168.11.32:8731',
      fingerprint: 'A'.repeat(64),
    });
    await nav('settings');
    await act('go', 'addresses').click();
    const net = by('.network-info');
    assert.equal(await net.locator('a').first().getAttribute('href'), 'https://172.20.100.4:8731');
    assert.equal(await net.locator('a').nth(1).getAttribute('href'), 'https://192.168.11.32:8731');
    assert.match(await net.innerText(), /Через проброс порта/);
    assert.doesNotMatch(await net.innerText(), /WSL|Windows|Ubuntu|PowerShell|netsh/i);
    assert.equal(await act('access-mode', 'direct').count(), 0);
    await page.setViewportSize({ width: 390, height: 840 });
    assert.ok(
      await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
    );
    await page.setViewportSize({ width: 1380, height: 910 });
    api.setLan(null);
    await nav('projects');
    console.log('ok  browser_lan_links_and_forwarded_alias_are_platform_neutral');

    await by('button.dName[data-id="site:dev"]').click();
    await act('redeploy', 'site:dev').click();
    await input('expose').check();
    await input('publish').fill('18080');
    await by('#deploy-form .port-status').filter({ hasText: '18080 занят' }).waitFor();
    await shot('port-conflict');
    await act('use-port', '8080').click();
    assert.equal(await input('publish').inputValue(), '8080');
    await by('#deploy-form .port-status .good').waitFor();
    const beforePreviews = api.commands('preview').length;
    const beforeChanges = api.commands('bind-domains').length;
    const saving = api.delayAddress();
    await by('#deploy-form button[type=submit]').filter({ hasText: 'Сохранить адреса' }).click();
    const finish = await saving;
    await by('#deploy-dock [data-state=running]').filter({ hasText: 'Сохраняем адреса' }).waitFor();
    await hits(true);
    await page.reload();
    await by('#save-status').filter({ hasText: 'ещё применяются' }).waitFor();
    assert.ok(await by('#deploy-form button[type=submit]').isDisabled());
    api.firewall({ target: 'site:dev', ports: [8080] });
    finish();
    await by('#deploy-dock [data-state=done]').filter({ hasText: 'Сохранён порт 8080' }).waitFor();
    await rules.filter({ hasText: '8080' }).waitFor();
    await page.keyboard.press('Escape');
    await rules.waitFor({ state: 'detached' });
    assert.ok(!api.commands('route-firewall').at(-1).confirmation);
    api.firewall(null);
    await by('.projectHeader a[href="http://192.168.10.13:8080"]').waitFor();
    assert.equal(api.commands('bind-domains').length, beforeChanges + 1);
    assert.equal(api.commands('preview').length, beforePreviews);
    assert.equal(api.commands('deploy').length, 0);
    await act('dismiss-task').click();
    api.jobs.splice(0);
    console.log('ok  port_only_edit_survives_reload_without_compose_preview_or_duplicate_deploy');

    await nav('services');
    const mailer = 'docker:mailer';
    await act('service-menu', mailer).click();
    assert.equal(await act('service-power', mailer).count(), 0);
    await act('service-config', mailer).click();
    await field('access').selectOption('manage');
    await submit();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await ready();
    await act('service-menu', mailer).click();
    await act('service-power', mailer).click();
    await confirm();
    await by('[data-service="docker:mailer"]').filter({ hasText: 'Завершён' }).waitFor();
    await act('service-menu', mailer).click();
    await act('service-power', mailer).click();
    await confirm();
    await by('[data-service="docker:mailer"]').filter({ hasText: 'Запущен' }).waitFor();
    await act('service-menu', mailer).click();
    await act('check-container', mailer).click();
    await by('#version-review').waitFor();
    assert.equal(await by('.version-row').count(), 1);
    await dismiss();
    await act('service-menu', mailer).click();
    await act('check-stack', mailer).click();
    await by('#version-review').filter({ hasText: 'worker' }).waitFor();
    await shot('compose-update');
    assert.equal(await by('.version-row').count(), 2);
    assert.equal(api.commands('service-control').filter((c) => c.action === 'update').length, 0);
    await act('apply-version').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await ready();
    assert.equal(api.commands('service-control').at(-1).check, 'all-checked');
    assert.equal(api.commands('service-control').at(-1).project, true);
    for (const button of await by('#deploy-dock [data-action=dismiss-task]').all())
      await button.click();
    console.log('ok  browser_managed_external_lifecycle_and_separate_compose_update_review');

    await nav('overview');
    await hits(true);
    await Promise.all([
      page.waitForResponse((response) => response.url().endsWith('/stream') && response.ok()),
      page.reload(),
    ]);
    await by('.hero').waitFor();
    assert.equal(await by('#connection').isVisible(), false);
    api.offline(true);
    await nav('services');
    assert.equal(await by('#connection').isVisible(), false);
    await by('#connection').filter({ hasText: 'Связь с сервером потеряна' }).waitFor();
    api.offline(false);
    await by('#connection').waitFor({ state: 'hidden' });
    console.log('ok  reload_suppresses_transient_stream_failure_but_real_outage_recovers');
    await nav('projects');
    const job = {
      id: 'test-job',
      state: 'running',
      target: 'fresh:prod',
      method: 'docker',
      started: Math.floor(Date.now() / 1000),
    };
    api.jobs.push(job);
    await hits(true);
    await page.reload();
    await by('#deploy-dock [data-state=running]').waitFor();
    job.state = 'failed';
    job.message = 'Сборка остановлена';
    api.jobs.push({ ...job, id: 'older-job', target: 'old:prod' });
    await hits(true);
    await page.reload();
    await by('#deploy-dock [data-state=failed]').filter({ hasText: job.message }).waitFor();
    assert.equal(await by('#deploy-dock .task-notice').count(), 1);
    await act('jump-task', job.id).click();
    await by('#deploy-placeholder .bad').waitFor();
    assert.match(await by('#deploy-placeholder').innerText(), /Сборка остановлена/);
    await act('dismiss-task', job.id).click();
    await by('#deploy-dock').waitFor({ state: 'hidden' });
    assert.equal(api.commands('deploy').length, 0);
    console.log('ok  browser_completion_during_reload_restores_only_known_job_without_reposting');
    await nav('projects');
    await require('./template_controls.cjs')(page);
    api.enablePlacements();
    await nav('projects');
    await act('go', 'placement').click();
    await by('#placement-state').filter({ hasText: 'Здесь появятся' }).waitFor();
    await nav('projects');
    await act('go', 'deploy').click();
    await input('destination').waitFor();
    assert.equal(await input('destination').inputValue(), 'local');
    assert.equal(
      await input('destination')
        .locator('[value=watch]')
        .evaluate((el) => el.disabled),
      true,
    );
    await input('project').fill('weather');
    await input('source').fill('weather:one');
    await input('destination').selectOption('edge');
    await by('#target-zones select').waitFor();
    assert.equal(await input('source').inputValue(), 'weather:one');
    assert.equal(api.commands('panel/domain-catalog').at(-1).node, 'edge');
    await submit('#deploy-form');
    await by('[data-action=transfer]').waitFor();
    assert.equal(api.commands('deploy').length, 1);
    assert.equal(await by('.nodeSelect').inputValue(), 'edge');
    console.log('ok  browser_deploy_selected_remote_server_without_losing_draft');
    await nav('nodes');
    await act('switch-node', 'local').click();
    await by('.hero').waitFor();
    await nav('projects');
    await act('go', 'deploy').click();
    await input('project').fill('weather-batch');
    await input('source').fill('weather:both');
    const dock = by('#deploy-dock');
    await dock.locator('[data-state=done]').first().waitFor();
    const deployButton = by('#deploy-form [type=submit]');
    await deployButton.scrollIntoViewIfNeeded();
    const formBottom = await deployButton.evaluate((b) => b.getBoundingClientRect().bottom);
    assert((await dock.boundingBox()).y >= formBottom, 'Previous deployment covers the next form');
    await deployButton.click({ trial: true });
    await by('.also-deploy summary').click();
    assert.equal(await by('#deploy-form input[name=additional][value=watch]').isDisabled(), true);
    const anotherServer = by('#deploy-form [name=additional][value=edge]');
    await anotherServer.check();
    await deployButton.evaluate((button) => (button.textContent = 'Check selected servers'));
    await anotherServer.uncheck();
    assert.equal((await deployButton.innerText()).trim(), 'Развернуть');
    assert.equal(api.commands('panel/placement-review').length, 0);
    await anotherServer.check();
    await by('#registry-grants summary').click();
    await act('registry-connect', 'docker.io').click();
    await field('login').fill('reader');
    await field('secret').fill('one-time-test-only');
    const issued = api.commands('source-access').length;
    await submit();
    await by('[data-form=grant-save]').waitFor({ state: 'detached' });
    const grants = api.commands('source-access').slice(issued);
    assert.equal(grants.length, 2);
    assert.equal(grants[0].id, grants[1].id);
    await by('#deploy-form [type=submit]').filter({ hasText: 'Проверить серверы · 2' }).waitFor();
    await shot('group-editor');
    await submit('#deploy-form');
    await by('[data-form=start-placement]').waitFor();
    assert.deepEqual(api.commands('panel/placement-review').at(-1).targets, ['local', 'edge']);
    assert.equal(api.commands('panel/placement-start').length, 0);
    await shot('group-review');
    await submit();
    await by('#placement-state [data-state=running]').first().waitFor();
    const batch = api.commands('panel/placement-start').at(-1);
    assert.equal(batch.config.connections.registries['docker.io'], 'once-' + grants[0].id);
    assert(!JSON.stringify(batch).includes('one-time-test-only'));
    assert(
      !api
        .commands('source-access')
        .slice(issued)
        .some((v) => v.action === 'revoke'),
    );
    await hits(true);
    await page.reload();
    await by('[data-target=edge][data-state=failed]')
      .filter({ hasText: 'Порт занят на Edge' })
      .waitFor();
    await by('[data-target=local][data-state=done]').waitFor();
    assert.equal(api.commands('panel/placement-start').length, 1);
    await shot('group-results');
    await act('go', 'placement').click();
    await act('placement-detail').click();
    await act('open-placement', 'local').click();
    await by('[data-action=transfer]').waitFor();
    console.log('ok  browser_group_review_partial_failure_and_reload_do_not_duplicate_deploy');
    await act('transfer').click();
    await by('dialog [name=additional][value=edge]').check();
    await submit();
    assert.equal(api.commands('panel/placement-review').length, 1);
    await field('data_ready').check();
    await shot('transfer-confirm');
    await submit();
    await by('[data-form=start-placement]').waitFor();
    const move = api.commands('panel/placement-review').at(-1);
    assert.deepEqual(move, {
      source: 'local',
      instance: 'weather-batch:prod',
      mode: 'move',
      targets: ['edge'],
      data_ready: true,
    });
    await submit();
    await act('stop-source').waitFor();
    assert.equal(api.commands('panel/placement-stop').length, 0);
    assert.ok(!JSON.stringify(api.commands('panel/placement-start').at(-1)).includes('config'));
    await act('stop-source').click();
    await by('dialog [data-action=confirm]').waitFor();
    await dismiss();
    assert.equal(api.commands('panel/placement-stop').length, 0);
    await act('stop-source').click();
    await confirm();
    await by('#placement-state').filter({ hasText: 'Исходный инстанс остановлен' }).waitFor();
    assert.equal(api.commands('panel/placement-stop').length, 1);
    console.log('ok  browser_move_requires_data_confirmation_and_separate_source_stop');
    await nav('overview');
    let replaced = 0;
    page.on('request', (req) => {
      if (req.isNavigationRequest() && req.frame() === page.mainFrame()) replaced++;
    });
    await hits(true);
    api.upgrade('0.2.1');
    const heartbeat = () =>
      page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await Promise.all([page.waitForEvent('domcontentloaded'), heartbeat()]);
    await by('meta[name=arivo-release][content="0.2.1"]').waitFor({ state: 'attached' });
    assert.equal(replaced, 1);
    await nav('domains');
    await act('domain-tab', 'panel').click();
    const draft = field('domain', '[data-form=access-stage]');
    await draft.fill('do-not-lose.example.org');
    api.upgrade('0.2.2');
    await heartbeat();
    await by('#new-version').filter({ hasText: '0.2.2' }).waitFor();
    assert.equal(await draft.inputValue(), 'do-not-lose.example.org');
    assert.equal(replaced, 1);
    await hits(true);
    await by('#new-version button').click();
    await by('meta[name=arivo-release][content="0.2.2"]').waitFor({ state: 'attached' });
    assert.equal(replaced, 2);
    await by('[data-form=access-stage]').waitFor();
    assert.equal(await draft.inputValue(), '');
    assert.equal(await by('#new-version').isVisible(), false);
    console.log('ok  browser_upgrades_reload_clean_tabs_and_protect_dirty_forms');
    // Keep this document alive for a blocked navigation. Simultaneous build
    // notifications must not start a reload loop or overwrite a second draft.
    await page.evaluate(() => {
      window.reloadAttempts = 0;
      navigation.addEventListener('navigate', (event) => {
        if (event.navigationType === 'reload') {
          event.preventDefault();
          window.reloadAttempts++;
        }
      });
    });
    api.upgrade('0.2.3');
    await Promise.all([
      page.waitForResponse(
        (r) => r.url() === origin + '/healthz' && r.headers()['x-arivo-version'] === '0.2.3',
      ),
      heartbeat(),
    ]);
    await page.waitForFunction(() => window.reloadAttempts === 1);
    await draft.fill('blocked.example.org');
    await heartbeat();
    assert.equal(await page.evaluate(() => window.reloadAttempts), 1);
    assert.equal(await draft.inputValue(), 'blocked.example.org');
    assert.equal(replaced, 2);
    console.log('ok  browser_blocked_version_reload_does_not_repeat_or_lose_the_draft');
    api.check();
    await hits();
  });
  await require('./session_controls.cjs')(browser);
  await require('./domain_detach.cjs')(browser);
  await require('./instance_removal.cjs')(browser);
  await require('./lifecycle.cjs')(browser);
}
module.exports = run;
if (require.main === module) require('./ui_runner.cjs').main('controls');
