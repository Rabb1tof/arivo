// Real browser against a disposable lab hub, remote agent and both executors.
// The one-use test owner is piped over the same isolated connection as the VM tests.
const { chromium } = require('playwright');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { randomBytes } = require('node:crypto');
const { totp } = require('./otp.cjs');

async function run() {
  if (process.env.ARIVO_LAB_VM !== 'yes') throw Error('Requires the isolated two-VM lab');
  const data = JSON.parse(fs.readFileSync(0, 'utf8').replace(/^\uFEFF/, ''));
  assert.equal(data.machine, 'arivo-lab-7');
  assert.match(data.edge, /^[0-9a-f]{32}$/);
  const origin = 'http://127.0.0.1:18737';
  const project = 'demo-' + randomBytes(3).toString('hex');
  const marker = randomBytes(14).toString('hex');
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1440, height: 940 }, locale: 'ru-RU' });
  const errors = [];
  let starts = 0;
  const by = (s) => page.locator(s);
  const action = (a, id) =>
    by('[data-action="' + a + '"]' + (id ? '[data-id="' + id + '"]' : '')).first();
  const input = (n) => by('#deploy-form [name="' + n + '"]');
  const nav = (id) => require('./navigate.cjs')(page, id);
  const submit = (root = 'dialog') => by(root + ' button[type=submit]').click();
  const shot = async (label) => {
    if (process.env.ARIVO_SCREENSHOTS) {
      await page.mouse.move(8, 3);
      await page.evaluate(() => window.scrollTo(0, 0));
      await by('#toast.show').waitFor({ state: 'hidden' });
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
    }
  };
  const mobile = async (label) => {
    await page.setViewportSize({ width: 390, height: 900 });
    assert.ok(
      await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1),
    );
    await shot(label);
    await page.setViewportSize({ width: 1440, height: 940 });
  };
  page.setDefaultTimeout(26000);
  page.on('pageerror', () => errors.push('browser exception'));
  page.on('request', (req) => {
    if (req.url().endsWith('/panel/placement-start')) starts++;
    if (!req.url().startsWith(origin + '/')) errors.push('unexpected origin');
  });
  page.on('response', async (res) => {
    if (
      res.url().includes('/panel/placement') &&
      (await res.text().catch(() => '')).includes(marker)
    )
      errors.push('sensitive response');
  });
  let phase = 'login';
  try {
    await page.goto(origin);
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[name=password]').fill(data.password);
    await by('[name=otp]').fill(totp(data.secret));
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
    await require('./draft_language.cjs')(page, 'ru');
    phase = 'fleet';
    await nav('nodes');
    await by('#fleet-count').filter({ hasText: '2 из 2' }).waitFor();
    await by('.fleet-summary').filter({ hasText: '4 vCPU' }).waitFor();
    await shot('real-servers');
    await mobile('real-servers-mobile');
    console.log('ok  installed_browser_combined_resources_on_two_vms');
    phase = 'single';
    await nav('projects');
    await action('go', 'deploy').click();
    await input('project').fill(project);
    await input('destination').selectOption(data.edge);
    await action('source-kind', 'systemd').click();
    await input('source').fill('lab-worker');
    await action('editor-mode', 'pro').click();
    await input('env').fill('LAB_MARKER=' + marker);
    await submit('#deploy-form');
    await action('transfer', project + ':prod').waitFor();
    assert.equal(await by('.nodeSelect').inputValue(), data.edge);
    assert.ok(!(await page.content()).includes(marker));
    console.log('ok  installed_browser_single_remote_target_and_no_secret_echo');
    phase = 'transfer';
    await action('transfer', project + ':prod').click();
    await by('dialog [name=additional][value=local]').check();
    await by('dialog [name=data_ready]').check();
    await shot('real-transfer');
    await mobile('real-transfer-mobile');
    await submit();
    await by('dialog [data-form=start-placement]').waitFor();
    assert.ok(!(await page.content()).includes(marker));
    await submit();
    await action('stop-source').waitFor();
    assert.equal(starts, 1);
    await shot('real-source-running');
    await page.reload();
    await action('stop-source').waitFor();
    await action('stop-source').click();
    await action('confirm').click();
    await by('#placement-state').filter({ hasText: 'Исходный инстанс остановлен' }).waitFor();
    assert.equal(starts, 1);
    console.log('ok  installed_browser_move_then_stop_source_after_reload');
    phase = 'group';
    await nav('projects');
    await action('go', 'deploy').click();
    await input('project').fill(project + '-both');
    await input('destination').selectOption('local');
    await by('.also-deploy summary').click();
    await by('#deploy-form input[name=additional][value="' + data.edge + '"]').check();
    await input('source').fill('arivo-test:local');
    await action('editor-mode', 'pro').click();
    await input('start').fill('exec /bin/busybox sleep 7200');
    await shot('real-group');
    await mobile('real-group-mobile');
    await submit('#deploy-form');
    await by('dialog [data-form=start-placement]').waitFor();
    await shot('real-review');
    await submit();
    await page.waitForURL(/#placement\//);
    await page.reload();
    await by('#placement-state .placement-result[data-state=done]').nth(1).waitFor();
    assert.equal(starts, 2);
    await shot('real-deployed');
    await mobile('real-deployed-mobile');
    await action('open-placement', data.edge).click();
    await action('transfer', project + '-both:prod').waitFor();
    assert.equal(await by('.nodeSelect').inputValue(), data.edge);
    assert.deepEqual(errors, []);
    console.log('ok  installed_browser_group_deploy_reload_and_open_agent');
  } catch (e) {
    console.error('stage', phase);
    for (const text of await by('.error,.placement-result,.page-error,#toast').allTextContents())
      if (text.trim() && !text.includes(marker)) console.error(text.trim().slice(0, 200));
    throw e;
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(
    e.message.slice(0, 320),
    e.stack
      .split('\n')
      .filter((l) => l.includes('lab_fleet_browser.cjs'))
      .join('\n'),
  );
  process.exitCode = 1;
});
