// Expand the account workflow in one browser context. Leave the registry, IDs,
// native language names, commands, technical values and runtime arguments alone.
const assert = require('node:assert/strict');
const { fixture, origin, languageAssets } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const chooseInDialog = require('./dialog_language.cjs');

const vowels = { a: 'áá', e: 'ëë', i: 'ïï', o: 'öö', u: 'üü' };
function expand(text) {
  return text.replace(
    /\{[^{}]+\}|sudo arivo setup-code(?: --recover)?|\b(?:Arivo|Docker|GitHub|Git|Linux|localhost)\b|[aeiou]/g,
    (part) => vowels[part] ?? part,
  );
}

async function pseudoEnglish(page) {
  const messages = {};
  for (const [url, file] of languageAssets) {
    if (!/^locales\/en\/(shared|panel)\.json$/.test(file)) continue;
    const data = { ...require('../i18n/' + file) };
    for (const [key, value] of Object.entries(data)) {
      if (!/^(account|auth|language|navigation|action|team)\./.test(key)) continue;
      data[key] =
        typeof value === 'string'
          ? expand(value)
          : Object.fromEntries(Object.entries(value).map(([form, text]) => [form, expand(text)]));
      messages[key] = data[key];
    }
    await page.route(origin + '/' + url, (route) => route.fulfill({ json: data }));
  }
  return messages;
}

async function checkLayout(page, label) {
  for (const [width, height] of [
    [1440, 900],
    [768, 1024],
    [390, 844],
    [844, 390],
    [680, 320],
    [320, 680],
  ]) {
    await page.setViewportSize({ width, height });
    for (const size of [100, 200]) {
      const problem = await page.evaluate((size) => {
        document.documentElement.style.fontSize = size === 200 ? '32px' : '';
        const dialog = document.querySelector('dialog[open]');
        if (document.documentElement.scrollWidth > innerWidth + 1) return 'page';
        if (dialog.scrollWidth > dialog.clientWidth + 1) return 'dialog';
        if (
          dialog.scrollHeight > dialog.clientHeight &&
          !/auto|scroll/.test(getComputedStyle(dialog).overflowY)
        )
          return 'unreachable actions';
        for (const el of document.querySelectorAll(
          '#modal :is(h2,p,button,.col,.language-picker,small),.account-settings :is(.btn,.auth-row,small)',
        )) {
          if (
            el.clientWidth &&
            (el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1)
          )
            return el.dataset.action || el.className || el.tagName;
        }
        return null;
      }, size);
      assert.equal(problem, null, [label, width, height, size + '%'].join(' · '));
      if ((width === 320 && size === 200) || (width === 390 && size === 100))
        await captureScreen(page, label + '-' + width + '-' + size);
    }
  }
}

