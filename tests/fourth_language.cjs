// Check the production selectors at every stage and the built panel on loopback.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

async function selectors(root, expected) {
  const { availableLocales, resolveLocale, formatMessage } = await import(
    pathToFileURL(path.join(root, 'web/language.js')).href
  );
  const read = (file) => JSON.parse(fs.readFileSync(path.join(root, 'i18n', file), 'utf8'));
  const registry = read('registry.json');
  for (const surface of Object.keys(registry.surfaces)) {
    const ready = expected.includes(surface);
    const tags = availableLocales(surface, registry).map((item) => item.tag);
    assert.equal(tags.includes('pl'), ready, surface);
    const resolution = resolveLocale(surface, 'pl', registry);
    assert.equal(resolution.tag, ready ? 'pl' : 'en', surface);
    assert.equal(resolution.reason, ready ? 'selected' : 'unsupported', surface);
  }
  assert.equal(resolveLocale('panel', 'de', registry).tag, 'de');
  assert.equal(resolveLocale('mail', 'en', registry).tag, 'en');
  if (expected.includes('telegram')) {
    const view = {
      tag: 'pl',
      messages: read('locales/pl/shared.json'),
      english: read('locales/en/shared.json'),
      contracts: read('contracts.json'),
    };
    assert.equal(
      formatMessage(view, 'updates.available.count', { count: 22 }),
      'Dostępne są 22 aktualizacje',
    );
    assert.equal(
      formatMessage(view, 'updates.available.count', { count: 1.5 }),
      'Liczba dostępnych aktualizacji: 1,5',
    );
  }
}

async function live() {
  const { chromium } = require('playwright');
  const { phase, origin, password, editions, polish, fallback } = JSON.parse(
    fs.readFileSync(0, 'utf8'),
  );
  const url = new URL(origin);
  assert.equal(url.hostname, '127.0.0.1');
  assert.equal(url.protocol, 'http:');
  assert.equal(url.origin, origin);
  const supported = phase !== 'older';
  const display = supported ? 'pl' : 'en';
  const browser = await chromium.launch({ headless: true });
  try {
    const events = [];
    const saves = [];
    const releases = [];
    const page = await browser.newPage({ locale: 'pl-PL', viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(15000);
    page.on('pageerror', (error) => events.push(error.name));
    await page.route('**/*', (route) => {
      const request = route.request();
      const { origin: target, pathname } = new URL(request.url());
      if (target !== origin) {
        events.push('off-site request');
        return route.abort();
      }
      // Compare only the operation name. A signed-in tab has a private path prefix.
      const op = pathname.replace(/^\/api\/v1\/(?:tab\/[^/]+\/)?/, '');
      if (op === 'auth/language') saves.push(request.postDataJSON().language);
      if (/^panel\/(?:.*release.*|rollback-panel|update-checks)$/.test(op)) {
        releases.push(op);
        if (op !== 'panel/release') return route.abort();
      }
      return route.continue();
    });
    const by = (s) => page.locator(s);
    async function choose(language) {
      const option = by(
        '[data-language-picker]:visible [data-action=choose-language][data-id=' + language + ']',
      );
      await option.press('Enter');
      await by(
        'html[lang=' +
          language +
          '] [data-language-picker]:visible .language-options[aria-busy=false]',
      ).waitFor();
      assert.equal(await option.getAttribute('aria-pressed'), 'true');
    }
    await page.goto(origin + '/#updates/panel');
    await by('[data-form=login]').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'en');
    const entry = by('[data-language-picker=login] select');
    assert.equal(await entry.locator('option[value=pl]').count(), Number(supported));
    if (phase === 'primary') {
      await entry.selectOption('pl');
      await by('html[lang=pl] [data-language-picker=login] select:enabled').waitFor();
      assert.equal(await entry.inputValue(), 'pl');
      assert.equal(await by('h1').innerText(), 'Zaloguj się do Arivo');
    }
    await by('[data-form=login] [name=name]').fill('owner');
    await by('[data-form=login] [name=password]').fill(password);
    await by('[data-form=login] button[type=submit]').click();
    await by('.release-history').waitFor();
    const previous = display;
    assert.equal(await by('html').getAttribute('lang'), previous);
    const history = by('.release-history details');
    await history.locator('summary').click();
    const before = [...releases];
    await by('#side [data-action=account-language]').click();
    const picker = by('dialog [data-language-picker]');
    await picker.waitFor();
    assert.equal(await picker.locator('[aria-pressed=true]').getAttribute('data-id'), previous);
    assert.equal(await picker.locator('[data-id=pl]').count(), Number(supported));
    if (phase === 'primary') {
      await picker.locator('.language-options[aria-busy=false]').waitFor();
      assert.deepEqual(saves, ['pl']);
      await choose('de');
      await choose('pl');
    }
    if (supported)
      assert.equal(await picker.locator('.language-options').getAttribute('aria-label'), 'Język');
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.equal(await by('html').getAttribute('lang'), display);
    assert.ok(await history.evaluate((element) => element.open));
    assert.deepEqual(releases, before);
    assert.deepEqual(saves, phase === 'primary' ? ['pl', 'de', 'pl'] : []);
    assert.deepEqual(releases, ['panel/release']);
    if (supported) assert.equal(await by('.release-history h2').innerText(), 'Co nowego');
    const rows = await by('.release-history [data-release-version]').evaluateAll((nodes) =>
      nodes.map((node) => ({
        version: node.dataset.releaseVersion,
        language: node.querySelector('.release-changes')?.lang,
        changes: [...node.querySelectorAll('.release-changes li')].map((line) => line.textContent),
        label: node.querySelector('.note-language')?.textContent,
      })),
    );
    assert.deepEqual(
      rows.map((item) => item.version),
      editions.map((item) => item.version),
    );
    for (const [index, row] of rows.entries()) {
      const local = supported && row.version === '0.1.0';
      assert.equal(row.language, local ? 'pl' : 'en', row.version);
      assert.equal(row.label, supported && !local ? fallback : '', row.version);
      assert.deepEqual(row.changes, local ? polish : editions[index].changes, row.version);
    }
    assert.deepEqual(events, []);
    console.log('ok  real browser sign-in, profile and exact version history · ' + phase);
  } finally {
    await browser.close();
  }
}

const [mode, root, ...expected] = process.argv.slice(2);
assert.ok(mode === 'selectors' || mode === 'browser');
(mode === 'selectors' ? selectors(root, expected) : live()).catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
