// Real browser → disposable installed Arivo → broker → isolated provider.
// Never log Playwright values or save screenshots of one-time credentials.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');
const { installedOtp } = require('./otp.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const origin = 'http://127.0.0.1:8731';
let step = 'setup';
const clientOperation = (response) =>
  /^\/api\/v1\/(?:tab\/[^/]+\/)?nodes\/local\/(client-[a-z-]+)$/.exec(
    new URL(response.url()).pathname,
  )?.[1];

async function exercise(page, { provider, id, label }) {
  const outline = provider === 'outline';
  const by = (s) => page.locator(s);
  const act = (name, value) =>
    by('[data-action="' + name + '"][data-id="' + value + '"]:visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const operation = async (op, action) => {
    const [response] = await Promise.all([
      page.waitForResponse((response) => clientOperation(response) === op),
      action(),
    ]);
    assert(response.ok());
    const body = await response.json();
    assert(body.id === id && body.provider === provider);
    return body;
  };
  const clients = async (back = false) => {
    const data = await operation('client-list', () =>
      back
        ? by('dialog[open] [data-action=client-open]').click()
        : act('client-open', provider + '|' + id).click(),
    );
    await by('#client-entries').waitFor();
    assert(Array.isArray(data.entries));
    return data.entries;
  };
  step = 'project';
  if (page.viewportSize().width < 700) {
    await by('.mobilebar [data-action=menu]').click();
    await by('#side [data-rail][data-id=projects]').click();
    await by('#side [aria-current=page][data-id=projects]').waitFor({ state: 'attached' });
  } else {
    await require('./navigate.cjs')(page, 'projects');
  }
  await act('project', id).click();
  await by('[data-first-step] [data-action=client-open]').waitFor();
  assert.equal(await by('[data-action=client-open]:visible').count(), 1);
  step = 'list';
  const initial = await clients();
  assert(initial.every((v) => v.title !== label));
  step = 'prepare';
  await act('client-command', outline ? 'issue-key' : 'add-user').click();
  await by('[data-form=client-editor] [name=name]').fill(label);
  await submit('client-editor');
  await by('.grant-review').filter({ hasText: label }).waitFor();
  if (!outline) {
    step = 'user';
    assert((await operation('client-user', () => submit('client-apply'))).applied);
    await by('dialog [role=status]').filter({ hasText: 'Пользователь создан' }).waitFor();
    const user = (await clients(true)).find((v) => v.kind === 'user' && v.title === label);
    assert(user?.action === 'invite');
    await act('client-command', user.target).click();
    await by('.grant-review').filter({ hasText: label }).waitFor();
  }
  step = 'issue';
  assert((await operation('client-issue', () => submit('client-apply'))).applied);
  const secret = by('#client-secret');
  await secret.waitFor();
  assert(
    await secret.evaluate(
      (field, prefix) =>
        field.readOnly &&
        field.value.startsWith(prefix) &&
        field.value.length > prefix.length &&
        !JSON.stringify([localStorage, sessionStorage, location.href]).includes(field.value),
      outline ? 'ss://' : 'hskey-auth-',
    ),
  );
  assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await by('#client-delivery [data-action=close]').click();
  await secret.waitFor({ state: 'detached' });
  step = 'issued';
  const created = (await clients()).filter((v) =>
    outline
      ? v.kind === 'key' && v.title === label
      : v.kind === 'invite' && v.subject.includes(label),
  );
  assert.equal(created.length, 1);
  const [entry] = created;
  assert(entry.state === 'active' && entry.action === (outline ? 'revoke-key' : 'expire-invite'));
  step = 'revoke';
  await act('client-command', entry.target).click();
  await by('[data-form=client-apply] [name=verified]').check();
  assert((await operation('client-revoke', () => submit('client-apply'))).applied);
  await by('dialog [role=status]')
    .filter({ hasText: outline ? 'Ключ отозван' : 'Приглашение отозвано' })
    .waitFor();
  step = 'revoked';
  const final = await clients(true);
  if (outline) assert(!final.some((v) => v.target === entry.target));
  else assert(final.some((v) => v.target === entry.target && v.state === 'expired'));
  assert.equal(await act('client-command', entry.target).count(), 0);
}

async function run() {
  if (
    process.env.GITHUB_ACTIONS !== 'true' ||
    process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
    process.env.ARIVO_INSTALLED_UI !== 'yes' ||
    process.getuid() === 0
  )
    throw Error('Disposable browser runner required');
  const input = JSON.parse(fs.readFileSync(0, 'utf8'));
  const pattern =
    input.provider === 'outline' ? /^outlineqa[a-f0-9]{6}:test$/ : /^headscale[a-f0-9]{6}:prod$/;
  assert(
    ['outline', 'headscale'].includes(input.provider) &&
      pattern.test(input.id) &&
      /^ui[a-f0-9]{10}$/.test(input.label),
  );
  const owner = JSON.parse(
    fs.readFileSync(path.join(process.env.RUNNER_TEMP, '.owner-fixture'), 'utf8'),
  );
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage({
      locale: 'ru-RU',
      viewport: { width: input.provider === 'outline' ? 1280 : 390, height: 900 },
    });
    page.setDefaultTimeout(25000);
    const hits = await startCoverage(page, 'installed-' + input.provider);
    const responses = [];
    let pageError = false;
    page.on('pageerror', () => {
      pageError = true;
    });
    page.on('response', (r) => {
      if (clientOperation(r))
        responses.push(
          r.serverAddr().then(
            (peer) =>
              new URL(r.url()).origin === origin &&
              peer?.ipAddress === '127.0.0.1' &&
              peer.port === 8731,
            () => false,
          ),
        );
    });
    step = 'login';
    await page.goto(origin);
    await page.locator('[data-form=login] [name=name]').fill('owner');
    await page.locator('[name=password]').fill(owner.password);
    await page.locator('[name=otp]').fill(await installedOtp(owner));
    await page.locator('[data-form=login] button[type=submit]').click();
    await page.locator('.hero').waitFor();
    const language = await page.locator('html').getAttribute('lang');
    const choose = async (tag) => {
      const menu = page.locator('.mobilebar [data-action=menu]');
      if (await menu.isVisible()) await menu.click();
      await require('./draft_language.cjs')(page, tag);
      if (await page.locator('body.open').count()) await page.keyboard.press('Escape');
    };
    await choose('ru');
    await exercise(page, input);
    // The following API fixtures use the same owner.
    await page.keyboard.press('Escape');
    await page.locator('dialog[open]').waitFor({ state: 'hidden' });
    await choose(language);
    step = 'verify';
    assert(!pageError && responses.length >= 7 && (await Promise.all(responses)).every(Boolean));
    await hits();
  } finally {
    await browser.close();
  }
}

module.exports = { exercise };
if (require.main === module)
  run().catch(() => {
    process.stderr.write(step);
    process.exitCode = 1;
  });
