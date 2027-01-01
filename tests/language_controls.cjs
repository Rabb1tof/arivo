// Real browser rendering with local assets and an isolated fixture document.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { fixture, origin, languageAssets } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
// WebKit can hide cookies from intercepted Playwright requests. Verify
// what a real loopback server receives, including a positive control.
async function transport(browser) {
  const seen = [];
  let hadCookie = false;
  let attempts = 0;
  const server = require('node:http').createServer((req, res) => {
    if (req.url === '/') {
      res.writeHead(200, {
        'Content-Type': 'text/html',
        'Set-Cookie': 'fixture-proof=synthetic; Path=/api/v1/; HttpOnly; SameSite=Strict',
      });
      res.end('<!doctype html><body>Arivo</body>');
      return;
    }
    if (req.url === '/api/v1/status') {
      hadCookie = req.headers.cookie?.includes('fixture-proof=synthetic');
      res.writeHead(204).end();
      return;
    }
    if (req.url === '/language.js') {
      res.writeHead(200, { 'Content-Type': 'text/javascript' });
      res.end(fs.readFileSync(path.join(__dirname, '..', 'web', 'language.js')));
      return;
    }
    const asset = languageAssets.get(req.url.slice(1));
    if (!asset) {
      res.writeHead(404).end();
      return;
    }
    seen.push({ cookie: !!req.headers.cookie, auth: !!req.headers.authorization });
    if (asset === 'locales/de/panel.json' && ++attempts === 1) {
      res.writeHead(503).end();
      return;
    }
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(fs.readFileSync(path.join(__dirname, '..', 'i18n', asset)));
  });
  const page = await browser.newPage();
  try {
    await new Promise((resolve, reject) =>
      server.once('error', reject).listen(0, '127.0.0.1', resolve),
    );
    await page.goto('http://127.0.0.1:' + server.address().port + '/');
    const data = await page.evaluate(async () => {
      await fetch('/api/v1/status');
      const originalFetch = window.fetch;
      window.fetch = (url, options) => {
        const request = new Request(url, options);
        if (request.credentials !== 'omit') throw Error('Missing credential isolation');
        return originalFetch(request);
      };
      const i = await import('/language.js');
      i.activateLanguage(await i.prepareLanguage('en'));
      let failed = false;
      try {
        await i.prepareLanguage('de');
      } catch {
        failed = true;
      }
      const original = i.currentLocale();
      i.activateLanguage(await i.prepareLanguage('de'));
      window.fetch = originalFetch;
      return [failed, original, i.currentLocale()];
    });
    assert.deepEqual(data, [true, 'en', 'de']);
    assert.equal(attempts, 2);
    assert.equal(hadCookie, true);
    assert(seen.length > 1 && seen.every((row) => !row.cookie && !row.auth));
  } finally {
    await page.close();
    server.close();
    server.closeAllConnections();
  }
}

