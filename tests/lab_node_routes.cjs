// Installed lab only. Drive the owner's actual 3x-ui and Proxy screens.
// The Python caller independently checks state, HTTPS and the REALITY client.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { isIPv4 } = require('node:net');
const os = require('node:os');
const { chromium } = require('playwright');
const { installedOtp } = require('./otp.cjs');

const origin = 'http://127.0.0.1:8731';
const proxy = origin + '/#proxy';
const sites = ['site:first', 'site:second'];
let screen = 'guest check';
let reason = '';

function privateTarget(target) {
  const [ip, port, ...other] = target.split(':');
  return (
    !other.length &&
    isIPv4(ip) &&
    /^(?:10\.|172\.(?:1[6-9]|2\d|3[01])\.|192\.168\.)/.test(ip) &&
    /^31\d{3}$/.test(port)
  );
}

async function run() {
  assert.equal(process.env.ARIVO_LAB_VM, 'yes');
  assert.match(os.hostname(), /^arivo-lab-.+/);
  assert(process.getuid() > 0 && process.geteuid() > 0);
  screen = 'fixture';
  const { owner, host, ui, port, landing, existing, target, dashboard } = JSON.parse(
    fs.readFileSync(0, 'utf8'),
  );
  assert(owner.password && owner.secret);
  assert.match(ui, /^[A-Za-z0-9._-]+:[A-Za-z0-9._-]+$/);
  assert.match(host, /^[a-z0-9.-]+\.acme\.example$/);
  assert(Number.isInteger(port) && port > 0 && port <= 65535 && port !== 2053);
  assert(sites.includes(landing) && typeof dashboard === 'boolean');
  assert(
    existing
      ? /^[a-f0-9-]{36}$/.test(existing) && privateTarget(target)
      : existing === '' && target === '',
  );

  screen = 'browser';
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage({ locale: 'en', viewport: { width: 1250, height: 840 } });
    page.setDefaultTimeout(40000);
    const by = (s) => page.locator(s);
    const edit = by('dialog[open] [data-form=node-route-edit]');
    const field = (name) => edit.locator('[name="' + name + '"]');
    const apply = by('dialog[open] [data-form=node-route-apply]');
    const complete = by('dialog[open] [data-route-complete]');
    const entry = (id) => by('[data-node-rule="' + id + '"]');
    const address = (block) => block.locator('[data-reality-target]').innerText();
    const writes = [];
    let pageError = false;
    page.on('pageerror', () => (pageError = true));
    page.on('request', (request) => {
      if (request.url().endsWith('/traefik-apply')) writes.push(request);
    });
    page.on('response', async (response) => {
      if (
        response.ok() ||
        !/\/(?:auth\/login|traefik-(?:routes|plan|apply|result))$/.test(response.url())
      )
        return;
      const body = await response.json().catch(() => null);
      const key = body?.presentation?.key;
      if (typeof key === 'string' && /^server\.[a-z][a-z._]{1,90}$/.test(key)) reason = key;
    });
    const responseFor = (action) =>
      page.waitForResponse(
        (response) =>
          response.url().endsWith('/nodes/local/' + action) &&
          new URL(response.url()).origin === origin,
        { timeout: 65000 },
      );
    screen = 'owner login';
    await page.goto(origin);
    assert.equal(new URL(page.url()).origin, origin);
    const login = by('[data-form=login]');
    await login.locator('[name=name]').fill('owner');
    await login.locator('[name=password]').fill(owner.password);
    // Consecutive calls have separate browsers and may share one TOTP step.
    // Keep the Python panel token out of the browser and the OTP fixture.
    const now = Math.floor(Date.now() / 30000);
    const credentials = {
      password: owner.password,
      secret: owner.secret,
      otp_step: owner.otp_step ?? now,
    };
    assert(Number.isSafeInteger(credentials.otp_step) && credentials.otp_step <= now);
    await login.locator('[name=otp]').fill(await installedOtp(credentials));
    await login.locator('[type=submit]').press('Enter');
    await by('.hero').waitFor();

    if (existing) {
      screen = 'Proxy rule';
      await page.goto(proxy);
      const row = entry(existing);
      assert.equal(await address(row), target);
      await row.getByText(host, { exact: true }).waitFor();
      await row.locator('[data-action=node-route-edit]').press('Enter');
      assert.equal(await field('host').inputValue(), host);
      assert.equal(
        await field('landing').inputValue(),
        sites.find((site) => site !== landing),
      );
    } else {
      screen = '3x-ui instance';
      await page.goto(origin + '/#project/' + encodeURIComponent(ui));
      await by('[data-action=project-reality][data-id="' + ui + '"]').press('Enter');
      assert.equal(await field('host').inputValue(), '');
      await field('host').fill(host);
    }

    screen = '3x-ui and website selection';
    assert.equal(await field('kind').inputValue(), 'reality');
    assert.equal(await field('target').inputValue(), 'app:' + ui);
    assert.equal(await field('port').locator('[value="2053"]').count(), 0);
    await field('port').selectOption(String(port));
    for (const site of sites) {
      const option = field('landing').locator('option[value="' + site + '"]');
      assert.equal(await option.textContent(), site);
    }
    await field('landing').selectOption(landing);
    assert(await field('enabled').isChecked());
    screen = 'private HTTPS preview';
    const [review] = await Promise.all([
      responseFor('traefik-plan'),
      edit.locator('[type=submit]').press('Enter'),
    ]);
    assert(review.ok());
    const plan = await review.json();
    assert.deepEqual(plan.change, {
      op: 'save',
      id: existing,
      rule: {
        kind: 'reality',
        host,
        port,
        target: 'app:' + ui,
        landing,
        enabled: true,
        path: '',
        redirect: '',
        strip: false,
        listen: 0,
        priority: 0,
      },
    });
    assert.deepEqual(plan.blocked, []);
    const shown = await address(apply);
    assert(privateTarget(shown));
    assert.equal(shown, plan.target_address);
    if (existing) assert.equal(shown, target);
    await apply.getByText(landing, { exact: true }).waitFor();
    await apply.getByText(host, { exact: true }).first().waitFor();
    assert.equal(writes.length, 0);

    screen = 'confirmed change';
    await apply.locator('[type=submit]').press('Enter');
    await complete.waitFor({ timeout: 110000 });
    assert.equal(await address(complete), shown);
    assert.equal(writes.length, 1);
    assert(writes[0].url().endsWith('/nodes/local/traefik-apply'));
    const accepted = writes[0].postDataJSON();
    assert.equal(accepted.confirm, true);
    assert.deepEqual(accepted.change, plan.change);
    assert.equal(accepted.plan, plan.plan);
    assert.equal(accepted.revision, plan.revision);
    assert.equal(accepted.expires, plan.expires);
    assert.match(accepted.request_id, /^[a-f0-9-]{36}$/);

    screen = 'saved Proxy route';
    const [updated] = await Promise.all([
      responseFor('traefik-routes'),
      (async () => {
        await complete.locator('[data-action=close]').press('Enter');
        if (!existing) await page.goto(proxy);
      })(),
    ]);
    assert(updated.ok());
    const { rules } = await updated.json();
    const matching = rules.filter((row) => row.source === 'custom' && row.rule.host === host);
    assert.equal(matching.length, 1);
    const [saved] = matching;
    assert.match(saved.id, /^[a-f0-9-]{36}$/);
    if (existing) assert.equal(saved.id, existing);
    assert.deepEqual(saved.rule, plan.change.rule);
    assert.equal(saved.enabled, true);
    assert.equal(saved.target_address, shown);
    assert.equal(await address(entry(saved.id)), shown);
    await entry(saved.id).getByText(landing).first().waitFor();
    assert.equal(writes.length, 1);
    assert(!pageError);
    console.log(
      existing
        ? 'ok  installed Proxy changed the website with the same REALITY target'
        : 'ok  installed 3x-ui settings selected a website and verified the private target',
    );
    if (dashboard) {
      screen = 'Traefik Dashboard';
      assert.equal(page.url(), proxy);
      assert(
        rules.some(
          (r) =>
            r.enabled &&
            r.reachable &&
            r.rule.kind === 'http' &&
            r.rule.host &&
            r.tls === 'terminate',
        ),
      );
      try {
        await require('./lab_dashboard.cjs')(page, credentials, 'local', host);
      } catch (error) {
        const stage =
          /^Dashboard lab failed at (initial state|guest access|official Dashboard|HTTP (?:routers|middlewares|services)|disable from the same owner session|re-enable and sign out|open bookmark and authenticate|restore initial setting)$/.exec(
            error.message,
          );
        if (stage) screen += ' ' + stage[1];
        throw error;
      }
      assert.equal(writes.length, 1);
      assert(!pageError);
    }
  } finally {
    await browser.close();
  }
}

run().catch(() => {
  // Never emit Playwright errors, URLs, credentials, the fixture or page text.
  console.error('Installed route UI failure', screen, reason);
  process.exitCode = 1;
});
