// Build links exclusively from the public origin and the selected repository.
// Tokens, credentials, query parameters and fragments never belong in the URL.
export function gitURL(value) {
  const raw = value.trim().replace(/^git@([\w.-]+):(.+)$/, 'ssh://git@$1/$2');
  let u;
  try {
    u = new URL(raw);
  } catch {
    throw Error('Вставьте HTTPS- или SSH-ссылку на репозиторий.');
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
    throw Error('Укажите ссылку без токена и пароля. Доступ добавляется отдельно.');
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
  ['other', 'Другой Git'],
];
export const registryProviders = [
  ['docker', 'Docker Hub'],
  ['github', 'GitHub Container Registry'],
  ['gitlab', 'GitLab'],
  ['gitea', 'Gitea'],
  ['forgejo', 'Forgejo'],
  ['harbor', 'Harbor'],
  ['other', 'Другой реестр'],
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
    throw Error('Укажите домен реестра без пути к образу.');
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
      throw Error('Укажите адрес этой же установки Git, включая префикс перед группой.');
    home = checked.href.replace(/\/$/, '');
  }
  let project = origin + url.pathname.replace(/\/$/, '').replace(/\.git$/, '');
  const label = ssh ? 'Добавить SSH-ключ' : 'Создать токен';
  if (registry) {
    if (target === 'ghcr.io')
      return {
        href: 'https://github.com/settings/tokens/new?scopes=read:packages',
        label,
        help: 'Для GHCR выберите read:packages и укажите имя пользователя GitHub.',
      };
    if (target === 'docker.io')
      return {
        href: 'https://app.docker.com/settings/personal-access-tokens',
        label,
        help: 'Выберите доступ Read и укажите имя пользователя Docker Hub.',
      };
    if (provider === 'gitlab') {
      if (repo) {
        const git = new URL(gitURL(repo));
        if (git.host === url.host || 'registry.' + git.host === url.host) {
          project = 'https://' + git.host + git.pathname.replace(/\.git$/, '');
          return {
            href: project + '/-/settings/repository',
            label: 'Открыть настройки проекта',
            help: 'Deploy tokens → read_registry. Укажите имя, выданное вместе с токеном.',
          };
        }
      }
      return {
        href: target === 'registry.gitlab.com' ? 'https://gitlab.com' : origin,
        label: 'Открыть сервер',
        help: 'В GitLab откройте проект → Settings → Repository → Deploy tokens. Выберите read_registry.',
      };
    }
    if (provider === 'harbor')
      return {
        href: origin + '/harbor/projects',
        label: 'Открыть проекты Harbor',
        help: 'В проекте откройте Robot Accounts и разрешите только скачивание образов.',
      };
    if (provider === 'github')
      return {
        href: origin,
        label: 'Открыть сервер',
        help: 'На своём GitHub Enterprise откройте Settings → Developer settings → Personal access tokens. Достаточно read:packages.',
      };
  }
  if (provider === 'github') {
    if (ssh)
      return {
        href: project + '/settings/keys/new',
        label,
        help: 'Добавьте публичный Deploy key только для чтения.',
      };
    return {
      href: home + '/settings/personal-access-tokens/new',
      label,
      help: 'Выберите нужный репозиторий и разрешите Contents → Read-only. В старых версиях Enterprise откройте Settings → Developer settings → Personal access tokens.',
    };
  }
  if (provider === 'gitlab')
    return !ssh && (account || url.pathname === '/')
      ? {
          href:
            home +
            '/-/user_settings/personal_access_tokens?name=Arivo&scopes=read_api,read_repository',
          label: 'Создать токен аккаунта GitLab',
          help: 'Выберите read_api для списка проектов и read_repository для чтения кода. Токен развёртывания одного проекта не открывает список репозиториев.',
        }
      : {
          href: project + '/-/settings/repository',
          label: 'Открыть настройки проекта',
          help: ssh
            ? 'Deploy keys → Add new key. Оставьте режим чтения.'
            : 'Deploy tokens → read_repository. Введите выданное имя пользователя. Для списка проектов нужен токен с доступом к API.',
        };
  if (['gitea', 'forgejo'].includes(provider)) {
    return ssh
      ? {
          href: project + '/settings/keys',
          label,
          help: 'Откройте настройки репозитория → Ключи развёртывания. Добавьте публичный ключ.',
        }
      : {
          href: home + '/user/settings/applications',
          label,
          help:
            'Настройки → Приложения. Выберите ' +
            (registry ? 'чтение пакетов.' : 'чтение репозиториев.') +
            ' Укажите логин владельца токена.',
        };
  }
  return {
    href: ssh ? project : home,
    label: ssh ? 'Открыть проект' : 'Открыть сервер',
    help: registry
      ? 'Нужны имя пользователя и право скачивания образа.'
      : 'В настройках проекта найдите ключи развёртывания или токен с правом чтения. Для другого адреса скопируйте публичный ключ и добавьте его вручную.',
  };
}

export function sshRepository(value) {
  const url = new URL(gitURL(value));
  const path = url.pathname.replace(/\/$/, '');
  if (!path || path === '/' || (url.hostname === 'github.com' && !/^\/[^/]+\/[^/]+$/.test(path)))
    throw Error('Укажите ссылку на репозиторий, включая его владельца и имя.');
  if (url.protocol === 'ssh:') return gitURL(value);
  const repo = path.endsWith('.git') || url.hostname !== 'github.com' ? path : path + '.git';
  return gitURL('ssh://git@' + url.hostname + repo);
}
