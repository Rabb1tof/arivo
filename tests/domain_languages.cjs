// Synthetic panel domain and address book, with no external DNS or TLS traffic.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const chooseInDialog = require('./dialog_language.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function domains(browser) {
  const page = await browser.newPage({ viewport: { width: 1366, height: 900 }, locale: 'de-DE' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'domain-languages');
  page.setDefaultTimeout(7500);
  const by = (s) => page.locator(s);
  const act = (action, id) =>
    by('[data-action=' + action + ']' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const stage = by('[data-form=access-stage]');
  const modal = by('#modal[open]');
  const submit = () => modal.locator('[type=submit]').click();
  const close = async () => {
    await page.keyboard.press('Escape');
    await modal.waitFor({ state: 'hidden' });
  };
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  const stageUrl = origin + '/api/v1/panel/access-stage';
  try {
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
    await page.goto(origin + '/#settings');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await act('go', 'addresses').click();
    await act('panel-addresses').click();
    await act('access-confirm').click();
    const field = stage.locator('[name=domain]:not([readonly])');
    await field.fill('BÜCHER.test');
    await stage.locator('[type=submit]').click();
    const link = modal.locator('a');
    await link.waitFor();
    const url = 'https://xn--bcher-kva.test/#domains/panel';
    const warning = await modal.locator('p').last().elementHandle();
    for (const [tag, msg] of [
      ['de', 'Zertifikatswarnung'],
      ['en', 'certificate warning'],
      ['ru', 'предупреждении о сертификате'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await warning.innerText()).includes(msg));
      assert.equal(await link.getAttribute('href'), url);
      assert.equal(api.commands('panel/access-stage').length, 1);
      assert.equal(api.commands('panel/access-stage')[0].domain, 'xn--bcher-kva.test');
      assert((await modal.innerText()).includes('127.0.0.1:8731'));
    }
    await close();
    await act('access-mode', 'cancel').click();
    await act('confirm').click();
    await field.waitFor();
    await act('domain-tab', 'all').click();
    await act('add-domains').waitFor();
    const examples = await by('details pre').allTextContents();
    assert(examples.some((line) => line.includes('reverse_proxy')));
    await act('add-domains').click();
    const names = modal.locator('[name=names]');
    const original = 'BÜCHER.test\nWWW.Example.test';
    await names.fill(original);
    await modal.locator('[name=target]').selectOption('@panel');
    await submit();
    await modal.locator('[role=alert]').filter({ hasText: 'один домен' }).waitFor();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, text] of [
      ['de', 'eine Domain'],
      ['en', 'one domain'],
      ['ru', 'один домен'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await modal.locator('[role=alert]').innerText()).includes(text));
      assert.equal(await names.inputValue(), original);
      assert.equal(await modal.locator('[name=target]').inputValue(), '@panel');
      assert.equal(api.commands('panel/access-stage').length, 1);
      assert.deepEqual(await by('details pre').allTextContents(), examples);
      assert(
        await modal.evaluate((el) => el.clientWidth + 1 >= el.scrollWidth),
        'assignment width ' + tag,
      );
      assert(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        'page width ' + tag,
      );
      await modal.locator('[type=submit]').scrollIntoViewIfNeeded();
      await captureScreen(page, 'domain-assignment-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1366, height: 900 });
    // A one-time reply belongs only to its original form and session.
    for (const transition of ['next-form', 'session-ended']) {
      const gate = Promise.withResolvers();
      await page.route(
        stageUrl,
        async (r) => {
          await gate.promise;
          return r.fulfill({
            json: { external: true, domain: 'example.test', code: 'late-fixture', port: 8731 },
          });
        },
        { times: 1 },
      );
      await names.fill('example.test');
      await modal.locator('[name=target]').selectOption('@panel');
      const first = await modal.locator('form').elementHandle();
      await Promise.all([page.waitForRequest(stageUrl), submit()]);
      try {
        if (transition === 'next-form') {
          await close();
          await act('add-domains').click();
          await names.fill('next.test');
        } else {
          // Keep the original form attached so only the session guard applies.
          await page.evaluate(() => window.dispatchEvent(new Event('session-ended')));
        }
      } finally {
        gate.resolve();
      }
      await page.waitForFunction((f) => !f.dataset.pending, first);
      assert.equal(
        await names.inputValue(),
        transition === 'next-form' ? 'next.test' : 'example.test',
      );
      assert(!(await page.content()).includes('late-fixture'));
    }
    assert.equal(api.commands('bind-domains').length, 0);
    assert.equal(api.commands('panel/access-confirm').length, 1);
    assert.deepEqual(errors, []);
    api.check();
    await hits();
    console.log(
      'ok  domain handoff keeps the exact ASCII hostname, on-screen warning, draft and proxy examples across languages',
    );
  } finally {
    await page.close();
  }
};
