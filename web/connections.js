import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  area,
  on,
  onForm,
  onChange,
  button,
  dialog,
  close,
  toast,
  badge,
  confirmAction,
  stamp,
} from './components.js';
import { state, mutate, requestId } from './client.js';
import { selected } from './placements.js';
import { serverTitle } from './sources.js';
import {
  gitURL,
  registryOf,
  guess,
  gitProviders,
  registryProviders,
  grantLink,
} from './source-links.js';

const forms = new WeakMap();
const request = (node, action, data = {}) => mutate('source-access', { action, ...data }, node);
const editor = () => $('#deploy-form');
const targets = (f) => (f ? selected(f) : [state.node]);
const address = (f) => gitURL(f.elements.repo.value);
const isGit = (f) => f.dataset.source === 'git';
const current = (f, nodes) =>
  !f
    ? state.node === nodes[0]
    : f.isConnected && JSON.stringify(selected(f)) === JSON.stringify(nodes);

export function sourceManager() {
  return html`<div class="card pad spread wrap">
    <div>
      <h2>Git и реестры</h2>
      <small>Доступ к репозиториям и образам · ${serverTitle(state.node)}</small>
    </div>
    ${button('source-profiles', 'Подключения', { symbol: 'branch' })}
  </div>`;
}

export function linkFields(kind) {
  return kind === 'git'
    ? html`<div class="col" id="git-grants">
        <div class="actions">
          ${button('git-connect', 'Добавить доступ', { symbol: 'plus' })}
          ${button('git-saved', 'Подключения')} ${button('git-refs', 'Ветки и теги')}
        </div>
        <small data-git-status class="break"></small>
      </div>`
    : html`<details id="registry-grants">
        <summary>Приватные образы и проверка версий</summary>
        <div class="col">
          <div class="actions">
            ${button('registry-connect', 'Добавить реестр')}${button('registry-saved', 'Подключения')}
          </div>
          <div data-registry-list class="col"></div>
        </div>
      </details>`;
}

const refs = new WeakMap();
const clearOnce = (entry) => {
  if (entry?.temporary)
    for (const node of entry.nodes) request(node, 'revoke', { id: entry.id }).catch(() => {});
};
function reset(f) {
  const r = refs.get(f);
  if (r) {
    clearOnce(r.git);
    Object.values(r.registries).forEach(clearOnce);
  }
  refs.set(f, { registries: {}, images: [], nodes: [], project: '' });
}
export function attachConnections(f, p, existing) {
  reset(f);
  const r = refs.get(f);
  r.nodes = f.elements.destination && !f.elements.destination.value ? [] : selected(f);
  r.project = f.elements.project.value.trim();
  if (existing && p.connections) {
    if (p.connections.git)
      r.git = { id: p.connections.git, target: p.repo, label: 'Сохранённое подключение' };
    for (const [host, id] of Object.entries(p.connections.registries || {}))
      r.registries[host] = { id, label: host };
  }
  const leave = () => {
    if (!f.isConnected && !f.submittedAccess) reset(f);
  };
  const observer = new MutationObserver(() => {
    if (!f.isConnected) {
      observer.disconnect();
      leave();
    }
  });
  observer.observe($('#view'), { childList: true, subtree: true });
}

export function linked(f) {
  const r = refs.get(f);
  if (!r || f.recipe) return {};
  const links = {};
  if (isGit(f) && r.git) links.git = r.git.id;
  const registries = Object.entries(r.registries);
  if (f.elements.method.value !== 'systemd' && registries.length)
    links.registries = Object.fromEntries(registries.map(([host, c]) => [host, c.id]));
  return Object.keys(links).length ? { connections: links } : {};
}
export function reportImages(f, images = {}, bases = {}) {
  const r = refs.get(f);
  r.images = [
    ...Object.entries(images),
    ...Object.entries(bases).flatMap(([name, from]) => from.map((i) => [name + ' · FROM', i])),
  ];
  syncConnections(f);
}

