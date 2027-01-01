const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function launch(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page),
    coverage = await startCoverage(page, 'launch-impact');
  const by = (s) => page.locator(s);
  const action = (a) => by('[data-action="' + a + '"]:visible').first();
  const base = origin + '/api/v1/',
    local = 'nodes/local/';
  const respond = (url, callback) =>
    page.route(base + url, (r) => r.fulfill({ json: callback(r.request().postDataJSON() || {}) }));
  const id = 'shop:prod',
    destination = 'b'.repeat(64),
    lineage = 'c'.repeat(32),
    release = 'e'.repeat(32);
  const app = {
    id,
    project: 'shop',
    instance: 'prod',
    method: 'compose',
    version: 'release-a',
    branch: 'main',
    template: '',
    repo: 'https://forge.example/git/team/shop.git',
    source: 'compose.yaml',
    directory: '',
    port: 8080,
    domains: ['shop.test'],
    service: 'web',
    variables: ['TOKEN'],
    paths: [],
    config_version: '2'.repeat(64),
    runtime: {
      targets: ['docker:front'],
      primary: 'docker:front',
      running: true,
      endpoint: '127.0.0.1:8080',
      changed: 1770000040,
      lineage,
      release,
    },
  };
  const prior = {
    id,
    snapshot: 'd'.repeat(64),
    lineage,
    release: 'f'.repeat(32),
    checked: 1770000030,
    created: 1770000000,
    bytes: 7381,
    volumes: ['data'],
    exports: [],
    verification: { archive: 1770000010, services: 1770000020, data: 1770000030 },
  };
  const latest = {
    ...prior,
    created: 1770000040,
    checked: 0,
    snapshot: 'a'.repeat(64),
    release,
    verification: { archive: 1770000050, services: 1770000060, data: 0 },
  };
  let offline = true,
    partial = false,
    stale = false;
  const reads = [],
    writes = [];
  await respond('auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'qa', language: 'ru' },
    server_tools: true,
    access_version: 7,
  }));
  await respond('auth/language', ({ language }) => ({ language }));
  const choose = require('./dialog_language.cjs');
  await respond('panel/inbox', () => ({ items: [], unread: 0, decisions: 0 }));
  await respond(local + 'package-requirements', () => ({ manager: 'apt', tools: [] }));
  await respond(local + 'projects', () => [app]);
  await respond(local + 'backup-status', (data) => {
    reads.push(data);
    return {
      installed: true,
      settings: { location: 'fixture' },
      destination,
      backup_protocol: 2,
      data_verification: true,
      partial_index: partial,
      archive_unavailable: offline,
      instances: [{ id, lineage }],
      items: data.snapshot ? [{ ...latest, release: stale ? '0'.repeat(32) : release }] : [latest],
      protection: { id, release, lineage, destination, latest, tested: prior },
    };
  });
  const plan = {
    items: [
      {
        field: 'Запуск · web',
        before: 'npm start',
        after: 'npm run serve',
        change: 'changed',
        effect: 'command',
      },
      {
        field: 'Variable · TOKEN',
        before: 'fixture-private-before',
        after: 'fixture-private-after',
        change: 'changed',
        effect: 'variable',
      },
      {
        field: 'Образ · web',
        before: 'api:1.4',
        after: 'api:1.5',
        change: 'changed',
        effect: 'image',
      },
      {
        field: 'Volumes · web',
        field_id: 'volumes',
        before: 'shop_pgdata:/data',
        after: 'shop_new:/data',
        change: 'changed',
        effect: 'storage',
      },
    ],
    blocked: true,
    instance: id,
    downtime: true,
    targets: app.runtime.targets,
    storage: 'changed',
    current: 'e'.repeat(40),
  };
  const display = {
    'Запуск · web': {
      parts: {
        name: [
          { key: 'server.launch.start', args: {} },
          { key: 'server.value.literal', args: { value: ' · web' } },
        ],
        before: [{ key: 'server.launch.partial', args: { command: 'npm start …' } }],
      },
    },
    'Variable · TOKEN': {
      parts: {
        name: [
          { key: 'server.launch.variable', args: {} },
          { key: 'server.value.literal', args: { value: ' · TOKEN' } },
        ],
        // A forged text field cannot lift the masking on a variable.
        after: [{ key: 'server.value.literal', args: { value: 'fixture-private-label' } }],
      },
    },
  };
  plan.items[0].before = 'npm start … (часть аргументов скрыта)';
  let legacy = true;
  await respond(local + 'project-version', (q) => {
    if (legacy) return { kind: 'git', available: true, latest: 'b'.repeat(40), check: 'old-agent' };
    assert(q.review_targets);
    return {
      kind: 'settings',
      available: false,
      latest: 'a'.repeat(40),
      launch_plan: plan,
      deployment_display: display,
    };
  });
  let unsafe = true;
  await respond(local + 'preview', () => ({
    revision: 'a'.repeat(40),
    hash: 'c'.repeat(64),
    changes: [],
    service: 'web',
    deployment_review: { Сборка: 'сверена' },
    launch_plan: unsafe
      ? plan
      : { ...plan, items: plan.items.slice(0, 3), blocked: false, storage: 'same' },
    launch_guard: unsafe ? undefined : { state: 'initial', proof: 'approved' },
  }));
  await page.route(base + local + 'deploy', (r) => {
    writes.push(r.request().postDataJSON());
    return r.fulfill({
      status: 400,
      json: { error: 'Ветка изменилась после проверки. Проверьте обновления заново' },
    });
  });
  const go = (hash) => page.goto(origin + '/#' + hash);
  const dismiss = () => page.keyboard.press('Escape');
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('#metric-grid').waitFor();
    await go('project/shop%3Aprod');
    const block = by('#view [data-protection]').first();
    await block.getByText('Защита данных').waitFor();
    assert.match(await block.innerText(), /aaaaaaaaaaaa/);
    assert.match(await block.innerText(), /dddddddddddd/);
    assert.match(await block.innerText(), /другой релиз/);
    assert.equal(await block.locator('.good').count(), 0);
    await block.getByText(/Хранилище недоступно/).waitFor();
    assert.equal(await block.locator('[data-action=backup-restore]').count(), 0);
    offline = false;
    await go('projects');
    await block.waitFor({ state: 'detached' });
    await by('[data-action=project][data-id="shop:prod"]').first().waitFor();
    await go('project/shop%3Aprod');
    await block.locator('[data-action=backup-restore]').waitFor();
    await block.locator('summary').first().press('Enter');
    assert.match(await block.innerText(), /Проверка не подтверждена/);
    await action('backup-production-guide').click();
    await by('dialog')
      .getByText(/окна простоя/)
      .waitFor();
    const beforeGuide = reads.length;
    for (const [tag, warning] of [
      ['de', 'Ausfallzeit'],
      ['en', 'downtime'],
      ['ru', 'окна простоя'],
    ]) {
      await choose(page, tag);
      assert((await by('dialog').innerText()).includes(warning));
      assert.equal(await by('dialog code').innerText(), latest.snapshot);
      assert.equal(await by('dialog [type=submit]').count(), 0);
      assert.equal(api.commands('backup-verify').length, 0);
      assert.equal(reads.length, beforeGuide);
      assert.equal(writes.length, 0);
    }
    await dismiss();
    await page.setViewportSize({ width: 360, height: 800 });
    for (const flag of [false, true]) {
      stale = flag;
      await action('backup-restore').tap();
      if (stale) await by('#toast').filter({ hasText: 'Список копий изменился' }).waitFor();
      else {
        await by('[data-form=backup-recover]').waitFor();
        assert.equal(
          await by('[data-form=backup-recover]').getAttribute('data-id'),
          latest.snapshot,
        );
        await dismiss();
      }
      assert.equal(reads.at(-1).snapshot, latest.snapshot);
      assert.equal(api.commands('backup-verify').length, 0);
    }
    partial = true;
    await action('check-project').tap();
    await by('dialog')
      .getByText(/Нет плана/)
      .waitFor();
    assert.equal(await by('dialog [data-action=apply-version]').count(), 0);
    assert.equal(writes.length, 0);
    await dismiss();
    legacy = false;
    await action('check-project').tap();
    await by('#version-review [data-launch-impact]').waitFor();
    const compare = by('#version-review');
    assert.match(await compare.innerText(), /Запуск заблокирован/);
    assert.match(await compare.innerText(), /Сведения неполные/);
    assert.match(await compare.innerText(), /shop_new/);
    assert.match(await compare.innerText(), /TOKEN/);
    assert.doesNotMatch(await compare.innerText(), /fixture-private/);
    assert.equal(await compare.locator('[data-action=apply-version]').count(), 0);
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    const reviewReads = reads.length;
    for (const [tag, blocked, field, reason] of [
      ['en', 'Launch blocked.', 'Launch · web', 'some arguments hidden'],
      ['de', 'Start blockiert.', 'Start · web', 'einige Argumente ausgeblendet'],
      ['ru', 'Запуск заблокирован.', 'Запуск · web', 'часть аргументов скрыта'],
    ]) {
      await choose(page, tag);
      const message = await compare.innerText();
      assert(message.includes(blocked));
      assert(message.includes(field));
      assert(message.includes(reason));
      assert.equal(
        await page.evaluate(
          async () => (await import('/language.js')).languageDiagnostics().missing,
        ),
        0,
      );
      assert.match(message, /shop_new:\/data/);
      assert.match(message, /TOKEN/);
      assert.doesNotMatch(message, /fixture-private/);
      assert.equal(await compare.locator('[data-action=apply-version]').count(), 0);
      assert.equal(writes.length, 0);
      assert.equal(reads.length, reviewReads);
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      assert(
        await page.evaluate(() =>
          [document.documentElement, document.querySelector('dialog[open]')].every(
            (el) => el.scrollWidth <= el.clientWidth + 1,
          ),
        ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize({ width: 360, height: 800 });
    }
    await captureScreen(page, 'review-data-mobile');
    await page.setViewportSize({ width: 800, height: 360 });
    await action('review-settings').tap();
    const form = by('#deploy-form');
    await form.locator('[name=project]').waitFor();
    await page.setViewportSize({ width: 1366, height: 840 });
    await form.locator('[name=version]').fill('keep-draft');
    await form.locator('[data-action=editor-mode][data-id=pro]').click();
    const variable = form.locator('.saved-var[data-key=TOKEN]');
    const show = variable.locator('[data-action=var-show]');
    const chooseForDraft = require('./draft_language.cjs');
    await variable.locator('[data-action=var-remove]').click();
    await chooseForDraft(page, 'de');
    assert.equal(await variable.getAttribute('data-change-type'), 'remove');
    assert.match(await variable.innerText(), /beim Update entfernt/);
    await variable.locator('[data-action=var-undo]').click();
    await variable.locator('[data-action=var-edit]').click();
    const synthetic = 'draft-value-for-check';
    await variable.locator('input').fill(synthetic);
    for (const [tag, label] of [
      ['en', 'Show new value for TOKEN'],
      ['ru', 'Показать новое значение TOKEN'],
    ]) {
      await chooseForDraft(page, tag);
      assert.equal(await variable.getAttribute('data-change-type'), 'edit');
      assert(
        await variable
          .locator('input')
          .evaluate((el, m) => el.value === m && el.type === 'password', synthetic),
      );
      assert.equal(await show.getAttribute('aria-label'), label);
      assert(!(await form.innerText()).includes(synthetic));
      assert.equal(writes.length, 0);
    }
    await show.click();
    assert.equal(await show.getAttribute('aria-label'), 'Скрыть новое значение TOKEN');
    await variable.locator('[data-action=var-undo]').click();
    assert.equal(await variable.locator('input').inputValue(), '');
    assert.equal(await show.getAttribute('aria-label'), 'Показать новое значение TOKEN');
    // Simulate a field label and effect unknown to the browser. The stable
    // variable ID must hide both values on its own.
    plan.items[1].field_id = 'variable';
    plan.items[1].field = 'Umgebungsvariable · TOKEN';
    plan.items[1].effect = 'configuration';
    await form.locator('[data-action=preview]').click();
    await form
      .getByText(/Запуск заблокирован/)
      .first()
      .waitFor();
    assert.equal(await form.getAttribute('data-preview'), null);
    assert.match(await form.innerText(), /Umgebungsvariable/);
    assert.doesNotMatch(await form.innerText(), /fixture-private/);
    assert.equal(writes.length, 0);
    unsafe = false;
    await form.locator('[data-action=preview]').click();
    await by('#deploy-form[data-preview=confirmed]').waitFor();
    assert.equal(await form.locator('[name=version]').inputValue(), 'keep-draft');
    await form.locator('[type=submit]').first().click();
    await form
      .locator('[role=alert]')
      .filter({ hasText: /изменилась/ })
      .first()
      .waitFor();
    assert.equal(writes.length, 1);
    assert.equal(writes[0].launch_guard.proof, 'approved');
    assert.equal(writes[0].reviewed_revision, 'a'.repeat(40));
    assert.equal(await form.locator('[name=version]').inputValue(), 'keep-draft');
    assert.equal(await form.getAttribute('data-preview'), null);
    api.check();
    await coverage();
    console.log(
      'ok  launch evidence, pinned test restore, separate working recovery and stale draft',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('launch_impact');
