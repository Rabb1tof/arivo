const assert = require('node:assert/strict');
const chooseInDialog = require('./dialog_language.cjs');
module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const repo = by('#deploy-form [name=repo]');
  const dlg = (name) => by('dialog [name="' + name + '"]');
  const key = 'ssh-ed25519 test-public-key arivo';
  const saved = [],
    refs = [],
    browsed = [];
  const routes = /\/nodes\/local\/source-access$/;
  const access = 'fixture-value-only-in-request';
  const packages = /\/nodes\/local\/package-[a-z-]+$/;
  const packageCalls = [];
  let hasSSH = false;
  await page.route(packages, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    packageCalls.push({ op, data });
    const send = (json) => r.fulfill({ json });
    if (op === 'package-requirements')
      return send({
        manager: 'apt',
        tools: [
          {
            kind: 'ssh',
            required: data.ssh,
            ready: hasSSH,
            providers: ['openssh-client'],
            reason: 'Для создания ключа нужен OpenSSH.',
          },
        ],
      });
    assert.equal(data.component, 'openssh-client');
    if (op === 'package-install-plan')
      return send({
        changes: [
          {
            id: 'openssh-client:amd64',
            arch: 'amd64',
            name: 'openssh-client',
            version: '9.6p1',
            source: 'Ubuntu',
          },
        ],
        blocked: [],
        plan: 'ssh-client',
        transaction: 'checked',
        start: 1770000000,
        end: 1770001800,
        services: [],
        system: { kernel: '6.8.0' },
        download: 1024,
        space: 1024,
      });
    assert.equal(op, 'package-install');
    assert.equal(data.plan, 'ssh-client');
    assert.equal(data.confirm, true);
    hasSSH = true;
    return send({ applied: true, audit_failed: true });
  });
  await page.route(routes, async (r) => {
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    switch (data.action) {
      case 'save': {
        const item = {
          kind: 'git',
          target: data.target,
          provider: data.provider,
          base: data.base,
          project: data.project || '',
          id: (data.scope === 'once' ? 'once-' : '') + data.id,
          label: data.label,
          temporary: data.scope === 'once',
          public_key: data.generate ? key : '',
          needs_host_key: data.generate && !data.target.includes('github.com'),
        };
        if (data.generate) {
          assert(!data.secret);
          assert(data.defer_host);
        } else {
          assert(data.verify_account);
          assert.equal(data.target, 'https://github.com/');
          assert.equal(data.scope, 'server');
          assert(data.secret === access);
        }
        saved.push(item);
        return send(item);
      }
      case 'list':
        return send(saved.filter((row) => !row.temporary));
      case 'confirm-host': {
        const k = saved.find((r) => r.id === data.id);
        assert.equal(data.public_key, key);
        assert.match(data.known_host, /ed25519/);
        k.needs_host_key = false;
        return send(k);
      }
      case 'refs':
        refs.push(data);
        return send({ items: [{ kind: 'branch', value: 'main', sha: 'a'.repeat(40) }] });
      case 'repositories': {
        browsed.push({ ...data });
        const name = data.page === 2 ? 'group/second' : 'group/first';
        return send({
          page: data.page,
          more: data.page === 1,
          repositories: [
            { name, private: true, repo: 'https://github.com/' + name + '.git', branch: 'stable' },
          ],
        });
      }
      case 'revoke':
        return send({ ok: true });
      default:
        throw Error('Unexpected ' + data.action);
    }
  });
  try {
    await nav('projects');
    await act('go', 'deploy').click();
    await act('source-kind', 'git').click();
    await repo.fill('https://github.com/group/private');
    await act('deploy-key').click();
    await by('[data-form=create-git-key]').waitFor();
    await page.setViewportSize({ width: 320, height: 680 });
    const headerName = by('.mobilebar .miniNode .trunc');
    const originalHost = await headerName.textContent();
    await headerName.evaluate((el) => {
      el.textContent = 'long-server-name-in-a-test-cluster.example.test';
    });
    await assertNoOverflow(page);
    const themeButton = by('.mobilebar [data-action=theme]');
    const bounds = await themeButton.boundingBox();
    assert(bounds && bounds.x + bounds.width <= 320 && bounds.width >= 32);
    await headerName.evaluate((el, host) => {
      el.textContent = host;
    }, originalHost);
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await dlg('remember').uncheck();
    const languages = ['de', 'en', 'ru'];
    for (const tag of languages) {
      await chooseInDialog(page, tag);
      assert.equal(await dlg('remember').isChecked(), false);
      assert.equal(await dlg('url').inputValue(), 'https://github.com/group/private');
      assert.equal(await dlg('provider').inputValue(), 'github');
      assert.equal(saved.length, 0);
      assert.equal(
        await by('[data-form=create-git-key] [type=submit]').innerText(),
        { de: 'SSH-Schlüssel erstellen', en: 'Create SSH key', ru: 'Создать SSH-ключ' }[tag],
      );
      await assertNoOverflow(page);
    }
    await submit('create-git-key');
    await act('key-plan-component').click();
    await act('os-back').click();
    assert.equal(await dlg('remember').isChecked(), false);
    assert.equal(await dlg('url').inputValue(), 'https://github.com/group/private');
    assert(!hasSSH && saved.length === 0);
    await dlg('remember').check();
    await submit('create-git-key');
    await act('key-plan-component').click();
    await submit('os-approve');
    await by('[data-progress]').filter({ hasText: 'openssh-client установлен' }).waitFor();
    assert.match(await by('[data-progress]').innerText(), /Не удалось сохранить запись журнала/);
    assert.equal(await dlg('remember').isChecked(), true);
    assert.equal(await dlg('url').inputValue(), 'https://github.com/group/private');
    assert(hasSSH && saved.length === 0);
    assert.equal(packageCalls.filter((p) => p.op === 'package-install').length, 1);
    assert(!JSON.stringify(packageCalls).includes('github.com'));
    await assertNoOverflow(page);
    await submit('create-git-key');
    await by('#ssh-copy').waitFor();
    for (const tag of languages) {
      await chooseInDialog(page, tag);
      assert.equal(await by('[data-public-key]').inputValue(), key);
      assert.equal(
        await by('#ssh-copy a').getAttribute('href'),
        'https://github.com/group/private/settings/keys/new',
      );
      assert.match(await by('#ssh-copy').innerText(), /Allow write access/);
      assert.equal(saved.length, 1);
      assert.equal(refs.length, 0);
      await assertNoOverflow(page);
    }
    assert.equal(saved[0].target, 'ssh://git@github.com/group/private.git');
    assert(saved[0].project && !saved[0].temporary);
    await assertNoOverflow(page);
    await shot('github-project-key');
    await act('verify-git-key').click();
    await by('[data-key-result]').filter({ hasText: 'подтверждён' }).waitFor();
    assert.equal(refs[0].git_access, saved[0].id);
    await page.keyboard.press('Escape');
    assert.equal(await repo.inputValue(), saved[0].target);
    await act('public-git-key').click();
    assert.equal(await by('[data-public-key]').inputValue(), key);
    await page.keyboard.press('Escape');
    await repo.fill('ssh://git@gitea.example.org:2222/team/private.git');
    await act('deploy-key').click();
    await dlg('remember').uncheck();
    await submit('create-git-key');
    await dlg('server_public').fill('ssh-ed25519 host-fixture');
    await act('verify-git-key').click();
    await by('[data-key-result]').filter({ hasText: 'подтверждён' }).waitFor();
    assert(saved[1].temporary && !saved[1].needs_host_key);
    assert.match(refs[1].repo, /:2222\//);
    await page.keyboard.press('Escape');
    await page.setViewportSize(wide);
    await nav('integrations');
    await act('github-account').click();
    await dlg('token').waitFor();
    assert.match(
      await by('[data-form=github-account] a').getAttribute('href'),
      /^https:\/\/github.com\/settings\/personal-access-tokens\/new\?/,
    );
    await shot('github-account');
    await dlg('token').fill(access);
    for (const tag of languages) {
      await chooseInDialog(page, tag);
      assert(
        await dlg('token').evaluate((el, m) => el.type === 'password' && el.value === m, access),
      );
      assert.equal(saved.length, 2);
      assert.equal(
        await by('[data-form=github-account] [type=submit]').innerText(),
        { de: 'Prüfen und speichern', en: 'Check and save', ru: 'Проверить и сохранить' }[tag],
      );
    }
    await submit('github-account');
    await by('#source-profiles').waitFor();
    assert(!(await by('dialog').innerText()).includes(access));
    await act('add-server-git').click();
    await dlg('target_address').fill('https://gitlab.example.test/prefix/');
    const shared = new URL(await by('[data-access-link] a').getAttribute('href'));
    assert.equal(
      shared.origin + shared.pathname,
      'https://gitlab.example.test/prefix/-/user_settings/personal_access_tokens',
    );
    assert.equal(shared.searchParams.get('scopes'), 'read_api,read_repository');
    assert.equal(await dlg('secret').inputValue(), '');
    await page.keyboard.press('Escape');
    await nav('projects');
    await act('go', 'deploy').click();
    await act('source-kind', 'git').click();
    await act('git-saved').click();
    await act('browse-repos').click();
    await act('repo-page', '2').click();
    await act('use-repo').filter({ hasText: 'group/second' }).waitFor();
    await dlg('repo-query').fill('приватный');
    assert.equal(await act('use-repo').count(), 0);
    await dlg('repo-query').fill('second');
    for (const tag of languages) {
      await chooseInDialog(page, tag);
      assert.equal(await dlg('repo-query').inputValue(), 'second');
      assert.equal(await dlg('private').isChecked(), true);
      assert.equal(
        await act('use-repo').innerText(),
        'group/second · ' + { de: 'privat', en: 'private', ru: 'приватный' }[tag],
      );
      const pageLabel = {
        de: 'Seite 2 · 1 Repository',
        en: 'Page 2 · 1 repository',
        ru: 'Страница 2 · 1 репозиторий',
      }[tag];
      assert((await by('#source-profiles').innerText()).includes(pageLabel));
      await dlg('repo-query').fill(tag === 'ru' ? 'приватный' : 'privat');
      assert.equal(await act('use-repo').count(), 0);
      await dlg('repo-query').fill('second');
    }
    await act('use-repo').click();
    assert.equal(await repo.inputValue(), 'https://github.com/group/second.git');
    assert.equal(await by('#deploy-form [name=branch]').inputValue(), 'stable');
    assert.deepEqual(
      browsed.map((r) => [r.page, r.private]),
      [
        [1, true],
        [2, true],
      ],
    );
    assert(
      !(await page.evaluate(
        (value) => JSON.stringify([localStorage, sessionStorage]).includes(value),
        access,
      )),
    );
    await shot('github-project-chosen');
  } finally {
    await page.unroute(packages);
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await nav('overview');
  }
  console.log(
    'ok  single-project deploy key from HTTPS, custom SSH port, account-wide private picker and no token storage',
  );
};
