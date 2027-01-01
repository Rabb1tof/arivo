// Real browser, panel, executor, Docker and offline registry. No mocked responses.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const { chromium } = require('playwright');
const { installedOtp } = require('./otp.cjs');

let stage = 'owner login';
async function run() {
  assert.equal(process.env.ARIVO_LAB_VM, 'yes');
  assert.match(os.hostname(), /^arivo-lab-/);
  assert.notEqual(process.getuid(), 0);
  const owner = JSON.parse(fs.readFileSync(0, 'utf8'));
  const browser = await chromium.launch({ headless: true });
  const origin = 'http://127.0.0.1:8731';
  const action = process.argv[2];
  try {
    const page = await browser.newPage({ locale: 'en', viewport: { width: 1250, height: 840 } });
    page.setDefaultTimeout(40000);
    const by = (s) => page.locator(s);
    const writes = [];
    const errors = [];
    const receipts = [];
    let accepted;
    page.on('pageerror', (e) => errors.push(e.name));
    await page.route('**/*', async (r) => {
      const url = new URL(r.request().url());
      if (url.origin !== origin) return r.abort();
      if (/\/(deploy|lifecycle|template-apply)$/.test(url.pathname))
        writes.push(url.pathname.split('/').pop());
      if (action === 'confirm' && url.pathname.endsWith('/template-apply')) {
        accepted = r.request().postDataJSON().request_id;
        const reply = await r.fetch();
        assert(reply.ok());
        // Drop the reply only after the actual local panel accepted the request.
        return r.abort('failed');
      }
      if (url.pathname.endsWith('/project-result')) receipts.push(r.request().postDataJSON().id);
      return r.continue();
    });
    await page.goto(origin);
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[name=password]').fill(owner.password);
    await by('[name=otp]').fill(await installedOtp(owner));
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
    if (action === 'install') {
      for (const name of ['defaulttag', 'manual', 'peer']) {
        const tag = name === 'defaulttag' ? 'latest' : '1.2.3';
        stage = 'wizard ' + name;
        await page.goto(origin + '/#deploy/it-tools');
        const field = by('#deploy-form [name=image_tag]');
        assert.equal(await field.inputValue(), 'latest');
        await by('#deploy-form [name=project]').fill(name);
        if (tag !== 'latest') await field.fill(tag);
        const submit = by('#deploy-form button[type=submit]');
        stage = 'preview ' + name;
        const [response] = await Promise.all([
          page.waitForResponse((r) => r.url().endsWith('/preview')),
          submit.press('Enter'),
        ]);
        assert(response.ok());
        const review = await response.json();
        const pin = review.template_pins[0];
        assert.equal(pin.reference, '127.0.0.1:54991/check:' + tag);
        const preview = by('#map-preview .tag-pins');
        await preview.waitFor();
        assert((await preview.textContent()).includes(pin.manifest));
        stage = 'approve ' + name;
        await submit.press('Enter');
        await by('#instance-images').filter({ hasText: tag }).waitFor();
        const shown = await by('#instance-images').textContent();
        assert(shown.includes(pin.config) || shown.includes(pin.manifest));
      }
      assert.deepEqual(writes, ['deploy', 'deploy', 'deploy']);
      console.log(
        'ok  AC1 real wizard and Docker exact previews for default and two explicit tags',
      );
    } else {
      assert(['cancel', 'confirm'].includes(action));
      stage = 'instance offer ' + action;
      await page.goto(origin + '/#project/manual%3Aprod');
      const offer = by('#instance-images [data-action=review-image-tag][data-id="1.2.4"]');
      await offer.press('Enter');
      const apply = by('[data-form=recipe-approve] [type=submit]');
      await apply.waitFor();
      assert((await by('#recipe-review').textContent()).includes('1.2.4'));
      assert.equal(writes.length, 0);
      if (action === 'cancel') {
        await page.keyboard.press('Escape');
        await by('dialog[open]').waitFor({ state: 'hidden' });
        stage = 'maintenance offer';
        await page.goto(origin + '/#updates');
        const row = by('[data-action=component-detail]')
          .filter({ hasText: 'manual:prod' })
          .filter({ hasText: '1.2.4' });
        await row.first().press('Enter');
        await by('[data-action=component-review-tag]')
          .filter({ hasText: '1.2.4' })
          .first()
          .press('Enter');
        await apply.waitFor();
        await page.setViewportSize({ width: 360, height: 800 });
        assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
        await page.keyboard.press('Escape');
        await by('dialog[open]').waitFor({ state: 'hidden' });
        assert.deepEqual(writes, []);
        console.log('ok  real instance and Maintenance reviews cancelled without a deployment');
      } else {
        stage = 'confirm proposed release';
        await apply.press('Enter');
        await by('dialog[open]').waitFor({ state: 'hidden' });
        await by('#instance-images b').filter({ hasText: '1.2.4' }).waitFor();
        assert.deepEqual(writes, ['template-apply']);
        assert(accepted && receipts.includes(accepted));
        console.log('ok  AC6 original operation reconciled after a dropped reply, no replay');
      }
    }
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(
    'Installed template UI failure',
    stage,
    e.name,
    e.stack
      ?.split('\n')
      .filter((line) => line.includes('.cjs:'))
      .join('\n'),
  );
  process.exitCode = 1;
});
