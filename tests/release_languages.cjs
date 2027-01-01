// Two independent browser contexts, one release snapshot. No real update calls.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const installed = '2.0.0',
  next = '2.1.0-rc.3',
  old = '1.8.4';
const panelBuild = '0.20.0-rc.1';
const polishFallback =
  'Brak zweryfikowanego tłumaczenia tej wersji. Wyświetlamy opis w języku angielskim.';
const text = {
  pl: 'Sprawdź kopie zapasowe',
  en: 'Inspect backups',
  ru: 'Проверьте резервные копии',
  de: 'Sicherungen prüfen',
};
const entry = (version, language) => ({
  version,
  language,
  changes: [text[language] + ' · ' + version],
});
const translated = (version) => ({
  ...entry(version, 'en'),
  translations: { ru: entry(version, 'ru'), de: entry(version, 'de') },
});
// Simulate one additional panel in the second tab only. The production
// registry and files stay untouched. Keep its catalogs local to this test.
async function optionalPanel(page) {
  const registry = structuredClone(require('../i18n/registry.json'));
  const pilot = { tag: 'pl', nativeName: 'Polski', direction: 'ltr', surfaces: ['panel'] };
  registry.locales = [...registry.locales.filter((item) => item.tag !== 'pl'), pilot];
  registry.pluralCategories.pl = ['one', 'few', 'many', 'other'];
  await page.route(origin + '/i18n/registry.json', (r) => r.fulfill({ json: registry }));
  for (const group of registry.surfaces.panel) {
    const json = structuredClone(require('../i18n/locales/en/' + group + '.json'));
    for (const entry of Object.values(json)) {
      if (typeof entry === 'object') entry.few = entry.many = entry.other;
    }
    if (group === 'panel') json['release.english_fallback'] = polishFallback;
    const url = origin + '/i18n/' + registry.version + '/locales/pl/' + group + '.json';
    await page.route(url, (r) => r.fulfill({ json }));
  }
  return () => pilot.surfaces.push('notes');
}

async function checkOptionalNotes(tab) {
  const { page, by, calls, release, choose, edition, expectNotes } = tab;
  const enableNotes = await optionalPanel(page);
  const versions = [installed, next, old];
  const reload = async () => {
    await tab.done(true);
    await page.reload();
    await by('.release-history details summary').click();
    assert.deepEqual(calls.at(-1), ['release', {}]);
  };
  const fallback = async (version) => {
    await expectNotes(version, 'en');
    assert.equal(await edition(version).locator('.note-language').textContent(), polishFallback);
  };
  // Only an approved locale in the registry may supply a translation.
  release.history[0].translations.pl = entry(installed, 'pl');
  await reload();
  await choose('pl');
  for (const version of versions) await fallback(version);

  enableNotes();
  await reload();
  await expectNotes(installed, 'pl');
  assert.equal(await edition(installed).locator('.note-language').textContent(), '');
  await fallback(next);
  await fallback(old);
  const target = by('[name=target][value=second]');
  await target.uncheck();
  const before = structuredClone(calls);
  await choose('de');
  for (const version of versions) await expectNotes(version, 'de');
  await choose('pl');
  await expectNotes(installed, 'pl');
  await fallback(next);
  await fallback(old);
  assert.deepEqual(calls, before);
  assert.equal(await target.isChecked(), false);
  assert.ok(await by('.release-history details').evaluate((el) => el.open));

  // A stale copy must not substitute another version's text.
  release.notes.translations.pl = entry(installed, 'pl');
  await reload();
  await fallback(next);
  await expectNotes(installed, 'pl');
  assert.ok(calls.every(([name]) => name === 'release'));
}

