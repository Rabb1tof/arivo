// Optional installed-browser extension to lab_basic_permissions.py. This uses
// the disposable guest's own account and refuses requests outside loopback.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { chromium } = require('playwright');
const { installedOtp } = require('./otp.cjs');

let stage = 'guest';
async function main() {
  assert.equal(process.env.ARIVO_LAB_VM, 'yes');
  assert.match(os.hostname(), /^arivo-lab-/);
  assert.notEqual(process.getuid(), 0);
  const [app, source, target] = process.argv.slice(2);
  assert.match(app, /^demo[0-9a-f]{8}:test$/);
  assert.match(source, /^docker:arivo-[0-9a-f]{16}$/);
  assert.match(target, /^docker:foreign-[0-9a-f]{8}$/);
  const owner = JSON.parse(
    fs.readFileSync(path.join(process.env.RUNNER_TEMP, '.owner-fixture'), 'utf8'),
  );
  const origin = 'http://127.0.0.1:8731';
  stage = 'launch';
  const browser = await chromium.launch({
    executablePath: path.resolve('browser/chrome-headless-shell'),
    headless: true,
    timeout: 180000,
    env: { ...process.env, LD_LIBRARY_PATH: path.resolve('lib') },
  });
  try {
    const page = await browser.newPage({
      locale: 'ru-RU',
      viewport: { width: 1280, height: 840 },
      hasTouch: true,
    });
    page.setDefaultTimeout(150000);
    const by = (s) => page.locator(s);
    const writes = [];
    const errors = [];
    let snapshotHasRights;
    let direct = 0;
    page.on('response', async (r) => {
      const endpoint = new URL(r.url()).pathname;
      if (endpoint.endsWith('/server-permissions')) direct++;
      if (endpoint.endsWith('/panel/nodes')) {
        const list = await r.json().catch(() => []);
        if (Array.isArray(list))
          snapshotHasRights = Array.isArray(
            list.find((n) => n.local)?.snapshot?.privileges?.enabled,
          );
      }
    });
    await page.route('**/*', (r) => {
      const url = new URL(r.request().url());
      if (url.origin !== origin) return r.abort();
      if (/\/(service-config|service-control|service-restart|remove-instance)$/.test(url.pathname))
        writes.push([url.pathname.split('/').pop(), r.request().postDataJSON()]);
      return r.continue();
    });
    page.on('pageerror', (e) => errors.push(e.name));
    stage = 'owner login';
    await page.goto(origin);
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[name=password]').fill(owner.password);
    owner.otp_step = Math.floor(Date.now() / 30000);
    await by('[name=otp]').fill(await installedOtp(owner));
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
    await require('./draft_language.cjs')(page, 'ru');
    console.log('ok  local owner signed into the installed browser');
    stage = 'application journal';
    await page.goto(origin + '/#project-logs/' + encodeURIComponent(app));
    await by('#log-window').filter({ hasText: 'app-ready' }).waitFor();
    console.log('ok  application log marker reached Chromium through the local executor');
    stage = 'external controls';
    await page.goto(origin + '/#services/docker');
    const row = by('[data-service="' + target + '"]');
    await row.waitFor();
    console.log('observed permissions in node list', snapshotHasRights, 'explicit checks', direct);
    stage = 'managed log button';
    assert(await by('[data-service="' + source + '"] [data-action=row-logs]').isEnabled());
    stage = 'external log restriction';
    assert(await row.locator('[data-action=row-logs]').isDisabled());
    stage = 'monitor-only controls';
    await row.locator('[data-action=service-menu]').click();
    const open = by('dialog [data-action=service-config]');
    await open.press('Enter');
    await by('dialog [name=monitor]').waitFor();
    assert.equal(await by('dialog [name=access]').count(), 0);
    assert.match(await by('dialog').innerText(), /--enable services/);
    stage = 'monitoring';
    await by('dialog [name=monitor]').press('Space');
    await page.setViewportSize({ width: 360, height: 800 });
    assert(await by('dialog [name=monitor]').isChecked());
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await page.setViewportSize({ width: 680, height: 360 });
    assert(await by('dialog [name=monitor]').isChecked());
    await by('dialog [type=submit]').tap();
    await row.locator('[aria-label="Запись истории включена"]').waitFor();
    assert.equal(writes.length, 1);
    assert.equal(writes[0][0], 'service-config');
    const body = writes[0][1];
    assert.equal(body.id, target);
    assert.equal(body.monitor, true);
    assert.match(body.container, /^[a-f0-9]{64}$/);
    assert(!('manage' in body) && !('restart' in body));
    assert.deepEqual(errors, []);
    console.log(
      'ok  live monitor request changed only recording after keyboard selection and phone rotation',
    );
  } finally {
    await browser.close();
  }
}
main().catch((e) => {
  console.error('UI check failed', stage, e.name);
  process.exitCode = 1;
});