export function syncConnections(f) {
  if (f.recipe) return;
  let r = refs.get(f);
  if (!r) return;
  const nodes = f.elements.destination && !f.elements.destination.value ? [] : selected(f);
  const project = f.elements.project.value.trim();
  if (r.project !== project || JSON.stringify(nodes) !== JSON.stringify(r.nodes)) {
    reset(f);
    r = refs.get(f);
    r.project = project;
    r.nodes = nodes;
  }
  const git = isGit(f),
    repo = f.elements.repo.value.trim(),
    method = f.elements.method.value;
  let url = '';
  try {
    if (git) url = address(f);
  } catch {}
  if (r.git && (!git || r.git.target !== url)) {
    clearOnce(r.git);
    delete r.git;
  }
  const gitGrant = r.git;
  const add = f.querySelector('[data-action=git-connect]');
  add.hidden = !repo;
  add.textContent = gitGrant ? 'Сменить доступ' : 'Добавить доступ';
  f.querySelector('[data-action=git-refs]').hidden = !repo;
  paint(
    f.querySelector('[data-git-status]'),
    gitGrant
      ? html`${gitGrant.temporary ? 'Только для этого запуска' : gitGrant.label}
        ${button('unlink-source', 'Отключить', { id: 'git' })}`
      : html`${repo ? 'Для открытого проекта доступ не нужен.' : 'Можно выбрать закрытый проект из сохранённого подключения.'}`,
  );
  const container = $('#registry-grants');
  container.hidden = method === 'systemd';
  if (container.hidden) return;
  const source = f.elements.source.value.trim();
  const images = method === 'docker' && !git && source ? [['Образ', source]] : r.images;
  r.visible = images;
  const signature = JSON.stringify([images, r.registries]);
  if (signature === r.rendered) return;
  r.rendered = signature;
  paint(
    container.querySelector('[data-registry-list]'),
    html` ${images.map(([name, image], i) => {
        const host = registryOf(image);
        return html`<div class="spread wrap">
          <small class="break">${name} · ${image}</small>
          <div class="actions">
            ${button('check-image', 'Проверить', { id: i })}${!r.registries[host] ? button('registry-connect', 'Добавить доступ', { id: host }) : ''}
          </div>
        </div>`;
      })}
      ${Object.entries(r.registries).map(
        ([host, c]) =>
          html`<div class="spread wrap">
            <small class="break"
              >${host} ·
              ${c.temporary ? 'Разовый доступ' : c.label === host ? 'Сохранено' : c.label}</small
            >
            ${button('unlink-source', 'Отключить', { id: host })}
          </div>`,
      )}
      <small role="status" id="image-status" class="break" hidden></small>`,
  );
}

function bind(f, c) {
  f.submittedAccess = false;
  const r = refs.get(f);
  if (c.kind === 'git') {
    const v = f.elements.repo;
    if (!v.value.trim() || c.repo) {
      v.value = c.repo || c.target;
      f.elements.branch.value = c.branch || 'main';
      v.dispatchEvent(new Event('input', { bubbles: true }));
    }
    clearOnce(r.git);
    r.git = { ...c, target: address(f) };
  } else {
    clearOnce(r.registries[c.target]);
    r.registries[c.target] = c;
  }
  f.dispatchEvent(new Event('input', { bubbles: true }));
}
on('unlink-source', (id) => {
  const f = editor(),
    r = refs.get(f);
  if (id === 'git') {
    clearOnce(r.git);
    delete r.git;
  } else {
    clearOnce(r.registries[id]);
    delete r.registries[id];
  }
  f.dispatchEvent(new Event('input', { bubbles: true }));
});