module.exports = async function pseudoLanguage(browser) {
  const page = await browser.newPage({ viewport: { width: 320, height: 680 } });
  page.setDefaultTimeout(7500);
  try {
    const api = await fixture(page);
    const finish = await startCoverage(page, 'pseudo-language');
    const t = await pseudoEnglish(page);
    const keyName = 'Ключ · Übergröße <demo> 🖥️';
    assert.match(t['account.end_warning'], /[áëïöü]{2}/);
    assert.match(t['auth.setup_help'], /sudo arivo setup-code --recover/);
    await page.route(origin + '/api/v1/auth/handoff', (r) =>
      r.fulfill({ json: { owner: 'qa', language: 'en', token: 'f'.repeat(43) } }),
    );
    await page.route(origin + '/api/v1/auth/account', (r) =>
      r.fulfill({
        json: {
          password: false,
          passkey: false,
          keys: [{ id: 'key-1', name: keyName, origin: 'https://demo.example.test', here: false }],
        },
      }),
    );
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
    const by = (s) => page.locator(s);
    const button = (name, root = page) => root.getByRole('button', { name, exact: true });
    const focused = async (control) =>
      assert(
        await control.evaluate(
          (el) =>
            el === document.activeElement &&
            el.matches(':focus-visible') &&
            parseFloat(getComputedStyle(el).outlineWidth) > 0,
        ),
        'Visible keyboard focus on ' + control,
      );
    await page.goto(origin + '/#settings');
    const code = by('[data-form=handoff] [name=code]');
    await code.fill('demo');
    await code.press('Enter');
    await by('.account-settings').waitFor();
    assert.equal(await by('.auth-code').innerText(), 'sudo arivo setup-code --recover');
    assert(await by('.account-settings').getByText(keyName, { exact: true }).isVisible());
    assert(
      await page
        .getByRole('heading', { name: t['account.passkeys'].replace('{count}', '1') })
        .isVisible(),
    );
    const remove = button(t['action.remove']);
    assert(await remove.isDisabled());
    assert.equal(await remove.getAttribute('data-id'), 'key-1');
    assert(
      await by('.auth-row').getByText(t['account.removal_locked'], { exact: true }).isVisible(),
    );
    const help = button(t['account.removal_why']);
    await help.scrollIntoViewIfNeeded();
    await help.focus();
    const hint = page.getByRole('tooltip');
    assert.equal(await hint.innerText(), t['account.removal_help']);
    assert.equal(await help.getAttribute('aria-describedby'), await hint.getAttribute('id'));
    await captureScreen(page, 'pseudo-blocked-320');
    await page.keyboard.press('Escape');
    await hint.waitFor({ state: 'hidden' });

    const menu = button(t['navigation.menu']);
    await menu.press('Enter');
    const changeLanguage = by('#side [data-action=account-language]');
    await changeLanguage.scrollIntoViewIfNeeded();
    await changeLanguage.press('Enter');
    const profile = by('dialog [data-language-picker=profile]');
    await profile.waitFor();
    await checkLayout(page, 'pseudo-profile');
    for (const tag of ['de', 'ru', 'en']) {
      const option = profile.locator('[data-action=choose-language][data-id=' + tag + ']');
      await option.press('Enter');
      await by('html[lang=' + tag + '] dialog .language-options[aria-busy=false]').waitFor();
      await focused(option);
      assert.equal(await option.getAttribute('aria-pressed'), 'true');
      if (tag !== 'en') await checkLayout(page, tag + '-profile');
    }
    await page.keyboard.press('Escape');
    await profile.waitFor({ state: 'hidden' });
    await focused(changeLanguage);
    const account = by('#side [data-action=account]');
    await account.press('Enter');
    await checkLayout(page, 'pseudo-account');
    const end = button(t['account.end_sessions'], by('dialog'));
    await end.press('Enter');
    const dialog = page.getByRole('dialog', { name: t['account.end_panel_prompt'] });
    await dialog.waitFor();
    await focused(button(t['action.close'], dialog));
    assert.equal(
      (await dialog.locator('p').textContent()).replace(/\s+/g, ' '),
      t['account.end_panel_effect'] + ' ' + t['account.end_warning'],
    );
    await checkLayout(page, 'pseudo-warning');
    for (const key of ['action.cancel', 'account.end_all']) {
      await page.keyboard.press('Tab');
      await focused(button(t[key], dialog));
    }
    await page.waitForFunction(() => {
      const el = document.activeElement;
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    });
    await captureScreen(page, 'pseudo-confirm-320-200');
    for (const tag of ['de', 'ru']) {
      await chooseInDialog(page, tag);
      const local = require('../i18n/locales/' + tag + '/panel.json');
      assert.equal(await by('dialog [data-action=confirm]').innerText(), local['account.end_all']);
      assert((await by('dialog p').innerText()).includes(local['account.end_warning']));
      await checkLayout(page, tag + '-warning');
    }
    await chooseInDialog(page, 'en');
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
    await focused(account);
    await page.keyboard.press('Escape');
    await focused(menu);

    const change = button(t['account.set_password']);
    await change.evaluate((el) => el.scrollIntoView({ block: 'end', behavior: 'instant' }));
    await change.press('Enter');
    const toast = by('#toast.show[role=status]');
    assert.equal(await toast.innerText(), t['account.verify_elsewhere']);
    await focused(change);
    assert(
      await toast.evaluate((el) => {
        const b = el.getBoundingClientRect();
        const focus = document.activeElement.getBoundingClientRect();
        return (
          b.left >= 0 &&
          b.right <= innerWidth &&
          b.top >= 0 &&
          b.bottom < focus.top &&
          b.bottom <= innerHeight &&
          el.scrollWidth <= el.clientWidth + 1 &&
          el.scrollHeight <= el.clientHeight + 1
        );
      }),
      'The notification fits above the focused action even at the bottom of the viewport',
    );
    assert.equal(
      await page.evaluate(async () => (await import('/language.js')).languageDiagnostics().missing),
      0,
    );
    assert.deepEqual(api.commands('auth/logout'), []);
    api.check();
    await finish();
    console.log(
      'ok  expanded account copy, disabled action, keyboard confirmation, warning and toast',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('pseudo_language');
