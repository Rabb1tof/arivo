// Real browser -> installed panel -> Unix broker -> Docker, Compose and systemd.
// Uses only a temporary lab account created by the service checks.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { randomBytes } = require('node:crypto');
const { installedOtp } = require('./otp.cjs');
const { captureScreen, failureEvidence } = require('./ui_runner.cjs');
async function run() {
  const hosted =
    process.env.GITHUB_ACTIONS === 'true' && process.env.RUNNER_ENVIRONMENT === 'github-hosted';
  if (!hosted && process.env.ARIVO_LAB_VM !== 'yes')
    throw Error('Requires a disposable Arivo installation');
  const origin = hosted ? 'http://127.0.0.1:8731' : process.env.ARIVO_LAB_URL;
  if (!hosted && !/^http:\/\/127\.0\.0\.1:1873[1-9]$/.test(origin))
    throw Error('Expected a dedicated loopback tunnel to a disposable VM');
  const cred = JSON.parse(
    fs
      .readFileSync(hosted ? path.join(process.env.RUNNER_TEMP, '.owner-fixture') : 0, 'utf8')
      .replace(/^\uFEFF/, ''),
  );
  const browser = await chromium.launch({ headless: true });
  const project = 'ui' + randomBytes(4).toString('hex');
  const page = await browser.newPage({ viewport: { width: 1366, height: 900 }, locale: 'ru-RU' });
  const saveCoverage = await require('./ui_coverage.cjs').startCoverage(page, 'installed');
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.setDefaultTimeout(25000);
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '')).first();
  const input = (name) => by('#deploy-form [name="' + name + '"]');
  const nav = async (id) => {
    await require('./navigate.cjs')(page, id);
  };
  async function saveLogs(pattern, expected) {
    await by('#save-logs').click();
    const form = by('[data-form=download-logs]');
    await form.locator('[name=lines]').selectOption('500');
    const [download] = await Promise.all([
      page.waitForEvent('download'),
      form.locator('button[type=submit]').click(),
    ]);
    assert.match(download.suggestedFilename(), pattern);
    const text = fs.readFileSync(await download.path(), 'utf8');
    assert.ok(expected.test(text), 'The exported log did not contain the expected test marker');
  }
  async function save(instance) {
    await by('#deploy-form button[type=submit]').click();
    const ready = act('redeploy', project + ':' + instance);
    const error = by('#deploy-form [role=alert]:not(:empty):visible');
    await ready.or(error).first().waitFor();
    if (await error.isVisible()) throw Error('Deploy failed: ' + (await error.textContent()));
    await by('.projectHeader .status').filter({ hasText: 'Работает' }).waitFor();
  }
  async function stop(instance) {
    await act('stop', project + ':' + instance).click();
    await act('confirm').click();
    try {
      await act('start', project + ':' + instance).waitFor();
    } catch (error) {
      const current = project + ':' + instance;
      console.error('Stop not reflected in card', {
        instance,
        stopAvailable: await act('stop', current).isVisible(),
        unknown: await act('reload-project').isVisible(),
        pending: await by('#deploy-dock [data-state=running]').count(),
        failed: await by('#deploy-dock [data-state=failed]').count(),
      });
      throw error;
    }
    if (instance === 'nightly')
      console.log('ok  stopped native unit has a verified state and offers Start');
  }
  const shot = (label) => captureScreen(page, label);
  try {
    await page.goto(origin);
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[name=password]').fill(cred.password);
    await by('[name=otp]').fill(await installedOtp(cred));
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
    await require('./draft_language.cjs')(page, 'ru');
    await require('./first_choice.cjs')(page);
    await nav('settings');
    await act('go', 'addresses').click();
    await act('lan-toggle', 'on').click();
    await page.keyboard.press('Escape');
    await act('lan-toggle', 'on').click();
    await act('confirm').click();
    await act('lan-toggle', 'off').waitFor();
    await by('.network-info a[href="/lan-ca.crt"]').waitFor();
    const [download] = await Promise.all([
      page.waitForEvent('download'),
      by('a[href="/lan-ca.crt"]').click(),
    ]);
    assert.equal(download.suggestedFilename(), 'arivo-lan-ca.crt');
    const cert = fs.readFileSync(await download.path(), 'utf8');
    assert.ok(cert.includes('BEGIN CERTIFICATE') && !cert.includes('PRIVATE'));
    await by('details.lan-alias summary').click();
    await by('[data-form=lan-alias] [name=host]').fill('192.168.201.23');
    await by('[data-form=lan-alias] button[type=submit]').click();
    await by(
      '.network-info a[href="https://192.168.201.23:' + new URL(origin).port + '"]',
    ).waitFor();
    await act('lan-toggle', 'off').click();
    await act('confirm').click();
    await act('lan-toggle', 'on').waitFor();
    console.log('ok  browser_lan_toggle_download_and_alias');
    if (process.env.ARIVO_EXAMPLES) {
      // The fixture uses a real HTTPS Git backend and two isolated Compose files.
      const source = process.env.ARIVO_EXAMPLES;
      await nav('projects');
      await act('go', 'deploy').click();
      await input('project').fill('store-' + project);
      await act('source-kind', 'git').click();
      await input('repo').fill(source + '/portal.git');
      await act('detect').click();
      await input('compose.POSTGRES_PASSWORD').waitFor();
      assert.equal(await input('source').inputValue(), 'docker-compose.registry.yml');
      assert.equal(await input('service').inputValue(), 'frontend');
      assert.equal(await input('port').inputValue(), '80');
      assert.equal(await input('compose.POSTGRES_DB').inputValue(), 'demo');
      assert.equal(await input('compose.JWT_SECRET').inputValue(), '');
      await input('domains').fill('store-' + project + '.test');
      assert.equal(
        await input('compose.PUBLIC_URL').inputValue(),
        'https://store-' + project + '.test',
      );
      await act('change-detected').click();
      await input('service').selectOption('api');
      assert.equal(await input('port').inputValue(), '5000');
      assert.equal(await input('paths').inputValue(), '');
      await input('service').selectOption('frontend');
      await act('change-detected').click();
      await act('compose-generate', 'JWT_SECRET').click();
      await act('compose-generate', 'POSTGRES_PASSWORD').click();
      assert.equal((await input('compose.JWT_SECRET').inputValue()).length, 64);
      await act('compose-show', 'JWT_SECRET').click();
      assert.equal(await input('compose.JWT_SECRET').getAttribute('type'), 'text');
      await act('compose-show', 'JWT_SECRET').click();
      await by('#deploy-form button[type=submit]').click();
      await by('#map-preview')
        .filter({ hasText: 'store-' + project + '.test/api' })
        .waitFor();
      const previewText = await by('#map-preview').innerText();
      assert.ok(previewText.includes('/hubs'));
      assert.ok(!previewText.includes(await input('compose.JWT_SECRET').inputValue()));
      assert.equal(await by('#deploy-dock [data-state=running]').count(), 0);
      await page.setViewportSize({ width: 390, height: 844 });
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
      );
      await page.setViewportSize({ width: 1366, height: 900 });
      await shot('compose-preview');
      console.log('ok  browser_registry_compose_proposes_frontend_api_and_public_url');
      await input('repo').fill(source + '/collector.git');
      assert.equal(await input('compose.JWT_SECRET').count(), 0);
      assert.equal(await input('paths').inputValue(), '');
      assert.equal(await by('#map-preview').innerText(), '');
      await input('project').fill('single-' + project);
      await input('domains').clear();
      await act('detect').click();
      await input('compose.SAMPLE_PASSWORD').waitFor();
      assert.equal(await input('service').inputValue(), 'collector');
      assert.equal(await input('port').inputValue(), '8080');
      assert.equal(await input('paths').inputValue(), '');
      await by('#deploy-form button[type=submit]').click();
      await by('#deploy-form [role=alert]').filter({ hasText: 'SAMPLE_PASSWORD' }).waitFor();
      await input('compose.SAMPLE_PASSWORD').fill(randomBytes(24).toString('hex'));
      await act('editor-mode', 'pro').click();
      await act('editor-mode', 'simple').click();
      assert.equal((await input('compose.SAMPLE_PASSWORD').inputValue()).length, 48);
      const [previewResponse] = await Promise.all([
        page.waitForResponse((response) => response.url().endsWith('/preview')),
        by('#deploy-form button[type=submit]').click(),
      ]);
      const { build_review: checkedBuild, revision: checkedCommit } = await previewResponse.json();
      assert.match(checkedCommit, /^[a-f0-9]{40}$/);
      assert.match(checkedBuild, /^[a-f0-9]{64}$/);
      await by('#map-preview').filter({ hasText: 'Сборка и запуск' }).waitFor();
      const [launch] = await Promise.all([
        page.waitForRequest((req) => req.url().endsWith('/deploy')),
        by('#deploy-form button[type=submit]').filter({ hasText: 'Подтвердить запуск' }).click(),
      ]);
      assert.equal(launch.postDataJSON().reviewed_builds, checkedBuild);
      assert.equal(launch.postDataJSON().placement_revision, checkedCommit);
      assert.equal(launch.postDataJSON().manual_create, true);
      const id = 'single-' + project + ':prod';
      await act('redeploy', id).waitFor();
      await by('.projectHeader .status').filter({ hasText: 'Работает' }).waitFor();
      assert.equal(await by('.projectHeader .service-link').count(), 0);
      const publishPort = process.env.ARIVO_TEST_PORT;
      assert.match(publishPort, /^\d+$/);
      await act('publish-port', id).click();
      const publication = by('[data-form=publication]');
      assert.equal(await publication.locator('[name=publish]').inputValue(), '8080');
      await publication.locator('[name=publish]').fill(new URL(origin).port);
      await publication.locator('button[type=submit]').click();
      await publication
        .locator('[role=alert]')
        .filter({ hasText: new URL(origin).port })
        .waitFor();
      await publication.locator('[name=publish]').fill(publishPort);
      const admission = page.waitForResponse((r) => r.url().endsWith('/bind-domains') && r.ok());
      const [published, completed] = await Promise.all([
        admission,
        page.waitForResponse(async (r) => {
          if (!r.url().endsWith('/project-result') || !r.ok()) return false;
          const submitted = (await admission).request().postDataJSON();
          return (
            r.request().postDataJSON().id === submitted.request_id &&
            (await r.json()).state !== 'running'
          );
        }),
        publication.locator('button[type=submit]').click(),
      ]);
      const requestId = published.request().postDataJSON().request_id;
      assert.deepEqual(await published.json(), { accepted: true, request_id: requestId });
      const outcome = await completed.json();
      assert.equal(outcome.state, 'done');
      const publishedApp = outcome.result;
      assert.equal(publishedApp.id, id);
      assert.equal(publishedApp.publish, Number(publishPort));
      const serviceLink = by('.projectHeader .service-link');
      const appUrl = 'http://' + publishedApp.server_ip + ':' + publishPort;
      assert.notEqual(new URL(appUrl).hostname, publishedApp.runtime.endpoint.split(':')[0]);
      assert.equal(await serviceLink.getAttribute('href'), appUrl);
      if (!hosted) {
        // The private guest is reachable from the host only through the lab's
        // loopback tunnel. Forward to the real listener, without mocking HTTP.
        await page.context().route(appUrl + '/**', (route) =>
          route.continue({
            url: route
              .request()
              .url()
              .replace(appUrl, 'http://127.0.0.1:' + publishPort),
          }),
        );
      }
      const [servicePage] = await Promise.all([page.waitForEvent('popup'), serviceLink.click()]);
      await servicePage.locator('body').filter({ hasText: 'collector-ready' }).waitFor();
      assert.equal(await servicePage.evaluate(() => window.opener), null);
      await servicePage.close();
      await shot('published-project');
      await by('.projectTabs [data-action=branches]').click();
      const row = by('.deployment').filter({
        has: by('[data-action=project][data-id="' + id + '"]'),
      });
      assert.equal(await row.locator('.dName small').innerText(), appUrl);
      assert.equal(await row.locator('.service-link').getAttribute('href'), appUrl);
      assert.ok(!(await row.innerText()).includes(publishedApp.runtime.endpoint));
      await shot('instance-address');
      await row.locator('.dName').click();
      await act('edit-variables', id).waitFor();
      console.log('ok  instance_row_matches_service_link_without_docker_address');
      await page.setViewportSize({ width: 390, height: 844 });
      assert.ok(await serviceLink.isVisible());
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
      );
      await shot('published-phone');
      await page.setViewportSize({ width: 1366, height: 900 });
      console.log('ok  browser_publish_running_compose_and_open_service_in_new_tab');
      await act('edit-variables', id).click();
      const variable = 'SAMPLE_PASSWORD';
      const saved = input('variable.' + variable);
      assert.equal(await saved.inputValue(), '');
      await act('var-remove', variable).click();
      await by('.saved-var .bad').filter({ hasText: 'удалена' }).waitFor();
      await act('var-undo', variable).click();
      await act('var-edit', variable).click();
      assert.equal(await saved.getAttribute('type'), 'password');
      await act('var-show', variable).click();
      assert.equal(await saved.getAttribute('type'), 'text');
      await act('var-show', variable).click();
      await saved.fill(randomBytes(24).toString('hex'));
      await input('env').fill('CUSTOM_FLAG=enabled');
      await shot('edit-variables');
      await page.setViewportSize({ width: 390, height: 844 });
      await saved.scrollIntoViewIfNeeded();
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
      );
      await shot('variables-phone');
      await page.setViewportSize({ width: 1366, height: 900 });
      await act('preview').click();
      await by('#map-preview')
        .filter({ hasText: 'IP:' + publishPort })
        .waitFor();
      assert.equal(await input('compose.' + variable).count(), 0);
      await by('#deploy-form button[type=submit]').click();
      await by('.instance-vars').filter({ hasText: 'CUSTOM_FLAG' }).waitFor();
      await act('edit-variables', id).click();
      await act('var-remove', 'CUSTOM_FLAG').click();
      await act('preview').click();
      await by('#map-preview')
        .filter({ hasText: 'IP:' + publishPort })
        .waitFor();
      await by('#deploy-form button[type=submit]').click();
      await by('.instance-vars').filter({ hasText: variable }).waitFor();
      assert.doesNotMatch(await by('.instance-vars').innerText(), /CUSTOM_FLAG/);
      assert.equal(await serviceLink.getAttribute('href'), appUrl);
      console.log('ok  browser_saved_variable_edit_undo_add_and_delete_preserve_publication');
      const completedTasks = by('#deploy-dock [data-action=dismiss-task]');
      for (let left = await completedTasks.count(); left > 0; left--) {
        await completedTasks.first().click();
      }
      assert.equal(await completedTasks.count(), 0);
      await act('update-git', id).click();
      const [update] = await Promise.all([
        page.waitForRequest((req) => req.url().endsWith('/deploy')),
        act('confirm').click(),
      ]);
      assert.equal(update.postDataJSON().update_id, id);
      assert.equal(update.postDataJSON().config, undefined);
      await by('#deploy-dock [data-state=done]').filter({ hasText: id }).first().waitFor();
      // The task feed can finish before the project has reloaded. Confirm
      // the new card is ready, not a stale action from the previous release.
      await by('#view[aria-busy]').waitFor({ state: 'detached' });
      await by('#view:not([aria-busy]) [data-action=unpublish-port]').first().waitFor();
      console.log('ok  installed_git_update_returns_to_idle_project_card');
      await act('unpublish-port', id).click();
      await act('confirm').click();
      await serviceLink.waitFor({ state: 'detached' });
      await act('redeploy', id).click();
      await input('expose').check();
      await input('publish').fill(new URL(origin).port);
      await by('.port-status .bad')
        .filter({ hasText: new URL(origin).port })
        .waitFor();
      await input('publish').fill(publishPort);
      await by('.port-status .good').waitFor();
      const observed = [];
      const capture = (req) => observed.push(new URL(req.url()).pathname.split('/').at(-1));
      page.on('request', capture);
      await by('#deploy-form [type=submit]').filter({ hasText: 'Сохранить адреса' }).click();
      await serviceLink.waitFor();
      page.off('request', capture);
      assert.equal(await serviceLink.getAttribute('href'), appUrl);
      assert.equal(observed.filter((x) => x === 'bind-domains').length, 1);
      assert.equal(observed.filter((x) => ['deploy', 'preview'].includes(x)).length, 0);
      await act('check-project', id).click();
      await by('#version-review').filter({ hasText: 'последнем коммите' }).waitFor();
      assert.equal(await act('apply-version').count(), 0);
      await page.keyboard.press('Escape');
      console.log('ok  installed_editor_updates_port_without_rebuild_and_checks_git_head');
      await act('auto-git', id).click();
      const current = by('[data-form=rule]');
      await current.locator('[name=mode]').selectOption('existing');
      assert.equal(await current.locator('[name=watch-prod]').isChecked(), true);
      assert.equal(await current.locator('[name=create]').isVisible(), false);
      await shot('one-instance');
      await current.locator('[name=watch-prod]').uncheck();
      await current.locator('button[type=submit]').click();
      await current.locator('[role=alert]').filter({ hasText: 'хотя бы один инстанс' }).waitFor();
      await current.locator('[name=watch-prod]').check();
      await current.locator('button[type=submit]').click();
      await by('dialog .domainExample code').nth(1).waitFor();
      await page.keyboard.press('Escape');
      await current.locator('.domainExample code').waitFor();
      assert.equal(await current.locator('[name=mode]').inputValue(), 'existing');
      assert.equal(await current.locator('.domainExample code').count(), 1);
      console.log('ok  browser_manual_git_update_and_existing_only_autodeploy_without_creation');
      await by('.projectTabs [data-action=project]').click();
      await act('unpublish-port', id).click();
      await act('confirm').click();
      await serviceLink.waitFor({ state: 'detached' });
      await act('stop', id).click();
      await act('confirm').click();
      await act('start', id).waitFor();
      console.log('ok  browser_single_service_detect_and_deploy_with_required_secret');
    }
    await nav('journal');
    await by('#log-window .line').first().waitFor();
    await by('#pauseBtn').click();
    await by('#live').filter({ hasText: 'Пауза' }).waitFor();
    await by('#log-search').fill('absent-' + project);
    await page.waitForFunction(() => !document.querySelector('#log-window .line'));
    await saveLogs(/server-journal-.*\.log$/, /\S/);
    await by('#log-search').clear();
    await by('#log-window .line').first().waitFor();
    console.log('ok  browser_server_journal_without_selected_unit');
    await act('go', 'panel-logs').click();
    await by('#view').filter({ hasText: 'Панель Arivo' }).waitFor();
    await saveLogs(/panel-arivo-.*\.log$/, /arivo/i);
    console.log('ok  browser_export_panel_and_boot_logs_without_live_filter');
    await nav('services');
    const search = by('#service-query');
    await search.fill('weather-api');
    const container = 'docker:weather-api';
    const row = by('[data-service="' + container + '"]');
    await row.waitFor();
    async function monitor(enabled) {
      await act('service-menu', container).click();
      await act('service-config', container).click();
      await by('dialog [name=monitor]').setChecked(enabled);
      assert.equal(await by('dialog [name=access]').inputValue(), 'view');
      await by('dialog button[type=submit]').click();
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await row
        .locator('[aria-label="Запись истории включена"]')
        .waitFor({ state: enabled ? 'visible' : 'hidden' });
    }
    await row.locator('[data-value=ram]').filter({ hasText: /[0-9]/ }).waitFor();
    await row.locator('[data-value=cpu]').filter({ hasText: /%/ }).waitFor();
    assert.equal(await row.locator('[aria-label="Запись истории включена"]').count(), 0);
    console.log('ok  browser_live_metrics_for_unselected_container');
    await monitor(true);
    await act('service-view', container).click();
    await by('#service-chart svg[data-detail]').waitFor();
    await by('#service-chart [data-action=chart-events]').waitFor();
    await act('service-metric', 'ram').click();
    await by('#service-chart svg[data-detail=ram]').waitFor();
    await act('service-metric', 'rd').click();
    const diskChart = by('#service-chart svg.samplePlot[data-detail=rd]');
    await diskChart.waitFor();
    await diskChart.hover();
    await by('#arivoSample').filter({ hasText: 'Чтение' }).waitFor();
    await nav('services');
    assert.equal(await search.inputValue(), 'weather-api');
    await monitor(false);
    await act('service-menu', container).click();
    await act('show-logs', container).click();
    await by('#log-window .line').filter({ hasText: 'gauge online' }).first().waitFor();
    await by('#log-level').selectOption('ERROR');
    assert.equal(await by('#log-window .line').count(), 0);
    await saveLogs(/docker-weather-api-.*\.log$/, /gauge online/);
    await by('#log-level').selectOption('INFO');
    await by('#log-window .line').first().waitFor();
    await by('#bottom').click();
    await nav('services');
    await act('service-filter', 'docker').click();
    await row.waitFor();
    await act('service-filter', 'all').click();
    console.log('ok  browser_standalone_log_levels_and_service_filters');
    console.log('ok  browser_toggle_monitoring_without_granting_restart');
    if (hosted) {
      const { execFileSync } = require('node:child_process');
      const name = 'weather-' + randomBytes(5).toString('hex') + '.service';
      await search.fill(name);
      await by('#service-count').filter({ hasText: /^0$/ }).waitFor();
      execFileSync('sudo', [
        '-n',
        'systemd-run',
        '--collect',
        '--unit=' + name,
        '--property=DynamicUser=yes',
        '/bin/sleep',
        '90',
      ]);
      try {
        await by('[data-service="systemd:' + name + '"]').waitFor();
        assert.equal(await search.inputValue(), name);
        console.log('ok  browser_open_list_discovers_new_unit_and_preserves_filter');
      } finally {
        execFileSync('sudo', ['-n', 'systemctl', 'stop', name]);
      }
    }
    await search.clear();
    await nav('cleanup');
    await act('cleanup-config').click();
    await by('dialog [name=mode]').selectOption('report');
    await by('dialog [name=weekday]').selectOption('3');
    await by('dialog [name=at]').fill('03:42');
    await by('dialog button[type=submit]').click();
    await by('#view').filter({ hasText: 'Среда · 03:42' }).waitFor();
    await act('preview-clean').click();
    await by('dialog[open]').filter({ hasText: 'Предпросмотр очистки' }).waitFor();
    assert.equal(await act('remove-files').count(), 0);
    await page.keyboard.press('Escape');
    await act('cleanup-config').click();
    await by('dialog [name=mode]').selectOption('off');
    await by('dialog button[type=submit]').click();
    await by('#view h3').filter({ hasText: 'Выключена' }).waitFor();
    console.log('ok  browser_cleanup_schedule_report_has_no_delete_action');
    await nav('projects');
    await act('go', 'deploy').click();
    await input('project').fill(project);
    await input('source').fill('arivo-test:local');
    await act('editor-mode', 'pro').click();
    await input('version').fill('1.0');
    await input('start').fill(
      "trap 'exit 0' TERM; while :; do echo 'INFO sample online <strong>plain text</strong>'; /bin/busybox sleep 1; done",
    );
    await input('env').fill('STATUS=active');
    await save('prod');
    assert.match(await by('#view').innerText(), /STATUS/);
    await act('release-history', project + ':prod').click();
    const releaseEvent = by('#timeline-list .audit-row').filter({
      hasText: project + ':prod · Развёрнута версия 1.0',
    });
    await releaseEvent.waitFor();
    assert.equal(
      await by('[data-form=timeline-filter] [name=target]').inputValue(),
      project + ':prod',
    );
    assert.match(await releaseEvent.locator('.audit-meta').innerText(), /owner|Владелец/);
    assert.match(await releaseEvent.locator('.audit-time').innerText(), /Выполнено/);
    await releaseEvent.locator('summary').filter({ hasText: 'Что изменилось' }).click();
    assert.match(await releaseEvent.innerText(), /Версия.*1\.0/);
    await act('project', project + ':prod').click();
    await act('project-metrics', project + ':prod')
      .first()
      .click();
    await by('#project-chart svg[data-detail]').waitFor();
    await by('#project-chart [data-action=chart-events]').waitFor();
    await act('app-metric', 'ram').click();
    await by('#project-chart svg[data-detail=ram]').waitFor();
    console.log('ok  browser_instance_history_and_memory_graph');
    await act('project-logs', project + ':prod')
      .first()
      .click();
    await by('#log-window .line').filter({ hasText: 'sample online' }).first().waitFor();
    await saveLogs(/\.log$/, /sample online/);
    console.log('ok  browser_download_instance_and_external_container_logs');
    assert.equal(await by('#log-window strong').count(), 0);
    assert.ok((await by('#log-window').innerText()).includes('<strong>plain text</strong>'));
    await by('#pauseBtn').click();
    await by('#live').filter({ hasText: 'Пауза' }).waitFor();
    await by('#log-search').fill('missing line');
    await page.waitForFunction(() => document.querySelectorAll('#log-window .line').length === 0);
    await by('#log-search').fill('sample');
    await by('#pauseBtn').click();
    await by('#log-window .line').filter({ hasText: 'sample online' }).first().waitFor();
    await shot('live-logs');
    console.log('ok  browser_real_docker_deploy_log_pause_filter_resume');
    await act('project', project + ':prod').click();
    await act('fork').click();
    await input('instance').waitFor();
    await act('editor-mode', 'pro').click();
    assert.equal(await input('method').inputValue(), 'docker');
    assert.equal(await input('env').inputValue(), '');
    await act('source-kind', 'compose').click();
    await input('source').fill('example.yaml');
    await input('service').fill('web');
    await input('port').fill('8900');
    await act('preview').click();
    await by('#map-preview').filter({ hasText: 'Снять публикацию' }).waitFor();
    await save('test');
    console.log('ok  browser_compose_fork_has_port_preview_and_no_inherited_secrets');
    const host = project + '.arivo.test';
    await nav('domains');
    await act('bind').click();
    await by('dialog [name=id]').selectOption(project + ':test');
    await by('dialog [name=host]').fill(host);
    await by('dialog button[type=submit]').click();
    await act('edit-domain', host).waitFor();
    await act('edit-domain', host).click();
    assert.equal(await by('dialog [name=host]').inputValue(), host);
    assert.equal(await by('dialog [name=id]').inputValue(), project + ':test');
    await page.keyboard.press('Escape');
    const aliases = ['first.' + host, 'second.' + host];
    await act('add-domains').click();
    await by('dialog [name=names]').fill(aliases.join('\n'));
    await by('dialog [name=target]').selectOption(project + ':test');
    await by('dialog button[type=submit]').click();
    await act('edit-domain', aliases[1]).waitFor();
    await act('verify-domain', aliases[0]).click();
    const certificate = by('[data-host="' + aliases[0] + '"] .check-result');
    await certificate
      .filter({ hasText: /Сертификат на сервере действителен · HTTPS · HTTP [234]\d\d/ })
      .waitFor();
    await certificate.locator('[data-action=help]').click();
    assert.ok((await by('.help-popup[role=tooltip]').innerText()).includes(aliases[0]));
    await page.keyboard.press('Escape');
    await act('edit-domain', host).click();
    assert.equal(await by('dialog [name=host]').inputValue(), host);
    assert.deepEqual(
      await by('dialog [name=alias]').evaluateAll((inputs) => inputs.map((i) => i.value)),
      aliases,
    );
    await page.keyboard.press('Escape');
    await shot('installed-domains');
    for (const address of [...aliases, host]) {
      await act('unlink', address).click();
      await act('confirm').click();
      await act('edit-domain', address).waitFor({ state: 'detached' });
    }
    await act('domain-tab', 'free').click();
    for (const alias of [host, ...aliases]) await act('assign-name', alias).waitFor();
    console.log('ok  installed_browser_assigns_two_aliases_checks_caddy_and_returns_them_to_pool');
    await nav('projects');
    await by('button.dName[data-id="' + project + ':test"]').click();
    await act('edit-project', project + ':test')
      .first()
      .click();
    await input('method').waitFor();
    assert.equal(await input('method').isDisabled(), true);
    assert.equal(await input('method').inputValue(), 'compose');
    assert.equal(await input('domains').inputValue(), '');
    await act('project', project + ':test').click();
    await act('fork').waitFor();
    console.log('ok  browser_attach_edit_and_detach_local_test_domain');
    await act('fork').click();
    await act('editor-mode', 'pro').click();
    await input('instance').fill('nightly');
    await input('port').fill('');
    await act('source-kind', 'systemd').click();
    await input('source').fill('worker');
    await input('start').fill('');
    // The standalone remote lab has no shared filesystem with this browser.
    const hold = process.env.ARIVO_BUILD_HOLD;
    if (hosted) assert.ok(hold && process.env.ARIVO_BUILD_COMMAND);
    await input('build').fill(hold ? process.env.ARIVO_BUILD_COMMAND : 'sleep 12');
    await act('editor-mode', 'simple').click();
    let launches = 0;
    page.on('request', (req) => {
      if (req.url().endsWith('/deploy')) launches++;
    });
    const submitJob = by('#deploy-form button[type=submit]');
    await submitJob.click();
    await by('#deploy-dock [data-state=running]')
      .filter({ hasText: project + ':nightly' })
      .waitFor();
    assert.equal(await submitJob.isDisabled(), true);
    await nav('settings');
    await by('#deploy-dock [data-state=running]').waitFor();
    await nav('projects');
    await by('.task-row')
      .filter({ hasText: project + ':nightly' })
      .waitFor();
    await by('#deploy-dock [data-state=running] .task-link').click();
    await by('#deploy-placeholder .task-badge').waitFor();
    await saveCoverage(true);
    await page.reload();
    await by('#deploy-placeholder .task-badge').waitFor();
    await shot('deploying');
    if (hold) fs.unlinkSync(hold);
    await act('redeploy', project + ':nightly').waitFor();
    await by('#deploy-dock [data-state=done]')
      .filter({ hasText: project + ':nightly' })
      .waitFor();
    assert.equal(await by('#deploy-dock [data-state=done]').count(), 1);
    assert.equal(launches, 1);
    console.log('ok  browser_deployment_survives_navigation_and_refresh_once');
    for (const close of await by('#deploy-dock [data-action=dismiss-task]').all())
      await close.click();
    await act('redeploy', project + ':nightly').click();
    await input('build').fill('exit 1');
    await input('env').fill('PASSWORD=do-not-log-this-fixture');
    // Editing an existing service first opens the impact review. Only the
    // confirmation may start the intentionally failing build.
    const [review] = await Promise.all([
      page.waitForResponse((response) => response.url().endsWith('/preview')),
      submitJob.click(),
    ]);
    assert.equal(review.status(), 200);
    const { launch_guard: reviewed, launch_plan: plan } = await review.json();
    assert.equal(plan.instance, project + ':nightly');
    assert.match(reviewed.proof, /^[a-f0-9]{64}$/);
    const impact = by('#deploy-form[data-preview=confirmed] [data-launch-impact]');
    await impact.waitFor();
    assert.ok(!(await impact.innerText()).includes('do-not-log-this-fixture'));
    assert.equal(launches, 1);
    const [attempt] = await Promise.all([
      page.waitForRequest((request) => request.url().endsWith('/deploy')),
      submitJob.filter({ hasText: 'Подтвердить запуск' }).click(),
    ]);
    assert.deepEqual(attempt.postDataJSON().launch_guard, reviewed);
    assert.equal(launches, 2);
    const failed = by('#deploy-dock [data-state=failed]').filter({ hasText: project + ':nightly' });
    await failed.waitFor();
    assert.ok(!(await failed.innerText()).includes('do-not-log-this-fixture'));
    await failed.locator('.task-link').click();
    await by('.projectHeader .status').filter({ hasText: 'Работает' }).waitFor();
    await failed.locator('[data-action=dismiss-task]').click();
    console.log('ok  browser_failed_build_notifies_and_preserves_previous_instance');
    await act('branches').click();
    const rows = by('.deployment');
    await rows.nth(2).waitFor();
    assert.equal(await rows.count(), 3);
    const list = await rows.allTextContents();
    assert.ok(list.some((t) => t.includes('systemd') && t.includes('nightly')));
    assert.ok(list.some((t) => t.includes('Docker Compose') && t.includes('test')));
    assert.ok(list.some((t) => t.includes('Docker') && t.includes('prod')));
    await shot('instances');
    console.log('ok  browser_three_launch_methods_inside_one_project');
    await nav('overview');
    await by('.hero').waitFor();
    await page.setViewportSize({ width: 1366, height: 985 });
    await page.mouse.move(400, 90);
    await shot('live-overview');
    await page.setViewportSize({ width: 1366, height: 900 });
    await nav('projects');
    for (const instance of ['nightly', 'test', 'prod']) {
      await by('button.dName[data-id="' + project + ':' + instance + '"]').click();
      await stop(instance);
      if (instance !== 'prod') {
        const id = project + ':' + instance;
        await act('remove-instance', id).click();
        const form = by('#modal[open] [data-form=remove-instance]');
        await form.waitFor();
        const submit = form.locator('[type=submit]');
        assert.ok(await submit.isDisabled());
        assert.equal(await form.locator('[name=delete_data]:checked').count(), 0);
        const purge = instance === 'nightly';
        await form.locator('[name=delete_data][value=' + (purge ? 'purge' : 'keep') + ']').check();
        const [removal] = await Promise.all([
          page.waitForRequest((r) => r.url().endsWith('/remove-instance')),
          submit.click(),
        ]);
        assert.equal(removal.postDataJSON().id, id);
        assert.equal(removal.postDataJSON().delete_data, purge);
        await page.waitForURL(/#projects$/);
        await by('button.dName[data-id="' + project + ':prod"]').waitFor();
        assert.equal(
          await by('button.dName[data-id="' + project + ':' + instance + '"]').count(),
          0,
        );
      }
    }
    await nav('traffic');
    await by('#traffic-bars').waitFor();
    await by('#traffic-bars').hover();
    await by('#arivoSample').filter({ hasText: 'Исходящий' }).waitFor();
    await act('traffic-period', 'week').click();
    await by('[data-action=traffic-period][data-id=week][aria-pressed=true]').waitFor();
    await nav('security');
    await by('#source-select').selectOption('ssh');
    await by('#event-query').fill('no-such-source');
    await by('#security-list').filter({ hasText: 'Нет событий' }).waitFor();
    await by('#event-query').clear();
    await by('#source-select').selectOption('security');
    await by('#security-list .list-row').first().waitFor();
    await by('#event-query').fill('127.0.0.1');
    await by('#security-list .audit-row').filter({ hasText: 'Пароль и 2FA' }).first().waitFor();
    await page.mouse.move(400, 90);
    await shot('live-security');
    console.log('ok  browser_traffic_periods_and_security_source_filters');
    await nav('projects');
    // The split installation owns the Git project created and configured above.
    // The separate, manually prepared lab still supplies its own Git project.
    const gitProject = process.env.ARIVO_EXAMPLES
      ? act('branches', 'single-' + project + ':prod')
      : by('button[data-action=branches][data-id^="git"][data-id$=":prod"]').first();
    await gitProject.click();
    const rule = by('[data-form=rule]');
    await rule.waitFor();
    if (process.env.ARIVO_EXAMPLES)
      assert.equal(await rule.locator('select[name=mode]').inputValue(), 'existing');
    assert.equal(await rule.locator('input[name=rotate]').isChecked(), false);
    await rule.locator('select[name=mode]').selectOption('selected');
    await rule.locator('input[name=refs]').fill('dev');
    const create = rule.locator('input[name=create]');
    await create.check();
    await rule.locator('input[name=max]').fill('3');
    await create.uncheck();
    assert.equal(await rule.locator('input[name=max]').isVisible(), false);
    await rule.locator('input[name=watch-prod]').check();
    await rule.locator('button[type=submit]').click();
    await by('#toast').filter({ hasText: 'Правило сохранено' }).waitFor();
    await nav('projects');
    await gitProject.click();
    assert.equal(await rule.locator('select[name=mode]').inputValue(), 'selected');
    assert.equal(await create.isChecked(), false);
    assert.equal(await rule.locator('input[name=max]').isVisible(), false);
    assert.equal(await rule.locator('input[name=refs]').inputValue(), 'dev');
    assert.equal(await rule.locator('input[name=watch-prod]').isChecked(), true);
    assert.equal(await rule.locator('.domainExample code').count(), 1);
    console.log('ok  browser_edit_git_rule_zero_quota_no_secret_replay');
    assert.deepEqual(errors, []);
    await saveCoverage();
    console.log('ok  browser_stop_and_remove_child_keep_parent');
  } catch (error) {
    await failureEvidence(browser, 'installed');
    throw error;
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  const location = e.stack?.match(/installed_browser\.cjs:\d+:\d+/);
  if (location) console.error('Installed UI failure at', location[0]);
  console.error(e.message.slice(0, 480));
  process.exitCode = 1;
});
