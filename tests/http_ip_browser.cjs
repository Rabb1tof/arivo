// Run only with a disposable account on the private IP selected by ci_proxy.sh.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
async function run() {
  if (process.env.RUNNER_ENVIRONMENT !== 'github-hosted' || process.env.GITHUB_ACTIONS !== 'true')
    throw Error('Requires disposable GitHub runner');
  const { name, password, origin } = JSON.parse(fs.readFileSync(0, 'utf8'));
  assert.match(origin, /^http:\/\/(?:10\.|172\.(?:1[6-9]|2[0-9]|3[01])\.|192\.168\.)[0-9.]+:8731$/);
  const browser = await chromium.launch({ args: ['--no-proxy-server'] });
  try {
    const page = await browser.newPage({ locale: 'ru-RU' });
    page.setDefaultTimeout(16000);
    const by = (s) => page.locator(s);
    await page.goto(origin);
    assert.equal(await page.evaluate(() => window.isSecureContext), false);
    // A fresh browser starts in English. The explicit choice on the
    // sign-in page must survive authentication and a page reload.
    const warning = by('#firstRunForm [role=alert]');
    await warning.filter({ hasText: 'without encryption' }).waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'en');
    await by('[data-language-picker=login] select').selectOption('ru');
    await warning.filter({ hasText: 'без шифрования' }).waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await by('[name=name]').fill(name);
    await by('[name=password]').fill(password);
    await by('[data-form=login] button[type=submit]').click();
    await by('.hero').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await by('#side [data-action=account-language]').click();
    await by('dialog .language-options[aria-busy=false]').waitFor();
    assert.equal(await by('dialog [data-action=retry-language]').isVisible(), false);
    await page.reload();
    await by('.hero').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'ru');
    await by('#side [data-action=account-language]').click();
    await by('dialog [data-action=choose-language][data-id=en]').click();
    await by('html[lang=en] dialog .language-options[aria-busy=false]').waitFor();
    await page.keyboard.press('Escape');
    await by('#side [data-id=settings]').click();
    await by('.section-links [data-id=metric-settings]').click();
    await by('[data-action=storage][data-id="5"]').click();
    await by('[data-action=storage][aria-pressed=true][data-id="5"]').waitFor();
    await by('#side [data-id=projects]').click();
    await by('#view [data-id=deploy]').first().click();
    await by('#no-proxy-note').waitFor();
    assert.ok(await by('[name=expose]').isVisible());
    assert.ok(!(await by('[name=expose]').isChecked()));
    await by('[name=port]').fill('18080');
    await by('#no-proxy-note').filter({ hasText: 'localhost:18080' }).waitFor();
    await by('[name=expose]').check();
    await by('#publication-risk')
      .filter({ hasText: 'without a proxy. HTTP is unencrypted' })
      .waitFor();
    assert.equal(await by('[name=publish]').inputValue(), '18080');
    console.log(
      'ok  http_ip_warning_password_login_f5_mutation_without_secure_context_and_offline_editor',
    );
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(
    'HTTP IP browser failure',
    e.name,
    e.stack
      .split('\n')
      .filter((l) => l.includes(' at run '))
      .join('\n'),
  );
  process.exitCode = 1;
});