on('check-image', async (id, b) => {
  const f = b.form,
    r = refs.get(f),
    image = r.visible[id][1],
    host = registryOf(image);
  const target = selected(f),
    results = [];
  const area = $('#image-status');
  area.hidden = false;
  area.textContent = 'Проверяем образ без загрузки слоёв…';
  for (const node of target) {
    try {
      const data = await request(node, 'image', {
        image,
        project: r.project,
        id: r.registries[host]?.id,
      });
      results.push(
        serverTitle(node) +
          ' · ' +
          (data.platform_verified ? 'Linux/' + data.architecture : 'Архитектура не указана') +
          ' · ' +
          data.digest,
      );
    } catch (error) {
      results.push(serverTitle(node) + ' · ' + error.message);
    }
  }
  if (area.isConnected) area.textContent = results.join('\n');
});

on('git-refs', async (_, b) => {
  const f = b.form,
    r = refs.get(f),
    repo = address(f);
  const result = await request(selected(f)[0], 'refs', {
    repo,
    project: r.project,
    git_access: r.git?.id,
  });
  if (!b.isConnected || address(f) !== repo) return;
  dialog(
    'Выберите ветку, тег или коммит',
    html`<div class="col">
      ${result.items.length ? '' : html`<small>Веток и тегов не найдено.</small>`}
      ${result.items.map(
        (row) =>
          html`<div class="spread wrap">
            ${button('use-ref', (row.kind === 'branch' ? 'Ветка · ' : 'Тег · ') + row.value, { id: row.value })}
            ${button('use-ref', row.sha.slice(0, 12), { id: row.sha, title: 'Закрепить коммит ' + row.sha })}
          </div>`,
      )}
      <small>Другой коммит можно указать в «Профи» полным идентификатором.</small>
    </div>`,
  );
});
on('use-ref', (id) => {
  close();
  const el = editor().elements.branch;
  el.value = id;
  el.dispatchEvent(new Event('input', { bubbles: true }));
});

function authTarget(kind, value) {
  if (kind === 'registry') return value.trim().toLowerCase();
  return gitURL(value);
}

function updateLink(d) {
  const ctx = forms.get(d);
  const el = d.elements;
  const region = d.querySelector('[data-access-link]');
  const target = el.target_address.value.trim();
  if (!target) {
    paint(region, html`<small>Сначала заполните адрес.</small>`);
    return;
  }
  try {
    const option = grantLink({
      kind: ctx.kind,
      target: authTarget(ctx.kind, target),
      provider: el.provider.value,
      base: el.base?.value,
      repo: ctx.repo,
    });
    paint(
      region,
      html`<a
          class="source-url break"
          target="_blank"
          rel="noopener noreferrer"
          href="${option.href}"
          >${option.label} ↗</a
        >
        <small>${option.help}</small>`,
    );
  } catch (e) {
    paint(region, html`<small>${e.message}</small>`);
  }
}

