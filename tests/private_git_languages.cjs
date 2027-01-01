const assert = require('node:assert/strict');
const { origin } = require('./control_fixture.cjs');
const choose = require('./draft_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function privateGit(page) {
  const local = origin + '/api/v1/nodes/local/';
  const repo = 'https://forge.example/git/team/private.git';
  const revision = 'c'.repeat(40);
  const proof = '8'.repeat(64);
  const lists = [],
    previews = [],
    launches = [];
  const repositories = (route) => {
    const data = route.request().postDataJSON();
    if (data.action !== 'repositories') return route.fallback();
    lists.push(data.id);
    return route.fulfill({
      json: { repositories: [{ name: 'team/private', private: true, repo, branch: 'stable' }] },
    });
  };
  const preview = (route) => {
    previews.push(route.request().postDataJSON().config);
    return route.fulfill({
      json: {
        revision,
        changes: [],
        service: 'Dockerfile',
        build_review: proof,
        deployment_review: { Build: 'Dockerfile' },
      },
    });
  };
  const deploy = (route) => {
    const request = route.request();
    launches.push({
      language: request.headers()['x-arivo-language'],
      body: request.postDataJSON(),
    });
    return route.fulfill({
      json: {
        id: 'private:prod',
        version: 'demo',
        publish: 0,
        domains: [],
        runtime: { running: true },
      },
    });
  };
  const routes = [
    ['source-access', repositories],
    ['preview', preview],
    ['deploy', deploy],
  ];
  for (const [name, handler] of routes) await page.route(local + name, handler);
  try {
    const form = page.locator('#deploy-form');
    for (const [tag, confirm] of [
      ['de', 'Start bestätigen'],
      ['en', 'Confirm launch'],
      ['ru', 'Подтвердить запуск'],
    ]) {
      const count = launches.length;
      await page.goto(origin + '/#deploy');
      await page.locator('[data-action=source-kind][data-id=git]').click();
      await page.locator('[data-action=git-saved]').click();
      await page.locator('[data-action=browse-repos]').click();
      await page.locator('[data-action=use-repo]').click();
      await form.locator('[name=project]').fill('private');
      await form.locator('[data-action=detect]').click();
      await form.locator('[data-id="docker:Dockerfile"]').click();
      const submit = form.locator('[type=submit]');
      await submit.click();
      const reviewed = page.locator('#map-preview [data-reviewed-commit]');
      await reviewed.locator('summary').waitFor();
      await choose(page, tag);
      assert.equal(await form.locator('[data-deploy-label]').innerText(), confirm);
      assert.equal(await reviewed.locator('code').textContent(), revision);
      assert.equal(await form.locator('[name=repo]').inputValue(), repo);
      assert.equal(await form.locator('[name=branch]').inputValue(), 'stable');
      assert.equal(lists.length, count + 1);
      assert.equal(previews.length, count + 1);
      assert.equal(launches.length, count);
      await captureScreen(page, 'private-git-confirm-' + tag);
      await Promise.all([page.waitForRequest(local + 'deploy'), submit.click()]);
      await form.waitFor({ state: 'detached' });
      assert.equal(launches.length, count + 1);
      const { language, body } = launches[count];
      assert.equal(language, tag);
      assert.equal(body.placement_revision, revision);
      assert.equal(body.reviewed_builds, proof);
      assert.equal(body.config.connections.git, 'profile-1');
      assert.equal(body.config.repo, repo);
      assert.equal(body.config.branch, 'stable');
      assert.deepEqual(body.config, previews[count]);
      assert.equal(body.manual_create, true);
      assert(body.request_id);
      assert.deepEqual(body, { ...launches[0].body, request_id: body.request_id });
    }
    assert.deepEqual(lists, ['profile-1', 'profile-1', 'profile-1']);
    assert.equal(new Set(launches.map(({ body }) => body.request_id)).size, 3);
    console.log(
      'ok  a private Git launch keeps the same profile, branch, revision and build review across languages',
    );
  } finally {
    for (const [name, handler] of routes) await page.unroute(local + name, handler);
  }
};
