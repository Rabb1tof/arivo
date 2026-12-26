const assert = require('node:assert/strict');

module.exports = async ({ page, api, by, act, input, submit, shot }) => {
  const viewport = page.viewportSize();
  const dlg = (n) => by('dialog [name="' + n + '"]');
  const save = async () => {
    await submit('[data-form=grant-save]');
    await by('[data-form=grant-save]').waitFor({ state: 'detached' });
  };
  const git = () => act('source-kind', 'git').click();
  const marker = 'credential-only-in-access-form';
  await git();
  await input('repo').fill('https://gitlab.example.test/group/sub/app.git');
  await act('git-connect').click();
  assert.equal(await dlg('remember').isChecked(), false);
  assert.equal(
    await by('[data-access-link] a').getAttribute('href'),
    'https://gitlab.example.test/group/sub/app/-/settings/repository',
  );
  await page.setViewportSize({ width: 360, height: 800 });
  await shot('gitlab-access-mobile');
  assert.ok(
    await page.evaluate(
      () =>
        document.documentElement.scrollWidth <= innerWidth + 1 &&
        document.querySelector('dialog').scrollWidth <=
          document.querySelector('dialog').clientWidth + 1,
    ),
  );
  await dlg('login').fill('deploy');
  await dlg('secret').fill(marker);
  await save();
  assert.equal(await input('repo').inputValue(), 'https://gitlab.example.test/group/sub/app.git');
  await act('git-refs').click();
  await act('use-ref', 'v1.0').click();
  await act('detect').click();
  await act('choose-detected', 'docker:Dockerfile').waitFor();
  const actual = api.commands('detect').at(-1);
  assert.equal(actual.branch, 'v1.0');
  assert.match(actual.git_access, /^once-/);
  assert.ok(!JSON.stringify(actual).includes(marker));
  assert.ok(
    !(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]))).includes(marker),
  );
  await shot('private-git-mobile');
  await input('repo').fill('git@gitea.example.org:team/other.git');
  await act('git-connect').click();
  assert.equal(
    await by('[data-access-link] a').getAttribute('href'),
    'https://gitea.example.org/team/other/settings/keys',
  );
  await dlg('known_host').fill('gitea.example.org ssh-ed25519 example');
  await save();
  await by('dialog textarea').waitFor();
  assert.match(await by('dialog textarea').inputValue(), /sample-public-key/);
  await page.keyboard.press('Escape');
  await input('repo').fill('');
  await act('git-saved').click();
  await act('browse-repos', '0').click();
  await dlg('repo-query').fill('team');
  await act('use-repo', '0').click();
  assert.equal(await input('repo').inputValue(), 'https://forge.example/git/team/app.git');
  assert.equal(await input('branch').inputValue(), 'stable');
  await act('source-kind', 'docker').click();
  await input('source').fill('ghcr.io/team/app:v1');
  await by('#registry-grants summary').click();
  await act('registry-connect', 'ghcr.io').click();
  assert.match(await by('[data-access-link] a').getAttribute('href'), /read:packages/);
  await dlg('login').fill('reader');
  await dlg('secret').fill(marker);
  await dlg('remember').check();
  await save();
  await act('check-image', '0').click();
  await by('#image-status').filter({ hasText: 'Linux/amd64' }).waitFor();
  const inspection = api
    .commands('source-access')
    .filter((x) => x.action === 'image')
    .at(-1);
  assert.equal(inspection.image, 'ghcr.io/team/app:v1');
  assert(!inspection.id.startsWith('once-'));
  assert.ok(!JSON.stringify(inspection).includes(marker));
  await shot('private-registry-mobile');
  await act('unlink-source', 'ghcr.io').click();
  await page.setViewportSize(viewport);
  await git();
  await input('repo').fill('');
  await input('branch').evaluate((el) => {
    el.value = 'main';
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act('source-kind', 'docker').click();
  console.log('ok  gitlab_and_self_hosted_links_scoped_access_ssh_key_registry_permissions');
};
