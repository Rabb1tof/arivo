// Controlled package manager. Nothing is installed and no system service is started.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function packageLanguages(browser) {
  const page = await browser.newPage({ locale: 'de-DE', viewport: { width: 1440, height: 940 } });
  page.setDefaultTimeout(7500);
  const api = await fixture(page);
  const finish = await startCoverage(page, 'package-languages');
  const by = (s) => page.locator(s);
  const base = origin + '/api/v1/';
  const path = base + 'nodes/local/';
  const account = { owner: 'qa', language: 'en' };
  const calls = [],
    checks = [],
    errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const system = {
    kernel: '6.8.0',
    hostname: 'pkg-demo',
    boot: 'fixture-boot',
    checked: 1770000000,
  };
  const row = {
    id: 'app:amd64',
    name: 'app',
    arch: 'amd64',
    current: '1.0',
    version: '1.1',
    security: true,
    trusted: true,
    source: 'Ubuntu/noble',
  };
  const fail2ban = { ...row, name: 'fail2ban', id: 'fail2ban:amd64', current: '' };
  const plan = {
    system,
    transaction: 'preview-only',
    plan: 'fixture-plan',
    start: 1770000000,
    end: 1770003600,
    services: ['demo.service'],
    download: 1600,
    space: 11000,
    blocked: [],
  };
  await page.route(base + 'auth/status', (r) =>
    r.fulfill({ json: { registered: true, handoff: true, access_version: 6, session: account } }),
  );
  await page.route(base + 'auth/handoff', (r) =>
    r.fulfill({ json: { ...account, token: 'a'.repeat(43) } }),
  );
  await page.route(base + 'auth/language', (r) => {
    account.language = r.request().postDataJSON().language;
    return r.fulfill({ json: { language: account.language } });
  });
  await page.route(base + 'panel/inbox', (r) =>
    r.fulfill({ json: { unread: 0, decisions: 0, items: [] } }),
  );
  await page.route(path + 'package-*', (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    if (op === 'package-list')
      return r.fulfill({
        json: {
          system,
          manager: 'apt',
          window_result: {
            start: plan.start,
            message: 'not rendered',
            labels: { message: { key: 'server.package.window_done', args: {} } },
          },
          available: true,
          choices: [fail2ban],
          updates: [row, { ...row, held: true, name: 'held', id: 'held:amd64' }],
        },
      });
    if (op === 'package-install-plan' || op === 'package-upgrade-plan') {
      checks.push({ op, data });
      return r.fulfill({
        json: {
          ...plan,
          possible_reboot: true,
          changes: [op === 'package-install-plan' ? fail2ban : row],
        },
      });
    }
    calls.push({ op, data });
    return r.fulfill({ status: 400, json: { error: 'E_APT · <unsafe> demo.service' } });
  });
  const change = async (tag) => {
    await by('dialog [data-action=dialog-language]').click();
    await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
    await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
    await by('dialog [data-action=dialog-language]').click();
  };
  const size = async (tag) => {
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    assert(
      await by('dialog').evaluate(
        (el) =>
          el.scrollWidth <= el.clientWidth + 1 &&
          document.documentElement.scrollWidth <= innerWidth + 1,
      ),
      tag + ' · package plan at 200% text',
    );
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 390, height: 840 });
    await captureScreen(page, 'package-plan-' + tag);
    await page.setViewportSize({ width: 1440, height: 940 });
  };
  const approve = by('dialog [data-form=os-approve] [type=submit]');
  try {
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('fixture');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await page.goto(origin + '/#components/install');
    await by('[data-action=install-preview][data-id=fail2ban]').click();
    await approve.waitFor();
    for (const [tag, warn] of [
      ['de', 'SSH-Schutz'],
      ['ru', 'Защита SSH'],
      ['en', 'SSH protection'],
    ]) {
      await change(tag);
      const warning = await by('dialog p.gold').innerText();
      assert(warning.includes(warn) && warning.includes('22') && warning.includes('Fail2ban'));
      assert.equal(checks.length, 1);
      assert.equal(calls.length, 0);
    }
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await page.goto(origin + '/#updates/system');
    for (const [tag, failure] of [
      ['de', 'Vorgang konnte nicht abgeschlossen werden'],
      ['ru', 'Не удалось завершить операцию'],
      ['en', 'Could not complete the operation'],
    ]) {
      const before = calls.length;
      await by('[data-action=os-select][data-id=security]').click();
      assert.deepEqual(
        await by('[name=packages]:checked').evaluateAll((nodes) => nodes.map((el) => el.value)),
        [row.id],
      );
      assert(await by('[value="held:amd64"]').isDisabled());
      await by('[data-form=os-preview] [type=submit]').click();
      await approve.waitFor();
      const button = await approve.elementHandle();
      const impact = by('dialog [name=impact]');
      assert(!(await impact.isChecked()));
      await change(tag);
      assert.equal(checks.length, 2 + before);
      assert.equal(calls.length, before);
      assert(await button.evaluate((el) => el.isConnected));
      assert(!(await impact.isChecked()));
      assert.deepEqual(checks.at(-1), { op: 'package-upgrade-plan', data: { packages: [row.id] } });
      assert((await by('dialog').innerText()).includes('demo.service'));
      await size(tag);
      await approve.click();
      await by('dialog [role=alert]').first().waitFor();
      assert.equal(calls.length, before);
      await impact.check();
      await approve.click();
      const message = by('[data-package-outcome] [role=alert]');
      await message.filter({ hasText: failure }).waitFor();
      assert.match(await message.innerText(), /E_APT · <unsafe> demo.service/);
      assert.equal(await message.locator('unsafe').count(), 0);
      assert.equal(calls.length, before + 1);
      const {
        op,
        data: { request_id, ...payload },
      } = calls.at(-1);
      assert.equal(op, 'package-upgrade');
      assert.match(request_id, /^[0-9a-f-]{36}$/);
      assert.deepEqual(payload, {
        packages: [row.id],
        start: plan.start,
        end: plan.end,
        plan: plan.plan,
        transaction: plan.transaction,
        confirm: true,
        impact: true,
      });
      assert.equal(
        await page.evaluate(
          async () => (await import('/language.js')).languageDiagnostics().missing,
        ),
        0,
      );
    }
    assert.equal(new Set(calls.map((c) => c.data.request_id)).size, 3);
    plan.blocked = ['not rendered'];
    plan.blocked_labels = [{ key: 'server.package.held', args: { package: 'app:amd64' } }];
    await by('[data-action=os-select][data-id=security]').click();
    await by('[data-form=os-preview] [type=submit]').click();
    await by('dialog .warn[role=alert]').first().waitFor();
    const before = checks.length;
    for (const [tag, reason, window] of [
      ['de', 'Version zurückgehalten', 'Geplante Systemaktualisierung abgeschlossen'],
      ['ru', 'Удержана версия', 'Запланированное обновление ОС завершено'],
      ['en', 'Version held', 'Scheduled OS update completed'],
    ]) {
      await change(tag);
      assert((await by('dialog').innerText()).includes(reason + ' · app:amd64'));
      assert((await by('#view').innerText()).includes(window));
      assert.equal(await approve.count(), 0);
      assert.equal(checks.length, before);
      assert.equal(calls.length, 3);
    }
    assert.deepEqual(errors, []);
    api.check();
    await finish();
    console.log(
      'ok  three package reviews preserve held package, approval, failed outcome and separate Fail2ban port warning',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('package_languages');