module.exports = async function languageControls(browser) {
  await transport(browser);
  const page = await browser.newPage({ viewport: { width: 390, height: 780 }, locale: 'de-DE' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'language-controls');
  const headers = [];
  page.on('request', (req) => {
    if (req.url().includes('/i18n/'))
      headers.push(
        req.allHeaders().then((h) => ({
          path: new URL(req.url()).pathname,
          cookie: !!h.cookie,
          auth: !!h.authorization,
        })),
      );
  });
  await page.route(origin + '/language-fixture', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: '<!doctype html><html><head><title>Arivo</title><link rel="stylesheet" href="/components.css"></head><body><main></main><div id="toast"></div><dialog id="modal"></dialog></body></html>',
    }),
  );
  try {
    await page.goto(origin + '/language-fixture');
    const result = await page.evaluate(async () => {
      const i = await import('/language.js');
      const {
        html,
        paint,
        button,
        toast,
        bytes,
        number,
        duration,
        status,
        form,
        help,
        initActions,
      } = await import('/components.js');
      initActions();
      const t = i.phrase;
      const english = await i.prepareLanguage();
      i.activateLanguage(english);
      const root = document.querySelector('main');
      const untrusted = '</b><img src=x onerror=alert(1)> {language} Отмена';
      const malicious = t('language.saved', { language: untrusted });
      paint(
        root,
        html`<article>
          <div id="raw">${untrusted}</div>
          <output id="text">${malicious}</output>
          <p id="mixed">${t('action.save')} · ${t('action.cancel')}</p>
          <input
            id="draft"
            placeholder="${t('language.choice')}"
            title="${malicious}"
            value="${untrusted}"
          />
          ${button('keep', t('action.save'), { id: 'Отмена' })}
          <small id="status">${t('action.save')}</small>
          <div id="preview"></div>
          <div id="values">${number(1200.5)} · ${bytes(1.5 * 1024 ** 2)} · ${duration(180)}</div>
          <div id="state">${status(true)}</div>
          <div class="console" id="empty" role="log" data-empty="${t('log.no_lines')}"></div>
          ${form('demo', help(t('action.save')))}
        </article>`,
      );
      const get = (id) => document.getElementById(id);
      const input = get('draft');
      const action = root.querySelector('button');
      input.value = 'Отмена';
      input.focus();
      input.setSelectionRange(1, 3);
      get('status').textContent = 'Отмена';
      const originalLabel = action.getAttribute('aria-label');
      i.setLabel(action, 'title', i.joinText(t('action.save'), ' · ', 'Отмена'));
      i.setText(get('preview'), t('action.cancel'));
      toast(t('language.saving'));
      i.activateLanguage(await i.prepareLanguage('de_DE'));
      const read = () => ({
        lang: document.documentElement.lang,
        dir: document.documentElement.dir,
        mixed: get('mixed').innerText,
        raw: get('raw').textContent,
        status: get('status').textContent,
        text: get('text').textContent,
        placeholder: input.placeholder,
        hint: input.title,
        preview: get('preview').innerText,
        values: get('values').textContent.trim(),
        state: get('state').textContent.trim(),
        submit: root.querySelector('[type=submit]').innerText,
        empty: get('empty').dataset.empty,
        pseudo: getComputedStyle(get('empty'), '::before').content,
        title: action.title,
        label: action.getAttribute('aria-label'),
        target: action.dataset.id,
        same: input === document.activeElement && input === get('draft'),
        value: input.value,
        selection: [input.selectionStart, input.selectionEnd],
        injected: !!root.querySelector('img'),
      });
      const german = read();
      german.updated = i.translated('updates.available.count', { count: 21 });
      german.missing = i.languageDiagnostics().missing;
      action.title = 'a different value from the controller';
      const preview = await i.prepareLanguage('ru', 'mail');
      const stillGerman = i.currentLocale();
      i.activateLanguage(english);
      const restored = read();
      root.querySelector('[data-action=help]').focus();
      const bubble = document.querySelector('[role=tooltip]');
      const tipBefore = bubble?.innerText;
      i.activateLanguage(await i.prepareLanguage('de'));
      const tipAfter = bubble?.innerText;
      const forbidden = [];
      for (const value of [
        html`<a href="${malicious}">link</a>`,
        html`<button data-action="${t('action.save')}">save</button>`,
        html`<input value="${malicious}" />`,
        html`<textarea>${malicious}</textarea>`,
      ]) {
        try {
          paint(document.createElement('div'), value);
          forbidden.push(false);
        } catch {
          forbidden.push(true);
        }
      }
      return {
        untrusted,
        originalLabel,
        tipBefore,
        tipAfter,
        german,
        stillGerman,
        restored,
        forbidden,
        mail: i.formatMessage(preview, 'delivery.check'),
      };
    });
    const { german, restored, untrusted } = result;
    assert.equal(result.originalLabel, 'Save');
    assert.equal(result.tipBefore, 'Save');
    assert.equal(result.tipAfter, 'Speichern');
    assert.equal(restored.empty, 'No lines to display');
    assert.equal(german.empty, 'Keine Zeilen zum Anzeigen');
    assert.ok(german.pseudo.includes(german.empty));
    assert.ok(restored.pseudo.includes(restored.empty));
    assert.equal(restored.submit, 'Save');
    assert.equal(german.submit, 'Speichern');
    assert.equal(restored.state, 'Running');
    assert.equal(german.state, 'Läuft');
    assert.match(german.values, /1\.200,5 · 1,5 MiB · 3/);
    assert.match(restored.values, /1,200\.5 · 1\.5 MiB · 3/);
    assert.equal(result.stillGerman, 'de');
    assert.equal(result.mail, 'Arivo · Проверка подключения');
    assert.equal(german.lang, 'de');
    assert.equal(german.updated, '21 Updates verfügbar');
    assert.equal(german.missing, 0);
    assert.equal(german.mixed, 'Speichern · Abbrechen');
    assert.equal(german.label, 'Speichern');
    assert.equal(german.title, 'Speichern · Отмена');
    assert.equal(german.preview, 'Abbrechen');
    assert.equal(german.placeholder, 'Sprache');
    assert.equal(restored.mixed, 'Save · Cancel');
    assert.equal(restored.title, 'a different value from the controller');
    assert.equal(restored.placeholder, 'Language');
    assert.deepEqual(result.forbidden, [true, true, true, true]);
    for (const state of [german, restored]) {
      assert.equal(state.dir, 'ltr');
      assert.equal(state.raw, untrusted);
      assert.equal(state.status, 'Отмена');
      assert.equal(state.value, 'Отмена');
      assert.equal(state.target, 'Отмена');
      assert.deepEqual(state.selection, [1, 3]);
      assert(state.text.includes(untrusted) && state.hint.includes(untrusted));
      assert(state.same && !state.injected);
    }
    const checks = [];
    const original = 'Handler · <span>unavailable</span>';
    await page.route(origin + '/api/v1/test-failure', (r) => {
      const kind = r.request().postDataJSON().kind;
      checks.push(kind);
      return r.fulfill({
        status: 409,
        json: {
          code: 'backup_reconfirm',
          state: 'unknown',
          error: kind === 'fallback' ? { unexpected: true } : original,
          ...(kind === 'localized' ? { presentation: { key: 'server.api.denied', args: {} } } : {}),
        },
      });
    });
    const validation = await page.evaluate(async () => {
      const { request } = await import('/client.js');
      const { reviewIncludesComposeLogs } = await import('/legacy.js');
      const i = await import('/language.js');
      const english = await i.prepareLanguage('en');
      const german = await i.prepareLanguage('de');
      i.activateLanguage(english);
      const failures = [];
      for (const check of [
        () => request('test-failure', { kind: 'fallback' }),
        () => request('test-failure', { kind: 'external' }),
        () => request('test-failure', { kind: 'localized' }),
        () => reviewIncludesComposeLogs({ deployment_fields: 'bad' }),
      ]) {
        try {
          await check();
        } catch (e) {
          const output = document.body.appendChild(document.createElement('output'));
          output.setAttribute('role', 'alert');
          i.setText(output, i.errorText(e));
          failures.push({ e, output });
        }
      }
      const read = () =>
        failures.map(({ e, output }) => ({
          message: e.message,
          text: output.textContent,
          nodes: output.children.length,
          code: e.code,
          unknown: e.unknownOutcome,
          status: e.status,
          apiError: e.apiError,
        }));
      const before = read();
      i.activateLanguage(german);
      return { before, after: read() };
    });
    assert.deepEqual(checks, ['fallback', 'external', 'localized']);
    const { before, after } = validation;
    assert.equal(before.length, 4);
    assert.equal(before[0].text, 'Request failed · 409');
    assert.equal(after[0].text, 'Anfrage fehlgeschlagen · 409');
    assert.equal(before[1].text, original);
    assert.equal(after[1].text, original);
    assert.equal(before[2].text, 'You do not have access to this operation or target');
    assert.equal(after[2].text, 'Sie haben keinen Zugriff auf diesen Vorgang oder dieses Ziel');
    assert.match(before[3].text, /which fields changed/);
    assert.match(after[3].text, /geänderten Felder/);
    assert.deepEqual(
      after.map((v) => v.message),
      before.map((v) => v.message),
    );
    for (const [i, row] of after.slice(0, 3).entries()) {
      assert.equal(row.status, 409);
      assert.equal(row.code, 'backup_reconfirm');
      assert.equal(row.unknown, true);
      assert.equal(row.apiError, i > 0);
      assert.equal(row.nodes, 0);
    }
    const requests = await Promise.all(headers);
    assert(requests.length > 1 && requests.every((r) => !r.cookie && !r.auth));
    assert.equal(requests.length, new Set(requests.map((r) => r.path)).size);
    assert(
      !requests.some((r) => r.path.endsWith('/cli.json') || r.path.endsWith('/ru/panel.json')),
    );
    api.check();
    await hits();
    console.log(
      'ok  offline catalogs, explicit bindings, literal user input and separate preview locale',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('language_controls');