function accessDialog(kind, f, target = '', old = null) {
  const registry = kind === 'registry',
    ssh = target.startsWith('ssh://');
  const nodes = targets(f);
  const url = target && !registry ? new URL(gitURL(target)) : null;
  const project = f?.elements.project.value.trim() || old?.project || '';
  const base = old?.base || (url ? url.origin + '/' : '');
  if (f && !project) throw Error('Сначала укажите название проекта.');
  let repo = '';
  if (f && isGit(f) && f.elements.repo.value.trim()) repo = address(f);
  const provider = old?.provider || guess(url?.host || target);
  const git = f && refs.get(f)?.git;
  const reuse =
    registry &&
    repo &&
    git?.provider === 'gitlab' &&
    repo.startsWith('https://') &&
    [new URL(repo).hostname, 'registry.' + new URL(repo).hostname].includes(target.split(':')[0]);
  dialog(
    old ? 'Заменить доступ' : registry ? 'Доступ к образам' : 'Доступ к Git',
    form(
      'grant-save',
      html`
        <small class="break"
          >${nodes.map(serverTitle).join(', ')}${project ? ' · ' + project : ''}</small
        >
        ${field(
          'target_address',
          registry ? 'Адрес реестра' : f ? 'Репозиторий' : 'Адрес Git-сервера или репозитория',
          target,
          {
            required: true,
            readonly: !!old || !!target,
            placeholder: registry ? 'registry.example.org' : 'https://git.example.org/',
          },
        )}
        ${select('provider', registry ? 'Реестр' : 'Git-сервер', registry ? registryProviders : gitProviders, provider)}
        <div class="col" data-access-link></div>
        ${
          ssh
            ? html`
                ${area('known_host', 'Проверенный ключ сервера из known_hosts', '', (url.port && url.port !== '22' ? '[' + url.hostname + ']:' + url.port : url.hostname) + ' ssh-ed25519 …', 2)}
                <small
                  >Сверьте ключ сервера с администратором. Он нужен для проверки подлинности
                  сервера.</small
                >
                ${toggle('generate', 'Создать отдельный SSH-ключ', true)}
                <div data-private-key hidden>
                  ${area('secret', 'Приватный ключ без пароля', '', '', 4)}
                </div>
                <small
                  >Для сгенерированного ключа Arivo покажет только публичную часть. Добавьте её в
                  проект Git.</small
                >
              `
            : html`
                ${reuse ? toggle('reuse', 'Использовать токен этого GitLab с правом read_registry', false) : ''}
                ${field('login', registry ? 'Имя пользователя' : 'Имя пользователя, если требуется', '', { required: registry })}
                ${field('secret', 'Токен для чтения', '', { type: 'password', maxLength: 8192, autocomplete: 'new-password', required: true })}
              `
        }
        ${
          !old && f
            ? html`
                ${toggle('remember', 'Сохранить доступ для проекта', false)}
                <small data-scope-info
                  >По умолчанию только один запуск. Временный доступ истечёт через 15 минут.</small
                >
              `
            : html`<small
                >${project ? 'Подключение для проекта ' + project : 'Подключение можно будет выбирать в проектах этого сервера.'}</small
              >`
        }
        <details>
          <summary>Дополнительные настройки</summary>
          <div class="col">
            ${field('label', 'Название подключения', old?.label || '', { maxLength: 120 })}
            ${
              !registry && !ssh
                ? html`
                    ${field('base', 'Базовый адрес установки Git', base, { type: 'url', readonly: !!old, placeholder: 'https://example.org/git/' })}
                    ${area('ca', 'Сертификат своего центра сертификации (PEM)', '', '', 3)}
                  `
                : ''
            }
            ${field('until', 'Срок действия, если известен', '', { type: 'datetime-local' })}
          </div>
        </details>
        <small data-grant-progress role="status" hidden></small>
      `,
      old ? 'Заменить доступ' : f ? 'Применить' : 'Сохранить подключение',
    ),
  );
  const d = $('[data-form=grant-save]');
  forms.set(d, { f, kind, old, project, nodes, repo, ssh });
  d.oninput = (e) => {
    if (e.target.name === 'reuse') {
      for (const input of [d.elements.login, d.elements.secret]) {
        input.disabled = e.target.checked;
        input.closest('label').hidden = e.target.checked;
      }
      if (git.temporary) {
        d.elements.remember.checked = false;
        d.elements.remember.disabled = e.target.checked;
      }
    }
    if (e.target.name === 'target_address') {
      let value = e.target.value;
      if (!registry) {
        try {
          value = new URL(value).host;
        } catch {
          value = '';
        }
      }
      d.elements.provider.value = guess(value);
    }
    if (['target_address', 'provider', 'base'].includes(e.target.name)) updateLink(d);
    if (e.target.name === 'generate')
      d.querySelector('[data-private-key]').hidden = e.target.checked;
    if (e.target.name === 'remember')
      d.querySelector('[data-scope-info]').textContent = e.target.checked
        ? 'Доступ сохранится на выбранных серверах для обновлений и автодеплоя. Отозвать его можно в «Интеграциях».'
        : 'По умолчанию только один запуск. Временный доступ истечёт через 15 минут.';
  };
  updateLink(d);
  (target ? d.elements.known_host || d.elements.login : d.elements.target_address).focus();
}
on('git-connect', (_, b) => accessDialog('git', b.form, address(b.form)));
on('registry-connect', (host, b) => accessDialog('registry', b.form, host));
on('add-server-git', (id) => accessDialog('git', null, id));
on('add-server-registry', () => accessDialog('registry', null));

