// Real browser -> installed panel -> Unix broker -> Docker, Compose and systemd.
// Uses only a temporary lab account created by the service checks.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { randomBytes } = require('node:crypto');
const { totp } = require('./otp.cjs');
async function run() {
  const hosted =
    process.env.GITHUB_ACTIONS === 'true' && process.env.RUNNER_ENVIRONMENT === 'github-hosted';
  if (!hosted && process.env.ARIVO_LAB_VM !== 'yes')
    throw Error('Requires a disposable Arivo installation');
  const cred = JSON.parse(
    fs
      .readFileSync(hosted ? path.join(process.env.RUNNER_TEMP, '.owner-fixture') : 0, 'utf8')
      .replace(/^\uFEFF/, ''),
  );
  const browser = await chromium.launch({ headless: true });
  const project = 'ui' + randomBytes(4).toString('hex');
  const page = await browser.newPage({ viewport: { width: 1366, height: 900 }, locale: 'ru-RU' });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.setDefaultTimeout(25000);
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '')).first();
  const input = (name) => by('#deploy-form [name="' + name + '"]');
  const nav = async (id) => {
    await by('#side [data-rail][data-id="' + id + '"]').click();
  };
  async function save(instance) {
    await by('#deploy-form button[type=submit]').click();
    await Promise.race([
      act('redeploy', project + ':' + instance).waitFor(),
      by('#deploy-form [role=alert]:not(:empty)')
        .waitFor()
        .then(async () => {
          throw Error('Deploy failed: ' + (await by('#deploy-form [role=alert]').textContent()));
        }),
    ]);
    await by('.projectHeader .status').filter({ hasText: 'Работает' }).waitFor();
  }
  async function stop(instance) {
    await act('stop', project + ':' + instance).click();
    await act('confirm').click();
    await act('start', project + ':' + instance).waitFor();
  }
  const shot = async (label) => {
    if (process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
  };
  try {
    await page.goto('http://127.0.0.1:8731');
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[name=password]').fill(cred.password);
    await by('[name=otp]').fill(totp(cred.secret));
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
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
      assert.equal(await by('dialog [name=restart]').isChecked(), false);
      await by('dialog button[type=submit]').click();
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await row
        .locator('[title="Запись истории включена"]')
        .waitFor({ state: enabled ? 'visible' : 'hidden' });
    }
    await monitor(true);
    await act('service-view', container).click();
    await by('#service-chart svg').waitFor();
    await act('service-metric', 'ram').click();
    await by('#service-chart svg[data-detail=ram]').waitFor();
    await nav('services');
    assert.equal(await search.inputValue(), 'weather-api');
    await monitor(false);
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
    await input('version').fill('1.0');
    await input('start').fill("while :; do echo 'INFO sample online'; /bin/busybox sleep 1; done");
    await input('env').fill('STATUS=active');
    await save('prod');
    assert.match(await by('#view').innerText(), /STATUS/);
    await act('project-logs', project + ':prod')
      .first()
      .click();
    await by('#log-window .line').filter({ hasText: 'sample online' }).first().waitFor();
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
    assert.equal(await input('method').inputValue(), 'docker');
    assert.equal(await input('env').inputValue(), '');
    await input('method').selectOption('compose');
    await input('source').fill('example.yaml');
    await input('service').fill('web');
    await act('preview').click();
    await by('#map-preview').filter({ hasText: 'Снять публикацию' }).waitFor();
    await save('test');
    console.log('ok  browser_compose_fork_has_port_preview_and_no_inherited_secrets');
    await act('fork').click();
    await input('instance').fill('nightly');
    await input('method').selectOption('systemd');
    await input('source').fill('worker');
    await input('start').fill('');
    await save('nightly');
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
    await page.mouse.move(400, 90);
    await by('#toast.show').waitFor({ state: 'hidden' });
    await shot('live-overview');
    for (const instance of ['nightly', 'test', 'prod']) {
      await nav('projects');
      await by('button.dName[data-id="' + project + ':' + instance + '"]').click();
      await stop(instance);
      if (instance !== 'prod') {
        await act('remove', project + ':' + instance).click();
        await act('confirm').click();
        await by('button.dName[data-id="' + project + ':prod"]').waitFor();
        assert.equal(
          await by('button.dName[data-id="' + project + ':' + instance + '"]').count(),
          0,
        );
      }
    }
    assert.deepEqual(errors, []);
    console.log('ok  browser_stop_and_remove_child_keep_parent');
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(e.message.slice(0, 480));
  process.exitCode = 1;
});
