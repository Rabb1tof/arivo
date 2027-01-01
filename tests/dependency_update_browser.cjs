// Consume only fixture responses. No checkout or deployment happens in this suite.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize(),
    mobile = { width: 360, height: 800 };
  const by = (s) => page.locator(s);
  const act = (name, id = '') =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const id = 'notes:prod',
    before = '8'.repeat(40),
    next = '9'.repeat(40),
    image = 'sha256:' + '1'.repeat(64),
    digest = 'sha256:' + '2'.repeat(64);
  const oldRelease = 'a'.repeat(32),
    newRelease = 'b'.repeat(32);
  const app = {
    id,
    version: '1.0',
    project: 'notes',
    instance: 'prod',
    method: 'docker',
    service: 'app',
    repo: 'https://git.example.test/team/notes',
    branch: 'main',
    source: 'Dockerfile',
    port: 8080,
    domains: ['app.example.test'],
    ports: [],
    variables: [],
    runtime: {
      release: oldRelease,
      revision: before,
      running: true,
      targets: [],
      changed: 1770000000,
    },
  };
  const actions = [],
    checks = [];
  const routes =
    /\/nodes\/local\/(projects|installed-recipe|dependencies|dependency-plan|dependency-apply|project-result)$/;
  let fail = true,
    attempts = 0,
    request;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop(),
      d = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'projects') return send([app]);
    if (op === 'installed-recipe') {
      assert.equal(d.id, app.id);
      return send({ id: app.template, release: app.runtime.release });
    }
    if (op === 'dependencies') {
      const reported = app.runtime.release === oldRelease && !!app.repo;
      const artifact = app.repo ? app.runtime.revision : image;
      return send({
        id,
        release: app.runtime.release,
        artifacts: [{ artifact, label: app.repo ? 'Git' : 'Docker', count: reported ? 1 : 0 }],
        artifact,
        files: reported ? ['Отчёт CI'] : [],
        checked: 1770000000,
        warnings: [],
        items: reported
          ? [
              {
                name: 'previous-sbom-only',
                version: '1.0',
                ecosystem: 'npm',
                source: 'CI',
                findings: [],
              },
            ]
          : [],
        total: reported ? 1 : 0,
        offset: 0,
        reported,
        has_git: !!app.repo,
      });
    }
    if (op === 'dependency-plan') {
      checks.push(d);
      const git = !!app.repo;
      return send({
        ...d,
        changed: d.reference !== 'main',
        plan: 'checked-' + checks.length,
        expires: Math.floor(Date.now() / 1000) + 900,
        build: git,
        http: true,
        volumes: 0,
        artifacts: [
          {
            label: git ? 'Git' : 'Docker',
            current: git ? before : image,
            target: git ? next : digest,
            manifest: git ? '' : digest,
          },
        ],
        diff: git
          ? {
              available: true,
              count: 1,
              files: ['package-lock.json'],
              before: 1,
              after: 1,
              rows: [{ name: 'test-lib', ecosystem: 'npm', before: '1.2.0', after: '1.2.1' }],
            }
          : {
              available: false,
              reason: 'The image manifest has no library list.',
              labels: { reason: { key: 'server.dep_update.image', args: {} } },
            },
      });
    }
    if (op === 'dependency-apply') {
      assert.equal(r.request().headers()['x-arivo-task'], '1');
      actions.push(d);
      request = d.request_id;
      attempts = 0;
      return send({ accepted: true, request_id: request });
    }
    assert.equal(d.id, request);
    if (!attempts++) return send({ state: 'running' });
    if (fail)
      return send({ state: 'failed', error: 'Ветка изменилась. Выполните проверку заново.' });
    app.runtime = { ...app.runtime, revision: next, previous: oldRelease, release: newRelease };
    app.branch = next;
    return send({
      state: 'done',
      result: {
        id,
        version: next.slice(0, 12),
        revision: next,
        healthy: true,
        release: newRelease,
        http: true,
      },
    });
  });
  const open = async () => {
    await nav('projects');
    await act('project', id).click();
    await act('dependency-open', id).click();
    await by('#dependency-list').waitFor();
  };
  const choose = async () => {
    await act('dependency-update').click();
    await by('dialog [name=reference]').fill(next);
    await submit('dependency-choose');
    await by('#dependency-review')
      .getByText(/test-lib/)
      .waitFor();
  };
  try {
    await open();
    await by('#dependency-list')
      .getByText(/previous-sbom-only/)
      .waitFor();
    await act('dependency-update').click();
    assert.equal(await by('dialog [name=reference]').inputValue(), 'main');
    assert.equal(checks.length, 0);
    await submit('dependency-choose');
    await by('dialog')
      .getByText(/уже запущена/)
      .waitFor();
    assert.equal(await by('[data-form=dependency-approve]').count(), 0);
    await act('dependency-change').click();
    await by('dialog [name=reference]').fill('release/candidate');
    await submit('dependency-choose');
    await by('#dependency-review')
      .getByText(/test-lib/)
      .waitFor();
    assert.equal(actions.length, 0);
    await assertNoOverflow(page);
    await shot('dependency-update-desktop');
    const approval = await by(
      'dialog [data-form=dependency-approve] [type=submit]',
    ).elementHandle();
    const inspected = checks.length;
    await act('dialog-language').click();
    for (const [tag, word] of [
      ['de', 'Update bestätigen'],
      ['en', 'Confirm update'],
      ['ru', 'Подтвердить обновление'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await approval.innerText(), word);
      assert.equal(actions.length, 0);
      assert.equal(checks.length, inspected);
      const review = await by('#dependency-review').innerText();
      for (const value of [
        'release/candidate',
        'package-lock.json',
        'test-lib',
        '1.2.0',
        '1.2.1',
      ]) {
        assert.ok(review.includes(value), value);
      }
      assert.doesNotMatch(review, /L-WEB-01/);
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      await assertNoOverflow(page);
      assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      await approval.scrollIntoViewIfNeeded();
      assert(
        await approval.evaluate((el) => {
          const r = el.getBoundingClientRect();
          return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
        }),
      );
      await shot('dependency-review-' + tag + '-320');
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize(wide);
    }
    await act('dialog-language').click();
    await submit('dependency-approve');
    await by('dialog [role=alert]').filter({ hasText: 'Ветка изменилась' }).waitFor();
    assert.equal(actions.length, 1);
    assert.equal(actions[0].plan, 'checked-2');
    assert.equal(actions[0].reference, 'release/candidate');
    assert.equal(actions[0].release, oldRelease);
    assert.equal(actions[0].confirm, true);
    await act('dependency-fresh').click();
    await by('#dependency-list')
      .getByText(/previous-sbom-only/)
      .waitFor();
    fail = false;
    await page.setViewportSize(mobile);
    await choose();
    await by('dialog summary').first().click();
    await by('dialog')
      .getByText('После · ' + next)
      .waitFor();
    await assertNoOverflow(page);
    await shot('dependency-update-mobile');
    await submit('dependency-approve');
    await by('#dependency-progress').waitFor();
    await by('dialog').getByText('Приложение обновлено').waitFor();
    assert.equal(actions.length, 2);
    assert.equal(actions[1].plan, 'checked-3');
    assert.equal(actions[1].reference, next);
    assert.equal(
      await by('#dependency-list')
        .getByText(/previous-sbom-only/)
        .count(),
      0,
    );
    await act('dependency-fresh').click();
    await by('#dependency-list')
      .getByText(/нет отчёта/)
      .waitFor();
    await by('#dependency-list').getByText(next).waitFor();
    await assertNoOverflow(page);
    await page.setViewportSize(wide);
    app.repo = '';
    app.branch = '';
    app.source = 'registry.example.test/team/notes:latest';
    await open();
    await act('dependency-update').click();
    assert.equal(await by('dialog [name=reference]').inputValue(), app.source);
    await submit('dependency-choose');
    await by('dialog')
      .getByText(/Сравнение библиотек недоступно/)
      .waitFor();
    const imageReviews = checks.length;
    for (const [tag, reason] of [
      ['de', 'keine Bibliotheksliste'],
      ['en', 'no library list'],
      ['ru', 'нет списка библиотек'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      const text = await by('dialog').innerText();
      assert(text.includes(reason) && text.includes('SBOM'));
      assert.equal(checks.length, imageReviews);
      assert.equal(actions.length, 2);
    }
    await page.keyboard.press('Escape');
    app.template = 'gitea';
    app.method = 'compose';
    await open();
    await act('recipe-review', id).waitFor();
    assert.equal(await act('dependency-update').count(), 0);
    assert.equal(actions.length, 2);
  } finally {
    if (await by('dialog[open]').count()) await page.keyboard.press('Escape');
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  choose reviewed branch, changed head, confirmed SHA, progress, fresh report, image and template safety',
  );
};