onForm('grant-save', async (data, d) => {
  const { f, kind, old, project, nodes, ssh } = forms.get(d);
  if (!current(f, nodes)) throw Error('Выбранный сервер изменился. Откройте подключение заново.');
  const scope = old
    ? project
      ? 'project'
      : 'server'
    : !f
      ? 'server'
      : data.remember
        ? 'project'
        : 'once';
  const target = authTarget(kind, data.target_address);
  if (kind === 'git' && target.startsWith('ssh://') !== ssh)
    throw Error('Для SSH откройте «Из Git» и вставьте ссылку на проект в мастере развёртывания.');
  const base =
    kind === 'git' && !ssh
      ? (data.base?.trim() || (scope === 'server' ? target : new URL(target).origin)).replace(
          /\/+$/,
          '',
        ) + '/'
      : old?.base || '';
  const payload = {
    kind,
    target: old?.target || (!f && kind === 'git' && base === target + '/' ? base : target),
    ...(data.reuse
      ? { gitlab_access: refs.get(f).git.id, confirm_registry: true, repo: address(f) }
      : {}),
    scope,
    project,
    base,
    id: requestId(),
    replace: old?.id,
    login: data.login?.trim() || '',
    secret: data.generate ? '' : data.secret || '',
    provider: data.provider,
    known_host: data.known_host || '',
    generate: !!data.generate,
    ca: data.ca || '',
    label: data.label.trim(),
    expires: data.until ? Math.floor(new Date(data.until).getTime() / 1000) : 0,
  };
  const created = [];
  const busy = d.querySelector('[data-grant-progress]');
  busy.hidden = false;
  d.querySelector('[type=submit]').disabled = true;
  try {
    for (const node of nodes) {
      busy.textContent = 'Подключаем · ' + serverTitle(node);
      const entry = await request(node, 'save', payload);
      created.push({ ...entry, node });
      if (!d.isConnected || !current(f, nodes))
        throw Error('Настройки изменились. Подключение отменено.');
    }
  } catch (e) {
    if (!old) await Promise.allSettled(created.map((v) => request(v.node, 'revoke', { id: v.id })));
    throw e;
  } finally {
    d.querySelector('[type=submit]').disabled = false;
    busy.hidden = true;
  }
  const link = { ...created[0], nodes };
  if (f) bind(f, link);
  d.reset();
  if (link.public_key) {
    const option = grantLink({ kind, target, provider: payload.provider, base, repo: '' });
    dialog(
      'Добавьте ключ в проект Git',
      html`<div class="col">
        ${created.map((c) => html`<label class="field"><span>Публичный ключ · ${serverTitle(c.node)}</span><textarea rows="3" readonly>${c.public_key}</textarea></label>`)}
        <a target="_blank" rel="noopener noreferrer" href="${option.href}">${option.label} ↗</a>
        <small>После добавления вернитесь в мастер и нажмите «Определить по файлам».</small>
        ${button('close', 'Готово')}
      </div>`,
    );
  } else if (f) {
    close();
    toast(link.temporary ? 'Доступ добавлен для одного запуска' : 'Доступ сохранён для проекта');
  } else await profiles(null);
});

