// Installed lab only. The caller supplies an owner tab on Proxy, a private
// owner fixture and a running Traefik node with at least one HTTP site.
// No request interception, synthetic API replies or access to the probe.
const assert = require('node:assert/strict');
const os = require('node:os');
const { installedOtp } = require('./otp.cjs');

module.exports = async function dashboard(page, owner, node = 'local', sni = '') {
  assert.equal(process.env.ARIVO_LAB_VM, 'yes');
  assert.match(os.hostname(), /^arivo-lab-/);
  assert.notEqual(process.getuid(), 0);
  const { origin } = new URL(page.url());
  const target = origin + '/traefik.html#' + encodeURIComponent(node);
  const proxy = origin + '/#proxy';
  const endpoint = '/nodes/' + encodeURIComponent(node) + '/traefik-dashboard';
  const frame = '#traefik-dashboard';
  const open = '[data-action=dashboard-open]';
  const toggle = '[data-action=dashboard-toggle]';
  const login = '[data-form=login]';
  const wait = { timeout: 65000 };
  let stage = 'initial state';
  let controller, guest;
  let checkpoint = 'open';
  const writes = [];
  const reads = [];
  const violations = [];
  const track = (request) => {
    const url = new URL(request.url());
    if (url.protocol === 'blob:' || url.protocol === 'data:') return;
    if (url.pathname.endsWith(endpoint + '-set')) writes.push(request.postDataJSON().enabled);
    if (url.pathname.endsWith(endpoint)) reads.push(request.postDataJSON().resource);
    if (
      url.origin !== origin ||
      /^\/(?:api\/(?!v1\/)|dashboard\/)/.test(url.pathname) ||
      (url.pathname.endsWith(endpoint) && (url.search || request.method() !== 'POST'))
    )
      violations.push('unexpected request');
  };
  const set = async (tab, enabled) => {
    const before = writes.length;
    await tab.locator(toggle + '[aria-checked=' + !enabled + ']').press('Enter');
    await tab.locator('[data-form=dashboard-confirm] [type=submit]').press('Enter');
    await tab.locator(toggle + '[aria-checked=' + enabled + ']').waitFor(wait);
    assert.deepEqual(writes.slice(before), [enabled]);
    assert.equal(await tab.locator(open).isEnabled(), enabled);
  };
  const mounted = async () => {
    await page.locator(frame).waitFor(wait);
    assert.equal(page.url(), target);
    assert.equal(await page.locator('#side,#head,.card').count(), 0);
    assert(
      await page
        .locator(frame)
        .evaluate((el) => el.clientHeight === innerHeight && el.clientWidth === innerWidth),
    );
    assert.equal(await page.locator(frame).getAttribute('sandbox'), 'allow-scripts');
    const child = page.frameLocator(frame);
    await child.getByText('Entrypoints', { exact: true }).first().waitFor(wait);
    assert(
      await child.locator('body').evaluate(() => {
        try {
          return !parent.document;
        } catch {
          return true;
        }
      }),
    );
    return child;
  };
  page.on('request', track);
  try {
    const control = page.locator(toggle);
    await control.waitFor(wait);
    assert.equal(await control.getAttribute('data-id'), node);
    const original = (await control.getAttribute('aria-checked')) === 'true';
    if (!original) await set(page, true);
    stage = 'guest access';
    guest = await page.context().browser().newPage({ locale: 'en' });
    const guestCalls = [];
    guest.on('request', (req) => {
      if (new URL(req.url()).pathname.endsWith(endpoint)) guestCalls.push(true);
    });
    await guest.goto(target);
    await guest.locator(login).waitFor();
    assert.equal(await guest.locator(frame).count(), 0);
    assert.equal(guestCalls.length, 0);
    const denied = await guest.evaluate(async (path) => {
      const request = await fetch('/api/v1' + path, {
        method: 'POST',
        headers: { 'X-Arivo': '1', 'Content-Type': 'application/json' },
        body: JSON.stringify({ resource: 'script' }),
      });
      return request.status;
    }, endpoint);
    assert.equal(denied, 401);
    await guest.close();
    guest = null;
    stage = 'official Dashboard';
    await page.locator(open).press('Enter');
    const child = await mounted();
    assert(reads.includes('script') && reads.includes('status'));
    for (const section of ['routers', 'middlewares', 'services']) {
      stage = 'HTTP ' + section;
      checkpoint = 'request';
      const [response] = await Promise.all([
        page.waitForResponse(
          (response) =>
            new URL(response.url()).pathname.endsWith(endpoint) &&
            response.request().postDataJSON().path?.split('?')[0] === '/api/http/' + section,
        ),
        child
          .locator('a[href="#/http/' + section + '"]')
          .first()
          .click(),
      ]);
      checkpoint = 'status ' + response.status();
      assert(response.ok());
      const { data } = await response.json();
      assert(Array.isArray(data));
      if (sni && section === 'routers') {
        checkpoint = 'no duplicate public HTTPS';
        assert(!data.some((r) => r.rule?.includes(sni) && r.entryPoints?.includes('secure')));
        assert(
          data.some(
            (r) => r.rule?.includes(sni) && r.entryPoints?.some((e) => e.startsWith('origin')),
          ),
        );
      }
      checkpoint = 'enabled resource';
      const row = data.find((entry) => entry.provider === 'file');
      assert(row && row.name && row.status === 'enabled');
      checkpoint = 'private data absent';
      assert(
        !/X-Arivo|privateKey|control-|arivo-dashboard|127\.0\.0\.1/.test(JSON.stringify(data)),
      );
      const label = section === 'routers' ? row.rule : row.name.split('@')[0];
      checkpoint = 'visible label';
      await child.getByText(label).first().waitFor();
    }
    if (sni) {
      stage = 'TCP routers';
      const [response] = await Promise.all([
        page.waitForResponse(
          (response) =>
            new URL(response.url()).pathname.endsWith(endpoint) &&
            response.request().postDataJSON().path?.split('?')[0] === '/api/tcp/routers',
        ),
        child.locator('a[href="#/tcp/routers"]').first().click(),
      ]);
      assert(response.ok());
      const { data } = await response.json();
      const routers = data.filter((r) => r.rule?.includes(sni));
      assert.equal(routers.length, 1);
      assert.deepEqual(routers[0].entryPoints, ['secure']);
      assert.equal(routers[0].tls.passthrough, true);
      await child.getByText(routers[0].rule).first().waitFor();
    }
    stage = 'disable from the same owner session';
    // A user-opened tab inherits the scoped session. Never copy or print it.
    const popup = page.waitForEvent('popup');
    await page.evaluate((url) => {
      window.open(url, '_blank');
    }, proxy);
    controller = await popup;
    controller.on('request', track);
    await controller.locator(toggle).waitFor(wait);
    assert.equal(await controller.locator(toggle).getAttribute('data-id'), node);
    await set(controller, false);
    await page.bringToFront();
    await page.locator(frame).waitFor({ state: 'detached', timeout: 30000 });
    await page.locator('#dashboard-host [data-action=retry]').waitFor();
    const count = reads.length;
    await page.waitForTimeout(11000); // Longer than the status interval.
    assert.equal(reads.length, count);
    stage = 're-enable and sign out';
    await set(controller, true);
    await controller.close();
    controller = null;
    await page.locator('#dashboard-host [data-action=retry]').press('Enter');
    await mounted();
    await page.goto(proxy);
    await page.locator('#side [data-action=account]').click();
    await page.locator('dialog [data-action=sign-out]').first().click();
    await page.locator(login).waitFor();
    assert.equal(await page.locator(frame).count(), 0);
    stage = 'open bookmark and authenticate';
    const before = reads.length;
    await page.goto(target);
    await page.locator(login + ' [name=name]').fill('owner');
    await page.locator(login + ' [name=password]').fill(owner.password);
    owner.otp_step = Math.max(owner.otp_step ?? -1, Math.floor(Date.now() / 30000));
    await page.locator(login + ' [name=otp]').fill(await installedOtp(owner));
    assert.equal(reads.length, before);
    await page.locator(login + ' button[type=submit]').press('Enter');
    await mounted();
    stage = 'restore initial setting';
    await page.goto(proxy);
    await control.waitFor(wait);
    if (!original) await set(page, false);
    assert.deepEqual(violations, []);
    console.log(
      'ok  official Traefik Dashboard, authenticated lists, disable, logout and bookmark',
    );
  } catch {
    if (stage.startsWith('HTTP ')) console.error('Dashboard list check failed', stage, checkpoint);
    // Browser errors may include form values and tab-scoped URLs.
    throw new Error('Dashboard lab failed at ' + stage);
  } finally {
    page.off('request', track);
    await guest?.close();
    await controller?.close();
  }
};