module.exports = async function releaseLanguages(browser) {
  const events = [];
  const tabs = [];
  const open = async (language) => {
    const page = await browser.newPage({ locale: 'en-GB', viewport: { width: 1440, height: 940 } });
    tabs.push(page);
    const api = await fixture(page);
    api.upgrade(panelBuild);
    const done = await startCoverage(
      page,
      tabs.length === 1 ? 'release-languages' : 'release-languages-peer',
    );
    page.setDefaultTimeout(7500);
    page.on('pageerror', (err) => events.push(err.message));
    const by = (s) => page.locator(s);
    const action = (name) => by('[data-action="' + name + '"]:visible').first();
    const edition = (version) => by('[data-release-version="' + version + '"]');
    const session = { owner: 'owner-' + language, language, access_version: 8 };
    const release = {
      current: installed,
      available: next,
      track: 'prerelease',
      pinned: true,
      prerelease_supported: true,
      configured: true,
      rollback: false,
      last: {
        state: 'done',
        message: 'Service check passed',
        labels: { message: { key: 'server.update.done', args: {} } },
      },
      rollback_reason: 'Manual rollback is unavailable.',
      rollback_reason_key: 'server.installer.incompatible',
      official: true,
      checked: 1700000500,
      notes: translated(next),
      history: [translated(installed), translated(old)],
    };
    const nodes = ['local', 'second'].map((id) => ({
      id,
      local: id === 'local',
      online: true,
      control: true,
      updates: true,
      update_available: true,
      name: id === 'local' ? 'panel-fixture' : 'Nord · 🧪',
      version: installed,
    }));
    nodes.push({
      ...nodes[1],
      id: 'legacy',
      name: 'Older installation',
      update_available: false,
      track_unsupported: true,
      track_reason: 'Allow panel updates first.',
      track_reason_key: 'server.rollout.enable_panel',
    });
    const calls = [];
    const reply = (op, fn) =>
      page.route(origin + '/api/v1/' + op, (r) =>
        r.fulfill({ json: fn(r.request().postDataJSON()) }),
      );
    await reply('auth/status', () => ({
      registered: true,
      handoff: true,
      session,
      access_version: 8,
    }));
    await reply('auth/handoff', () => ({ ...session, token: 't'.repeat(43) }));
    await reply('auth/language', (data) => {
      session.language = data.language;
      return data;
    });
    await reply('panel/inbox', () => ({ decisions: 0, unread: 0, items: [] }));
    await reply('nodes/local/package-requirements', () => ({ manager: 'apt', tools: [] }));
    for (const name of [
      'release',
      'start-release',
      'check-release',
      'release-track',
      'rollback-panel',
      'retry-release',
      'update-checks',
    ]) {
      await reply('panel/' + name, (data) => {
        calls.push([name, data]);
        return { release, nodes, checks: true };
      });
    }
    const close = async () => {
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
    };
    const set = async (tag) => {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').press('Enter');
      await by('html[lang=' + tag + '] dialog [aria-pressed=true][data-id=' + tag + ']').waitFor();
    };
    const choose = async (tag) => {
      await action('account').click();
      await set(tag);
      await close();
    };
    const expectNotes = async (version, tag) => {
      const list = edition(version).locator('.release-changes');
      assert.equal(await list.getAttribute('lang'), tag);
      assert.equal(await list.locator('li').first().textContent(), text[tag] + ' · ' + version);
    };
    await page.goto(origin + '/#updates/panel');
    await by('[data-form=handoff] [name=code]').fill('demo');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.release-history').waitFor();
    return {
      page,
      api,
      done,
      by,
      edition,
      action,
      close,
      choose,
      set,
      release,
      nodes,
      calls,
      expectNotes,
    };
  };
  try {
    const first = await open('ru');
    const second = await open('de');
    const { page, by, edition, action, close, choose, set, release, calls, expectNotes } = first;
    // Neither node metadata nor a newer offer identifies this tab's build.
    await second.action('about').click();
    const guide = second.by('dialog a');
    const base = 'https://github.com/Rabb1tof/arivo/blob/v' + panelBuild + '/docs/';
    assert.equal(await guide.getAttribute('target'), '_blank');
    assert.equal(await guide.getAttribute('rel'), 'noopener noreferrer');
    assert.equal((await second.by('dialog b').innerText()).split(' · ')[0], panelBuild);
    await second.action('dialog-language').press('Enter');
    for (const [locale, language, pageName, label] of [
      ['de', 'en', 'README.md', /Handbuch.*English/],
      ['ru', 'ru', 'README.ru.md', /Руководство.*Русский/],
      ['en', 'en', 'README.md', /Operator guide.*English/],
      ['de', 'en', 'README.md', /Handbuch.*English/],
    ]) {
      await second.set(locale);
      assert.equal(await guide.getAttribute('href'), base + pageName);
      assert.equal(await guide.getAttribute('hreflang'), language);
      assert.equal(await second.by('dialog').getByRole('link', { name: label }).count(), 1);
    }
    assert.deepEqual(second.calls, [['release', {}]]);
    await second.action('dialog-language').press('Enter');
    await second.page.setViewportSize({ width: 320, height: 680 });
    await second.by('dialog .wordmark').press('Tab');
    assert(await guide.evaluate((el) => el === document.activeElement));
    for (const size of ['', '32px']) {
      await second.page.evaluate((s) => (document.documentElement.style.fontSize = s), size);
      assert(await second.by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      assert(await guide.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    }
    await second.page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await second.page.setViewportSize({ width: 1440, height: 940 });
    // A closing dialog can briefly keep keyboard focus in WebKit. Simulate
    // one refused focus request in the fixture, without changing production.
    await second.page.evaluate(() => {
      const previous = HTMLElement.prototype.focus;
      HTMLElement.prototype.focus = function (...args) {
        if (this.id === 'arivo-release-heading') {
          HTMLElement.prototype.focus = previous;
          document.body.dataset.skippedFocus = 'true';
          document.activeElement?.blur();
          return;
        }
        return previous.apply(this, args);
      };
    });
    await second.by('dialog [data-action=arivo-versions]').click();
    await second.by('body[data-skipped-focus=true] #arivo-release-heading:focus').waitFor();
    assert.deepEqual(second.calls, [
      ['release', {}],
      ['release', {}],
    ]);
    const history = by('.release-history details');
    await history.locator('summary').click();
    await second.by('.release-history details summary').click();
    for (const version of [next, installed, old]) {
      await expectNotes(version, 'ru');
      await second.expectNotes(version, 'de');
    }
    await by('#view')
      .getByText(/Ручной откат недоступен/)
      .waitFor();
    await second
      .by('#view')
      .getByText(/Manuelles Zurücksetzen ist nicht möglich/)
      .waitFor();
    assert.equal(await by('[data-action=rollback-panel]').count(), 0);
    const blocked = by('[name=target][value=legacy]');
    assert.equal(await blocked.isDisabled(), true);
    await by('#view').getByText('Сначала разрешите обновление панели.').waitFor();
    await by('#view').getByText('Проверка службы пройдена').waitFor();
    await second.by('#view').getByText('Erlauben Sie zuerst Updates der Oberfläche.').waitFor();
    await second.by('#view').getByText('Dienstprüfung bestanden').waitFor();
    const target = by('[name=target][value=second]');
    await target.uncheck();
    await choose('en');
    await by('#view').getByText('Allow panel updates first.').waitFor();
    await by('#view').getByText('Service check passed').waitFor();
    assert.equal(await blocked.isDisabled(), true);
    await by('#view')
      .getByText(/Manual rollback is unavailable/)
      .waitFor();
    assert.equal(await by('[data-action=rollback-panel]').count(), 0);
    for (const version of [next, installed, old]) await expectNotes(version, 'en');
    assert.ok(await history.evaluate((el) => el.open));
    assert.equal(await target.isChecked(), false);
    assert.deepEqual(calls, [['release', {}]]);
    await second.expectNotes(next, 'de');
    await action('plan-release').click();
    await by('dialog strong').filter({ hasText: 'unstable' }).waitFor();
    await action('dialog-language').click();
    await set('de');
    await by('dialog strong').filter({ hasText: 'instabil' }).waitFor();
    assert.match(await by('#modal-title').innerText(), /2\.1\.0-rc\.3/);
    assert.deepEqual(calls, [['release', {}]]);
    await close();
    await expectNotes(installed, 'de');
    assert.equal(await target.isChecked(), false);
    assert.deepEqual(second.calls, [
      ['release', {}],
      ['release', {}],
    ]);
    for (const [w, h] of [
      [320, 680],
      [390, 840],
      [768, 920],
      [1440, 940],
      [680, 320],
      [840, 390],
    ]) {
      await page.setViewportSize({ width: w, height: h });
      for (const scale of [1, 2]) {
        await page.evaluate(
          (z) => (document.documentElement.style.fontSize = 16 * z + 'px'),
          scale,
        );
        const overflow = await page.evaluate(() =>
          [
            ...document.querySelectorAll(
              '.release-layout,.release-history,.release-hero,.release-layout button,.release-changes,.release-edition .tag',
            ),
          ]
            .filter((el) => el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1)
            .map((el) => el.className),
        );
        assert.deepEqual(
          overflow,
          [],
          'Release notes and controls at ' +
            w +
            'px, text scale ' +
            scale +
            ' · ' +
            overflow.join(','),
        );
      }
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      if (w === 320 || w === 1440) {
        await by('.release-history').evaluate((el) => el.scrollIntoView({ block: 'start' }));
        await captureScreen(page, 'release-notes-de-' + w);
      }
    }
    await page.setViewportSize({ width: 1440, height: 940 });
    const reload = async () => {
      await first.done(true);
      await page.reload();
      await by('.release-history').waitFor();
    };
    for (const invalid of [
      null,
      entry(old, 'de'),
      entry(next, 'ru'),
      { ...entry(next, 'de'), changes: ['Ä'.repeat(361)] },
      { ...entry(next, 'de'), changes: ['one', 'extra'] },
    ]) {
      release.notes.translations.de = invalid;
      await reload();
      await expectNotes(next, 'en');
      assert.match(await edition(next).innerText(), /keine geprüfte Übersetzung/);
      assert.match(await edition(next).innerText(), /Englisch/);
      await expectNotes(installed, 'de');
    }
    release.notes = translated(old);
    await reload();
    assert.match(await edition(next).innerText(), /keine geprüften Hinweise/);
    assert.equal(await edition(next).locator('li').count(), 0);
    first.nodes.pop();
    release.available = old;
    release.track = 'stable';
    release.notes = translated(old);
    for (const node of first.nodes) node.update_available = false;
    await reload();
    assert.equal(
      await by('.release-edition').first().getAttribute('data-release-version'),
      installed,
    );
    await expectNotes(installed, 'de');
    await expectNotes(old, 'de');
    assert.equal(await by('[data-action=plan-release]').count(), 0);
    release.available = null;
    release.notes = null;
    release.configured = false;
    await reload();
    await expectNotes(installed, 'de');
    assert.ok(await action('check-release').isDisabled());
    release.history = [{ version: installed, changes: ['Историческая запись'] }];
    await reload();
    assert.match(await edition(installed).innerText(), /Originaltext/);
    assert.equal(await edition(installed).locator('li').innerText(), 'Историческая запись');
    release.history = [entry(installed, 'ru')];
    await reload();
    assert.match(await edition(installed).innerText(), /Originaltext · Русский/);
    assert.ok(calls.every(([name]) => name === 'release'));
    assert.equal(second.calls.length, 2);
    await checkOptionalNotes(second);
    assert.match(await edition(installed).innerText(), /Originaltext · Русский/);
    for (const invalid of ['0.19.0-rc.0', '0.20.0/../../main']) {
      first.api.upgrade(invalid);
      await reload();
      await action('about').click();
      assert.equal(await by('dialog a').count(), 0);
      await close();
    }
    assert.deepEqual(events, []);
    for (const tab of [first, second]) {
      tab.api.check();
      await tab.done();
    }
    console.log(
      'ok  independent_installed_and_available_release_text_full_history_same_version_fallback_and_no_checks_or_approval',
    );
  } finally {
    await Promise.all(tabs.map((tab) => tab.close()));
  }
};