const profileViews = new WeakMap();
async function profiles(f, kind = '') {
  const nodes = targets(f);
  const lists = await Promise.all(nodes.map((node) => request(node, 'list')));
  if (!current(f, nodes)) return;
  const rows = lists[0].filter(
    (c) =>
      lists.every((list) => list.some((x) => x.id === c.id)) &&
      (!kind || c.kind === kind) &&
      (!f || !c.project || c.project === f.elements.project.value.trim()),
  );
  dialog(
    f ? 'Выберите подключение' : 'Git и реестры',
    html`<div class="col" id="source-profiles">
      <small>${nodes.map(serverTitle).join(', ')}</small>
      ${
        rows.length
          ? rows.map(
              (c, i) =>
                html`<div class="box col">
                  <b class="break">${c.label}</b>
                  <small class="break"
                    >${c.kind === 'git' ? 'Git' : 'Реестр'} · ${c.target} ·
                    ${c.project || 'Весь сервер'}${c.expires ? ' · до ' + stamp(c.expires) : ''}</small
                  >
                  <div class="actions">
                    ${
                      f
                        ? html`${button('use-profile', 'Выбрать', { id: i })}${c.kind === 'git' && !c.project && !c.target.startsWith('ssh:') && c.provider !== 'other' ? button('browse-repos', 'Репозитории', { id: i }) : ''}`
                        : html`${button('rotate-profile', 'Заменить доступ', { id: i })}${button('revoke-profile', 'Отозвать', { id: i })}`
                    }
                  </div>
                </div>`,
            )
          : html`<p>
              ${f ? 'Нет подходящих подключений на выбранных серверах. Добавьте доступ в мастере.' : 'Сохранённых подключений пока нет.'}
            </p>`
      }
      ${!f ? html`<div class="actions">${button('add-server-git', 'Подключить Git', { symbol: 'branch' })}${button('add-server-registry', 'Добавить реестр', { symbol: 'plus' })}</div>` : ''}
    </div>`,
  );
  profileViews.set($('#source-profiles'), { rows, f, nodes });
}
const profilesView = () => profileViews.get($('#source-profiles'));
on('source-profiles', () => profiles(null));
on('git-saved', (_, b) => profiles(b.form, 'git'));
on('registry-saved', (_, b) => profiles(b.form, 'registry'));
on('rotate-profile', (id) => {
  const c = profilesView().rows[id];
  accessDialog(c.kind, null, c.target, c);
});
on('revoke-profile', (id) => {
  const { rows, nodes } = profilesView();
  const c = rows[id];
  confirmAction(
    'Отозвать доступ?',
    html`<p class="break">
      ${c.label}. Следующее обновление может потребовать новое подключение. Запущенные сервисы
      продолжат работу.
    </p>`,
    'Отозвать',
    async () => {
      await request(nodes[0], 'revoke', { id: c.id });
      await profiles(null);
    },
  );
});
on('use-profile', (id) => {
  const { rows, f, nodes } = profilesView(),
    c = rows[id];
  if (!current(f, nodes)) return;
  if (c.kind === 'git') {
    if (!f.elements.repo.value.trim() && !c.project)
      throw Error('Укажите ссылку в мастере или выберите «Репозитории».');
    if (
      f.elements.repo.value.trim() &&
      (c.project ? address(f) !== c.target : !address(f).startsWith(c.base))
    )
      throw Error('Подключение относится к другому адресу.');
  }
  bind(f, { ...c, nodes });
  close();
});
on('browse-repos', async (id, b) => {
  const { rows, f, nodes } = profilesView();
  const c = rows[id];
  const { repositories } = await request(nodes[0], 'repositories', { id: c.id });
  if (!b.isConnected || !current(f, nodes)) return;
  dialog(
    'Выберите репозиторий',
    html`<div id="source-profiles" class="col">
      ${field('repo-query', 'Поиск среди полученных проектов')}
      <small
        >До 100 проектов. Если нужного проекта нет в списке, вставьте его ссылку в мастере.</small
      >
      ${repositories.map(({ name }, i) => button('use-repo', name, { id: i }))}
    </div>`,
  );
  const view = $('#source-profiles');
  profileViews.set(view, { f, nodes, c, repositories });
  view.querySelector('input').oninput = (e) => {
    for (const b of view.querySelectorAll('button'))
      b.hidden = !b.textContent.toLowerCase().includes(e.target.value.toLowerCase());
  };
});
on('use-repo', (id) => {
  const { f, nodes, c, repositories } = profilesView();
  if (!current(f, nodes)) return;
  bind(f, { ...c, ...repositories[id], nodes });
  close();
});
