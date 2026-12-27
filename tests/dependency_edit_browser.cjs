const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, saveCoverage }) => {
  const view = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (a, id) =>
    by('[data-action="' + a + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (f) => by('[data-form="' + f + '"] button[type=submit]').click();
  const id = 'notes:prod',
    sha = '7'.repeat(40),
    commit = '1'.repeat(40),
    release = 'b'.repeat(32);
  const repo = 'https://git.example.test/prefix/team/notes.git';
  const app = {
    id,
    project: 'notes',
    instance: 'prod',
    version: '1.2.0',
    repo,
    branch: 'main',
    source: 'Dockerfile',
    method: 'docker',
    service: 'app',
    port: 8080,
    domains: [],
    ports: [],
    variables: [],
    runtime: { revision: sha, release, running: true, targets: [], changed: 1770000000 },
  };
  const items = [
    {
      ecosystem: 'pypi',
      name: 'sample',
      version: '1.2.0',
      source: 'requirements.txt',
      editable: true,
      findings: [{ code: 'ADV-17', fixed: '1.2.1', state: 'review' }],
    },
    {
      ecosystem: 'npm',
      name: 'widget',
      version: '2.0.0',
      source: 'package-lock.json',
      editable: true,
      findings: [],
    },
    {
      ecosystem: 'npm',
      name: 'readonly',
      version: '4.0.0',
      source: 'Отчёт CI',
      editable: false,
      findings: [],
    },
  ];
  const info = {
    id,
    release,
    artifact: sha,
    artifacts: [{ artifact: sha, label: 'Git', count: 3 }],
    files: items.map((v) => v.source),
    warnings: [],
    reported: true,
    checked: 1770000000,
    has_git: true,
    offset: 0,
  };
  const approval = {
    repo,
    branch: 'arivo-deps-' + '2'.repeat(20),
    plan: '9'.repeat(64),
    files: ['requirements.txt', 'package.json', 'package-lock.json'],
  };
  const review = {
    id,
    release,
    artifact: sha,
    base: 'main',
    approval,
    provider: 'gitea',
    installation: 'https://git.example.test/prefix/',
    compare: repo.slice(0, -4) + '/compare/main...' + approval.branch,
    diff: [
      {
        path: 'requirements.txt',
        lines: [{ name: 'sample', field: '==', before: '1.2.0', after: '1.2.1' }],
      },
      {
        path: 'package.json',
        lines: [{ name: 'widget', field: 'dependencies', before: '2.0.0', after: '2.1.0' }],
      },
      {
        path: 'package-lock.json',
        lines: [
          { name: 'widget', field: 'packages[""] · dependencies', before: '2.0.0', after: '2.1.0' },
          { name: 'widget', field: 'packages · version', before: '2.0.0', after: '2.1.0' },
          {
            name: 'widget',
            field: 'packages · integrity',
            before: 'sha512-' + 'a'.repeat(88),
            after: 'sha512-' + 'b'.repeat(88),
          },
        ],
      },
    ],
  };
  const completed = { commit, branch: approval.branch, verified: true, base_current: true };
  const pending = {
    id: 'notification',
    operation_id: 'operation-review',
    title: 'Создать ветку обновления зависимостей',
    operation: 'node.dependency-branch',
    node: 'local',
    actor: 'automation',
    created: 1770000000,
    expires: 1770000900,
    can_decide: true,
    summary: { git_change: review },
    state: 'pending',
  };
  const plans = [],
    writes = [],
    decisions = [];
  const routes =
    /\/(?:nodes\/local\/(?:projects|dependencies|dependency-branch-plan|dependency-branch)|panel\/(?:inbox|decision))$/;
  await page.route(routes, async (route) => {
    const op = route.request().url().split('/').pop();
    const d = route.request().postDataJSON();
    const send = (json) => route.fulfill({ json });
    if (op === 'projects') return send([app]);
    if (op === 'dependencies') {
      const chosen = items.filter((c) => c.name.includes(d.query || ''));
      return send({ ...info, items: chosen, total: chosen.length });
    }
    if (op === 'dependency-branch-plan') {
      plans.push(d);
      return send(review);
    }
    if (op === 'dependency-branch') {
      writes.push(d);
      return send(completed);
    }
    if (op === 'inbox')
      return send({ items: decisions.length ? [] : [pending], unread: 1, decisions: 1 });
    if (op === 'decision') {
      decisions.push(d);
      return send({ result: completed, state: 'done' });
    }
  });
  const check = async () => {
    await assertNoOverflow(page);
    assert(
      await by('dialog[open]').evaluate((d) => d.scrollWidth <= d.clientWidth + 1),
      'dialog overflow at ' + page.viewportSize().width,
    );
  };
  try {
    await saveCoverage(true);
    await nav('projects');
    await act('project', id).click();
    await act('dependency-open').click();
    await act('dependency-select').click();
    const selected = by('[data-change=dependency-pick]');
    assert.equal(await selected.count(), 2);
    await selected.first().check();
    await by('[data-form=dependency-filter] [name=query]').fill('widget');
    await submit('dependency-filter');
    await page.waitForFunction(
      () => document.querySelectorAll('[data-change=dependency-pick]').length === 1,
    );
    await selected.first().check();
    await act('dependency-versions').click();
    await by('[name=target0]').fill('1.2.1');
    await by('[name=target1]').fill('2.1.0');
    await submit('dependency-branch-plan');
    await by('dialog [role=alert]')
      .getByText(/разрешите проверку/)
      .waitFor();
    assert.equal(plans.length, 0);
    await by('[name=public_npm]').check();
    await submit('dependency-branch-plan');
    await by('[data-form=dependency-publish]').waitFor();
    assert.equal(plans[0].changes.length, 2);
    assert(plans[0].public_npm && !plans[0].write && !writes.length);
    assert.equal(
      await by('dialog a').first().getAttribute('href'),
      'https://git.example.test/prefix/user/settings/applications',
    );
    await check();
    await shot('dependency-diff');
    await act('dependency-revise').click();
    assert.equal(await by('[name=target1]').inputValue(), '2.1.0');
    await page.setViewportSize({ width: 320, height: 680 });
    await check();
    await shot('dependency-versions-mobile');
    await by('[name=public_npm]').check();
    await submit('dependency-branch-plan');
    await by('[data-form=dependency-publish]').waitFor();
    await by('dialog summary').click();
    await check();
    await by('dialog [name=login]').fill('writer');
    await by('dialog [name=token]').fill('test-once-secret');
    await submit('dependency-publish');
    await by('dialog [role=alert]')
      .getByText(/подтвердите/)
      .waitFor();
    assert.equal(writes.length, 0);
    await by('dialog [name=confirm]').check();
    await page.setViewportSize({ width: 375, height: 780 });
    await check();
    await shot('dependency-confirm-mobile');
    await submit('dependency-publish');
    await act('dependency-update', commit).waitFor();
    assert.equal(writes.length, 1);
    assert.deepEqual(writes[0].approval, approval);
    assert.deepEqual(writes[0].changes, plans[1].changes);
    assert.equal(writes[0].write.token, 'test-once-secret');
    assert(writes[0].request_id && writes[0].confirm);
    assert.equal(await by('dialog a').first().getAttribute('href'), review.compare);
    assert(
      !(
        await page.evaluate(() =>
          JSON.stringify([localStorage, sessionStorage, document.body.innerText]),
        )
      ).includes('test-once-secret'),
    );
    await check();
    await shot('dependency-created-mobile');
    await act('dependency-update', commit).click();
    await by('[data-form=dependency-choose]').waitFor();
    assert.equal(await by('dialog [name=reference]').inputValue(), commit);
    await check();
    assert.equal(writes.length, 1);
    await page.keyboard.press('Escape');
    await page.setViewportSize(view);
    await act('inbox').click();
    await act('review-op').click();
    await by('dialog').getByText('automation').waitFor();
    await by('dialog [name=login]').fill('owner');
    await by('dialog [name=token]').fill('owner-local-fixture');
    await by('dialog [name=confirm]').check();
    await submit('dependency-publish');
    await by('dialog').getByText('Ветка создана').waitFor();
    assert.deepEqual(decisions, [
      {
        id: 'operation-review',
        approve: true,
        confirm: true,
        write: { login: 'owner', token: 'owner-local-fixture' },
      },
    ]);
    assert.equal(await by('dialog [data-action=dependency-update]').count(), 0);
    await act('close').click();
    app.repo = 'ssh://git@github.com/team/notes.git';
    review.provider = 'github';
    review.installation = 'https://github.com/';
    approval.repo = 'https://github.com/team/notes.git';
    await nav('projects');
    await act('project', id).click();
    await act('dependency-open').click();
    await act('dependency-select').click();
    await selected.first().check();
    await act('dependency-versions').click();
    await by('[name=target0]').fill('1.2.1');
    await submit('dependency-branch-plan');
    await by('[data-form=dependency-publish]').waitFor();
    const url = new URL(await by('dialog a').first().getAttribute('href'));
    assert.equal(url.origin, 'https://github.com');
    assert.equal(url.searchParams.get('target_name'), 'team');
    assert.equal(url.searchParams.get('expires_in'), '1');
    assert.equal(url.searchParams.get('contents'), 'write');
    assert.equal(await by('dialog [name=token]').inputValue(), '');
    assert.equal(writes.length, 1);
    await page.keyboard.press('Escape');
    await nav('overview');
    console.log('ok  dependency_git_diff_selection_token_owner_and_mobile');
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(view);
    await saveCoverage(true);
  }
};
