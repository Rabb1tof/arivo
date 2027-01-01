const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function connections(browser) {
  const page = await browser.newPage({
    viewport: { width: 360, height: 800 },
    hasTouch: true,
    locale: 'ru-RU',
  });
  const api = await fixture(page),
    coverage = await startCoverage(page, 'connection-usage');
  page.setDefaultTimeout(7500);
  api.enablePlacements();
  const by = (s) => page.locator(s);
  const act = (a) => by('[data-action="' + a + '"]:visible').first();
  const go = (hash) => page.goto(origin + '/#' + hash);
  const credentials = {
    kind: 'git',
    target: 'https://forgejo.qa/git/',
    base: 'https://forgejo.qa/git/',
    provider: 'forgejo',
    id: 'opaque-shared',
    label: 'Team',
    project: '',
  };
  const nodes = { local: ['shop:prod', 'shop:dev'], edge: ['blog:prod'] };
  const marker = 'temporary-synthetic-value';
  let holdList;
  let test = 'timeout',
    checkEdge = false;
  const sent = [],
    switched = [];
  const fits = async () =>
    assert(
      await page.evaluate(() =>
        [document.documentElement, document.querySelector('dialog[open]')].every(
          (e) => !e || e.scrollWidth <= e.clientWidth + 1,
        ),
      ),
    );
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  await page.route(origin + '/api/v1/panel/jobs', (r) =>
    r.fulfill({
      json: {
        jobs: [
          { title: 'Nightly apps', targets: ['local'], action: 'updates', source: 'apps' },
          { title: 'Not related', targets: ['edge'], action: 'cleanup' },
        ],
      },
    }),
  );
  await page.route(/\/nodes\/\w+\/source-access$/, async (r) => {
    const node = r.request().url().split('/').at(-2);
    const body = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    assert(Object.hasOwn(nodes, node));
    sent.push([node, body.action]);
    if (body.action === 'list') {
      if (holdList) await holdList;
      return send([credentials]);
    }
    if (body.action === 'usage')
      return send({
        found: true,
        entry: credentials,
        instances: nodes[node],
        autodeploy: node === 'edge' ? [] : ['shop'],
      });
    if (body.action === 'prepare-replacement') {
      assert.equal(body.secret, marker);
      assert.equal(body.replace, credentials.id);
      assert.deepEqual(body.expected_instances, nodes[node]);
      return send({ ticket: node + '-draft', expires: Math.floor(Date.now() / 1000) + 900 });
    }
    assert(!JSON.stringify(body).includes(marker));
    if (body.action === 'verify-replacement') {
      assert.equal(body.ticket, node + '-draft');
      if (node === 'edge' && test === 'timeout')
        return r.fulfill({ status: 504, json: { error: marker } });
      const status = node === 'edge' && test === 'denied' ? 'denied' : 'verified';
      return send({
        items: nodes[node].map((id) => ({ id, status })),
        proof: status === 'verified' ? node + '-proof' : null,
      });
    }
    if (body.action === 'switch-replacement') {
      assert.equal(body.ticket, node + '-draft');
      assert.equal(body.proof, node + '-proof');
      assert.equal(body.confirm, true);
      switched.push(node);
      return node === 'edge'
        ? r.fulfill({ status: 504, json: { error: marker } })
        : send(credentials);
    }
    if (body.action === 'cancel-replacement') return send({ cancelled: true });
    if (body.action === 'refs') {
      if (node === 'edge' && !checkEdge) return r.fulfill({ status: 403, json: { error: marker } });
      assert.equal(body.verify_ref, 'main');
      return send({ commit: 'a'.repeat(40), reference: 'main' });
    }
    throw Error('Unexpected connection action ' + body.action);
  });
  try {
    await go('integrations');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    const open = act('source-profiles');
    for (const change of ['dialog', 'session']) {
      let release;
      holdList = new Promise((resolve) => {
        release = resolve;
      });
      const requested = page.waitForRequest(
        (r) => r.url().endsWith('/source-access') && r.postDataJSON().action === 'list',
      );
      await open.tap();
      await requested;
      if (change === 'dialog') {
        await act('github-account').tap();
        await by('[data-form=github-account]').waitFor();
        await require('./dialog_language.cjs')(page, 'de');
      } else await page.evaluate(() => window.dispatchEvent(new Event('session-ended')));
      release();
      await by('[data-action=source-profiles]:not([data-pending])').waitFor();
      assert.equal(await by('#source-profiles').count(), 0);
      if (change === 'dialog') {
        assert(await by('dialog[open] [data-form=github-account]').isVisible());
        await page.keyboard.press('Escape');
      }
    }
    await coverage(true);
    await page.reload();
    await by('html[lang=ru] [data-action=source-profiles]').first().waitFor();
    holdList = null;
    await act('source-profiles').tap();
    await act('rotate-profile').tap();
    const impact = by('#connection-usage');
    await impact.getByText('blog:prod').waitFor();
    assert.match(await impact.innerText(), /shop:dev/);
    assert.match(await impact.innerText(), /Автодеплой · shop/);
    assert.match(await impact.innerText(), /Nightly apps/);
    assert.match(await impact.innerText(), /Observer · Не проверен/);
    assert.doesNotMatch(await impact.innerText(), /Not related/);
    await fits();
    await captureScreen(page, 'where-used');
    await act('retry-usage').tap();
    await by('dialog [name=replace-node]:enabled').check();
    await act('replace-selected').tap();
    await by('[data-form=grant-save] [name=secret]').fill(marker);
    await by('[data-form=grant-save] [type=submit]').tap();
    const review = by('#replacement-review');
    await review.getByText('Edge · Не проверен').waitFor();
    assert.match(await review.innerText(), /panel-fixture · Подтверждён/);
    assert(await act('switch-candidate').isDisabled());
    assert.equal(switched.length, 0);
    assert(!(await by('body').innerHTML()).includes(marker));
    await page.setViewportSize({ width: 800, height: 360 });
    await fits();
    test = 'denied';
    await act('verify-candidate').tap();
    await review.getByText('Edge · Отказ').waitFor();
    assert(await act('switch-candidate').isDisabled());
    test = 'ok';
    await act('verify-candidate').press('Enter');
    await review.getByText(/Подтверждено назначений · 3/).waitFor();
    assert.equal(switched.length, 0);
    const candidate = await act('switch-candidate').elementHandle();
    const proofs = sent.length;
    await act('dialog-language').click();
    for (const [tag, text] of [
      ['de', 'Bestätigte Zuweisungen'],
      ['en', 'Verified assignments'],
      ['ru', 'Подтверждено назначений'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await review.locator('[role=status]').innerText(), text + ' · 3');
      assert(await candidate.evaluate((el) => el.isConnected && !el.disabled));
      assert.equal(sent.length, proofs);
      assert.equal(switched.length, 0);
      assert(!(await by('body').innerHTML()).includes(marker));
      await fits();
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await fits();
      await candidate.scrollIntoViewIfNeeded();
      assert(
        await candidate.evaluate((el) => {
          const r = el.getBoundingClientRect();
          return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
        }),
      );
      await captureScreen(page, 'usage-' + tag + '-320');
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 800, height: 360 });
    }
    await act('dialog-language').click();
    await act('switch-candidate').press('Enter');
    await review.getByText(/Результат замены неизвестен/).waitFor();
    assert.deepEqual(switched.sort(), ['edge', 'local']);
    assert.match(await review.innerText(), /1 из 2/);
    assert.equal(await by('[data-action=switch-candidate]').count(), 0);
    assert(
      !JSON.stringify(await page.evaluate(() => [localStorage, sessionStorage])).includes(marker),
    );
    await page.keyboard.press('Escape');
    await page.setViewportSize({ width: 1366, height: 840 });
    await go('deploy');
    await by('[data-action=source-kind][data-id=git]').click();
    const form = by('#deploy-form'),
      repo = form.locator('[name=repo]');
    await form.locator('[name=project]').fill('shop');
    await repo.fill('https://forgejo.qa/git/group/app.git');
    assert.equal(await form.locator('[name=branch]').inputValue(), 'main');
    await form.locator('.also-deploy summary').click();
    await form.locator('[name=additional][value=edge]').check();
    await act('git-check-access').click();
    const evidence = form.locator('[data-git-verified]');
    await evidence.getByText(/Edge · Не подтверждён/).waitFor();
    assert.match(await evidence.innerText(), /panel-fixture · Доступ подтверждён/);
    assert(!(await by('body').innerHTML()).includes(marker));
    checkEdge = true;
    await act('git-check-access').click();
    await evidence.getByText(/Edge · Доступ подтверждён/).waitFor();
    assert.equal(await repo.inputValue(), 'https://forgejo.qa/git/group/app.git');
    await form.locator('[name=additional][value=edge]').uncheck();
    assert(await evidence.isHidden());
    assert(!sent.some(([node, action]) => node === 'watch' || action === 'save'));
    api.check();
    await coverage();
    console.log(
      'ok  two-node connection impact, prepare, refusal, retry, partial response and exact Git reference',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('connection_usage');
