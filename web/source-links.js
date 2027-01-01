import { phrase, MessageError } from './language.js';
// Build links exclusively from the public origin and the selected repository.
// Tokens, credentials, query parameters and fragments never belong in the URL.
export function gitURL(value) {
  const raw = value.trim().replace(/^git@([\w.-]+):(.+)$/, 'ssh://git@$1/$2');
  let u;
  try {
    u = new URL(raw);
  } catch {
    throw new MessageError(phrase('git.scheme'));
  }
  if (
    !(
      (u.protocol === 'https:' && !u.username) ||
      (u.protocol === 'ssh:' && u.username === 'git')
    ) ||
    u.password ||
    u.search ||
    u.hash ||
    !u.hostname ||
    raw.includes('\\') ||
    /\s|%|\/\.\.?\//.test(raw)
  ) {
    throw new MessageError(phrase('git.no_secret'));
  }
  return u.href.replace(/\/$/, '');
}

// A write token is bound to the web origin. Only the standard, pinned
// GitHub.com SSH endpoint has a known equivalent for an SSH checkout.
export function branchURL(repo) {
  if (!repo) return '';
  if (repo.startsWith('https://')) return repo;
  const found = /^ssh:\/\/git@github\.com(?::22)?\/([a-zA-Z0-9._-]+\/[a-zA-Z0-9._-]+)$/.exec(repo);
  if (!found || found[1].split('/').some((s) => s === '.' || s === '..')) return '';
  return 'https://github.com/' + found[1];
}

export function registryOf(image) {
  const [name, ...parts] = image.split('/');
  return parts.length && (/[.:]/.test(name) || name === 'localhost')
    ? ['index.docker.io', 'registry-1.docker.io'].includes(name)
      ? 'docker.io'
      : name
    : 'docker.io';
}
export const gitProviders = [
  ['github', 'GitHub / Enterprise'],
  ['gitlab', 'GitLab'],
  ['gitea', 'Gitea'],
  ['forgejo', 'Forgejo'],
  ['other', phrase('git.other_git')],
];
export const registryProviders = [
  ['docker', 'Docker Hub'],
  ['github', 'GitHub Container Registry'],
  ['gitlab', 'GitLab'],
  ['gitea', 'Gitea'],
  ['forgejo', 'Forgejo'],
  ['harbor', 'Harbor'],
  ['other', phrase('git.other_registry')],
];

export function guess(host) {
  if (host === 'docker.io') return 'docker';
  if (host === 'ghcr.io') return 'github';
  return (
    ['github', 'gitlab', 'gitea', 'forgejo', 'harbor'].find(
      (p) => host.split('.')[0].includes(p) || host === p + '.com',
    ) || (host === 'registry.gitlab.com' ? 'gitlab' : 'other')
  );
}

export function grantLink({ kind, target, provider, base = '', repo = '', account = false }) {
  const registry = kind === 'registry';
  if (registry && !/^[a-z0-9.-]+(:\d+)?$/.test(target))
    throw new MessageError(phrase('git.registry_url'));
  const url = new URL(registry ? 'https://' + target : gitURL(target));
  const ssh = url.protocol === 'ssh:';
  const webHost = ssh ? url.hostname : url.host;
  const origin = 'https://' + webHost;
  let home = account && !registry && !ssh ? url.href.replace(/\/$/, '') : origin;
  if (base && !registry && !ssh) {
    const checked = new URL(gitURL(base));
    if (
      checked.origin !== url.origin ||
      (!url.href.startsWith(checked.href.replace(/\/$/, '') + '/') &&
        !(account && checked.href === url.href))
    )
      throw new MessageError(phrase('git.same'));
    home = checked.href.replace(/\/$/, '');
  }
  let project = origin + url.pathname.replace(/\/$/, '').replace(/\.git$/, '');
  const label = ssh ? phrase('ssh.add_key') : phrase('git.create_token');
  if (registry) {
    if (target === 'ghcr.io')
      return {
        href: 'https://github.com/settings/tokens/new?scopes=read:packages',
        label,
        help: phrase('git.ghcr'),
      };
    if (target === 'docker.io')
      return {
        href: 'https://app.docker.com/settings/personal-access-tokens',
        label,
        help: phrase('git.docker'),
      };
    if (provider === 'gitlab') {
      if (repo) {
        const git = new URL(gitURL(repo));
        if (git.host === url.host || 'registry.' + git.host === url.host) {
          project = 'https://' + git.host + git.pathname.replace(/\.git$/, '');
          return {
            href: project + '/-/settings/repository',
            label: phrase('git.project_settings'),
            help: phrase('git.deploy_registry'),
          };
        }
      }
      return {
        href: target === 'registry.gitlab.com' ? 'https://gitlab.com' : origin,
        label: phrase('git.open_server'),
        help: phrase('git.gitlab_registry'),
      };
    }
    if (provider === 'harbor')
      return {
        href: origin + '/harbor/projects',
        label: phrase('git.harbor'),
        help: phrase('git.robot'),
      };
    if (provider === 'github')
      return {
        href: origin,
        label: phrase('git.open_server'),
        help: phrase('git.enterprise'),
      };
  }
  if (provider === 'github') {
    if (ssh)
      return {
        href: project + '/settings/keys/new',
        label,
        help: phrase('git.deploy'),
      };
    return {
      href: home + '/settings/personal-access-tokens/new',
      label,
      help: phrase('git.github_repo'),
    };
  }
  if (provider === 'gitlab')
    return !ssh && (account || url.pathname === '/')
      ? {
          href:
            home +
            '/-/user_settings/personal_access_tokens?name=Arivo&scopes=read_api,read_repository',
          label: phrase('git.gitlab_account'),
          help: phrase('git.gitlab_read'),
        }
      : {
          href: project + '/-/settings/repository',
          label: phrase('git.project_settings'),
          help: ssh ? phrase('git.gitlab_key') : phrase('git.gitlab_deploy'),
        };
  if (['gitea', 'forgejo'].includes(provider)) {
    return ssh
      ? {
          href: project + '/settings/keys',
          label,
          help: phrase('git.deploy_settings'),
        }
      : {
          href: home + '/user/settings/applications',
          label,
          help: phrase(registry ? 'git.forge_packages' : 'git.forge_repo'),
        };
  }
  return {
    href: ssh ? project : home,
    label: ssh ? phrase('link.open') : phrase('git.open_server'),
    help: registry ? phrase('git.download') : phrase('git.find'),
  };
}

export function sshRepository(value) {
  const url = new URL(gitURL(value));
  const path = url.pathname.replace(/\/$/, '');
  if (!path || path === '/' || (url.hostname === 'github.com' && !/^\/[^/]+\/[^/]+$/.test(path)))
    throw new MessageError(phrase('git.repository'));
  if (url.protocol === 'ssh:') return gitURL(value);
  const repo = path.endsWith('.git') || url.hostname !== 'github.com' ? path : path + '.git';
  return gitURL('ssh://git@' + url.hostname + repo);
}
