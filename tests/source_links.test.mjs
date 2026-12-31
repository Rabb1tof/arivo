import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  gitURL,
  grantLink,
  guess,
  registryOf,
  sshRepository,
  branchURL,
  gitProviders,
} from '../web/source-links.js';
import { usePanelLanguage } from './panel_locale.mjs';

usePanelLanguage('ru');

test('An open provider guide changes language without changing its origin, path or scope', () => {
  const base = 'https://git.lan:4443/code/';
  const project = grantLink({
    kind: 'git',
    provider: 'gitlab',
    target: base + 'group/site.git',
    base,
  });
  const account = grantLink({ kind: 'git', provider: 'gitlab', target: base, base, account: true });
  const registry = grantLink({ kind: 'registry', provider: 'github', target: 'ghcr.io' });
  const git = grantLink({
    kind: 'git',
    provider: 'forgejo',
    target: base + 'group/site.git',
    base,
  });
  const packages = grantLink({ kind: 'registry', provider: 'forgejo', target: 'git.lan:4443' });
  const other = gitProviders.find(([key]) => key === 'other');
  for (const [tag, caption, repo, images] of [
    ['de', 'Anderer Git-Dienst', 'Repositorys', 'Pakete'],
    ['en', 'Other Git service', 'repositories', 'packages'],
    ['ru', 'Другой Git', 'репозиториев', 'пакетов'],
  ]) {
    usePanelLanguage(tag);
    assert.equal(String(other[1]), caption);
    assert.equal(project.href, base + 'group/site/-/settings/repository');
    assert.match(String(project.help), /read_repository/);
    assert.equal(
      account.href,
      base + '-/user_settings/personal_access_tokens?name=Arivo&scopes=read_api,read_repository',
    );
    assert.match(String(account.help), /read_api.*read_repository/s);
    assert.match(String(registry.help), /read:packages/);
    assert.equal(registry.href, 'https://github.com/settings/tokens/new?scopes=read:packages');
    assert.ok(String(git.help).includes(repo));
    assert.ok(String(packages.help).includes(images));
    assert.notEqual(String(git.help), String(packages.help));
    assert.equal(git.href, base + 'user/settings/applications');
  }
});

test('Review branch token stays on HTTPS for the same GitHub repository', () => {
  const https = 'https://github.com/team/private.git';
  assert.equal(branchURL(https), https);
  assert.equal(branchURL(gitURL('git@github.com:team/private.git')), https);
  assert.equal(branchURL('ssh://git@github.com:22/team/private.git'), https);
  for (const host of ['github.com:2200', 'github.com.invalid', 'git.lan'])
    assert.equal(branchURL('ssh://git@' + host + '/team/private.git'), '');
  assert.equal(branchURL('ssh://git@github.com/team/deep/private.git'), '');
});

test('Private Git links keep subgroups, installation prefix and custom port', () => {
  const links = [
    [
      'gitlab',
      'https://git.lan:4443/code/team/api/app.git',
      'https://git.lan:4443/code/team/api/app/-/settings/repository',
    ],
    [
      'gitea',
      'https://git.lan:4443/code/team/api.git',
      'https://git.lan:4443/code/user/settings/applications',
    ],
    [
      'forgejo',
      'https://git.lan:4443/code/team/api.git',
      'https://git.lan:4443/code/user/settings/applications',
    ],
    [
      'github',
      'https://git.lan:4443/code/team/api.git',
      'https://git.lan:4443/code/settings/personal-access-tokens/new',
    ],
  ];
  for (const [provider, target, href] of links) {
    const link = grantLink({ kind: 'git', provider, target, base: 'https://git.lan:4443/code/' });
    assert.equal(link.href, href);
    assert.ok(!link.href.includes('github.com'));
  }
  assert.equal(guess('registry.gitlab.com'), 'gitlab');
  assert.equal(gitURL('git@git.lan:group/shop.git'), 'ssh://git@git.lan/group/shop.git');
  assert.equal(
    grantLink({ kind: 'git', target: 'git@github.com:team/demo.git', provider: 'github' }).href,
    'https://github.com/team/demo/settings/keys/new',
  );
  assert.throws(() =>
    grantLink({
      kind: 'git',
      provider: 'gitea',
      target: links[1][1],
      base: 'https://another.test/git/',
    }),
  );
});

test('GitLab account links keep the installation prefix and request API and repository read scopes', () => {
  for (const target of ['https://gitlab.com', 'https://git.example.test:8443/prefix']) {
    const option = grantLink({
      kind: 'git',
      target,
      provider: 'gitlab',
      base: target + '/',
      account: true,
    });
    const url = new URL(option.href);
    assert.equal(url.origin + url.pathname, target + '/-/user_settings/personal_access_tokens');
    assert.equal(url.searchParams.get('scopes'), 'read_api,read_repository');
  }
  assert.throws(() =>
    grantLink({
      kind: 'git',
      target: 'https://gitlab.com/',
      provider: 'gitlab',
      base: 'https://other.invalid/',
      account: true,
    }),
  );
});

test('Git rejects URL credentials, non-HTTPS browsing and path rewrites', () => {
  for (const url of [
    'https://me:sample@host/repo.git',
    'https://user@host/repo',
    'http://host/repo',
    'file:///tmp/app',
    'ssh://root@host/repo',
    'https://host/project?token=sample',
    'https://host/../private',
    'https://host/x%2Fy.git',
  ])
    assert.throws(() => gitURL(url));
});

test('Registry grants are scoped to the explicit host including port', () => {
  assert.equal(registryOf('nginx:alpine'), 'docker.io');
  assert.equal(registryOf('team/app:tag'), 'docker.io');
  assert.equal(registryOf('ghcr.io/a/b:v1'), 'ghcr.io');
  assert.equal(registryOf('git.lan:5050/team/app'), 'git.lan:5050');
  assert.match(
    String(grantLink({ kind: 'registry', provider: 'github', target: 'ghcr.io' }).help),
    /read:packages/,
  );
  const a = grantLink({
    kind: 'registry',
    provider: 'gitlab',
    target: 'registry.gitlab.example',
    repo: 'https://gitlab.example/team/private.git',
  });
  assert.equal(a.href, 'https://gitlab.example/team/private/-/settings/repository');
  assert.match(String(a.help), /read_registry/);
  assert.throws(() => grantLink({ kind: 'registry', target: 'example.org/path/with/token' }));
});

test('Single-project access converts a pasted HTTPS link and preserves explicit SSH ports', () => {
  assert.equal(sshRepository('https://github.com/team/app'), 'ssh://git@github.com/team/app.git');
  assert.equal(sshRepository('git@github.com:team/app.git'), 'ssh://git@github.com/team/app.git');
  assert.equal(
    sshRepository('ssh://git@code.example.org:2222/team/sub/app.git'),
    'ssh://git@code.example.org:2222/team/sub/app.git',
  );
  assert.throws(() => sshRepository('https://github.com/owner'));
  assert.throws(() => sshRepository('https://github.com/owner/app/issues'));
  assert.throws(() => sshRepository('https://owner:secret@github.com/owner/app'));
});

test('deploy keys retain the whole installation prefix and never infer an account credential', () => {
  for (const [provider, suffix] of [
    ['gitlab', '/-/settings/repository'],
    ['gitea', '/settings/keys'],
    ['forgejo', '/settings/keys'],
    ['other', ''],
  ]) {
    const target = sshRepository('https://git.example.test/prefix/team/backend.git');
    const link = grantLink({ kind: 'git', target, provider });
    assert.equal(link.href, 'https://git.example.test/prefix/team/backend' + suffix);
  }
});
