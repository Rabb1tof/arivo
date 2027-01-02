// Invoke from an offline guest with temporary owner credentials on stdin.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const { chromium } = require('playwright');
const { installedOtp } = require('./otp.cjs');
const official = require('./lab_dashboard.cjs');
assert.equal(process.env.ARIVO_LAB_VM, 'yes');
assert(os.hostname().startsWith('arivo-lab-') && process.getuid() !== 0);
const { origin, alias, resolver, owner, id } = JSON.parse(fs.readFileSync(0, 'utf8'));
assert.equal(origin, 'https://panel.proxy.test');
assert.equal(alias, 'https://dashboard.proxy.test');
let stage = 'browser',
  browser;
const step = (v) => {
  stage = v;
  console.log('domain', stage);
};
const logs = [];
const monitor = (page) => {
  page.on('pageerror', (e) => logs.push('js-' + e.name));
  page.on('console', (m) => {
    if (m.type() === 'error')
      logs.push(m.text().includes('Content Security Policy') ? 'csp' : 'browser-error');
  });
  page.on('requestfailed', (r) =>
    logs.push((r.failure()?.errorText || '').replace(/[^a-zA-Z_:]/g, '').slice(0, 40)),
  );
  page.setDefaultTimeout(28000);
  page.on('response', (r) => {
    const u = new URL(r.url());
    if (!['https:', 'http:'].includes(u.protocol)) return;
    if (![origin, alias].includes(u.origin)) logs.push('offsite');
    if (
      u.origin === alias &&
      (r.request().headers().authorization || u.pathname.startsWith('/api/'))
    )
      logs.push('leak');
    if (
      u.pathname === '/traefik-view' ||
      u.pathname === '/traefik-read' ||
      u.pathname === '/traefik-launch' ||
      u.pathname === '/traefik-frame' ||
      u.pathname.endsWith('/traefik-dashboard') ||
      u.pathname.endsWith('/auth/login')
    ) {
      if (u.search || u.hash) logs.push('unsafe-url');
      logs.push(
        (u.origin === origin ? 'P' : 'D') + ' ' + u.pathname.split('/').pop() + ' ' + r.status(),
      );
    }
  });
};
const signin = async (page) => {
  await page.locator('[data-form=login] [name=name]').fill(owner.name);
  await page.locator('[data-form=login] [name=password]').fill(owner.password);
  owner.otp_step = Math.max(owner.otp_step || 0, Math.floor(Date.now() / 30000));
  await page.locator('[data-form=login] [name=otp]').fill(await installedOtp(owner));
  owner.otp_step = Math.floor(Date.now() / 30000);
  await page.locator('[data-form=login] [type=submit]').click();
};
async function mounted(page) {
  await page.waitForURL(alias + '/');
  await page.locator('#traefik-dashboard').waitFor();
  assert.equal(await page.locator('#side,#head,.card').count(), 0);
  assert.equal(await page.locator('#traefik-dashboard').getAttribute('sandbox'), 'allow-scripts');
  const child = page.frameLocator('#traefik-dashboard');
  await child.getByText('Entrypoints', { exact: true }).first().waitFor({ timeout: 50000 });
  assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-session')), null);
  assert(await page.evaluate(() => document.cookie.indexOf('__Host-arivo-view-') === -1));
  assert.equal(await page.evaluate(() => document.querySelectorAll('script').length), 0);
  await child.locator('a[href="#/http/routers"]').first().click();
  await child
    .getByText(/app\.proxy\.test/)
    .first()
    .waitFor();
  const entry = logs.lastIndexOf('D traefik-view 200');
  assert(entry >= 0);
  assert.equal(
    logs.slice(entry + 1).find((r) => r.startsWith('D traefik-read ')),
    'D traefik-read 200',
  );
  assert(!logs.some((r) => ['leak', 'offsite', 'unsafe-url'].includes(r)));
}
(async () => {
  browser = await chromium.launch({
    headless: true,
    args: ['--disable-quic', '--no-proxy-server', '--host-resolver-rules=' + resolver],
  });
  const controller = await browser.newPage({
    locale: 'en',
    viewport: { width: 1250, height: 910 },
  });
  monitor(controller);
  step('owner login');
  await controller.goto(origin + '/#proxy');
  await signin(controller);
  await controller.locator('[data-action=dashboard-open]').waitFor();
  assert.equal(await controller.locator('[data-dashboard-link]').getAttribute('href'), alias + '/');
  step('existing session and dedicated domain');
  const child = controller.waitForEvent('popup');
  await controller.evaluate((u) => {
    window.open(u, '_blank');
  }, alias + '/unused?discard=example');
  const doc = await child;
  monitor(doc);
  await mounted(doc);
  step('check domain reload');
  await doc.reload({ waitUntil: 'domcontentloaded' });
  await mounted(doc);
  step('parent logout');
  await controller.bringToFront();
  await controller.locator('#side [data-action=account]').click();
  await controller.locator('dialog [data-action=sign-out]').first().click();
  await controller.locator('[data-form=login]').waitFor();
  await doc.bringToFront();
  await doc.locator('#traefik-dashboard').waitFor({ state: 'detached', timeout: 30000 });
  await doc.locator('#dashboard-host [data-action=retry]').waitFor();
  await doc.close();
  step('private bookmark after login');
  const guest = await browser.newPage({ locale: 'en', viewport: { width: 375, height: 812 } });
  monitor(guest);
  await guest.goto(alias + '/');
  await guest.locator('[data-form=login]').waitFor();
  assert.equal(guest.url(), origin + '/#traefik-dashboard/local/' + id);
  await signin(guest);
  await mounted(guest);
  assert(await guest.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  await guest.close();
  step('standard dashboard bookmark');
  await controller.goto(origin + '/#proxy');
  await signin(controller);
  await controller.locator('[data-action=dashboard-open]').waitFor();
  await official(controller, owner);
  step('complete');
})()
  .catch((err) => {
    console.error(
      'stage',
      stage,
      'error',
      err.name,
      err.code || '',
      (err.stack.match(/lab_dashboard_domain.cjs:\d+:\d+/g) || []).slice(-3),
      logs.slice(-28),
    );
    process.exitCode = 1;
  })
  .finally(async () => {
    if (browser) await browser.close();
  });
