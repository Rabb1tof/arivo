import { searchKey } from './format.js';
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
import { state, call, mutate, requestId, signedIn } from './client.js';
import { confirmedMutation, review, writeWarning } from './packages.js';
import { selected } from './placements.js';
import { inspectUses, stageReplacement } from './connection-usage.js';
import { serverTitle } from './sources.js';
import {
  gitURL,
  sshRepository,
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
      <small
        >Подключение аккаунта подходит для нескольких репозиториев. Для одного проекта создайте
        отдельный SSH-ключ и добавьте его в Deploy keys репозитория.</small
      >
    </div>
    <div class="actions">
      ${button('github-account', 'Подключить GitHub', { symbol: 'branch' })}${button('deploy-key', 'Ключ репозитория Git')}${button('source-profiles', 'Все подключения')}
    </div>
  </div>`;
}

export function linkFields(kind) {
  return kind === 'git'
    ? html`<div class="col" id="git-grants">
        <div class="actions">
          ${button('git-connect', 'Добавить доступ', { symbol: 'plus' })}
          ${button('deploy-key', 'Только этот репозиторий · SSH-ключ', { symbol: 'lock' })}
          ${button('git-saved', 'Мои репозитории')} ${button('git-refs', 'Ветки и теги')}
          ${button('git-check-access', 'Проверить доступ')}
        </div>
        <small data-git-status class="break"></small>
        <div data-git-verified role="status" class="col tight break" hidden></div>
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
  add.textContent = gitGrant
    ? 'Сменить доступ'
    : url.startsWith('ssh:')
      ? 'Добавить свой ключ'
      : 'Добавить токен';
  const deployKey = f.querySelector('[data-action=deploy-key]');
  deployKey.hidden = !!gitGrant;
  const check = f.querySelector('[data-action=git-check-access]');
  check.hidden = !url;
  const result = f.querySelector('[data-git-verified]');
  if (result.dataset.context !== gitContext(f)) {
    result.hidden = true;
    result.replaceChildren();
    result.dataset.context = gitContext(f);
  }
  f.querySelector('[data-action=git-refs]').hidden = !repo;
  paint(
    f.querySelector('[data-git-status]'),
    gitGrant
      ? html`${gitGrant.temporary ? 'Только для этого запуска' : gitGrant.label}
        ${gitGrant.public_key ? button('public-git-key', 'Публичный ключ') : ''}
        ${button('unlink-source', 'Отключить', { id: 'git' })}`
      : html`${repo ? 'Открытый репозиторий можно читать без ключа. Для частного выберите отдельный SSH-ключ или доступ через «Мои репозитории» в пределах прав провайдера. Запись для деплоя не нужна.' : 'Вставьте ссылку или выберите репозиторий из GitHub, GitLab, Gitea или Forgejo. Подключение аккаунта подходит для нескольких проектов.'}`,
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

function gitContext(f) {
  const r = refs.get(f);
  return JSON.stringify([
    f.elements.repo.value.trim(),
    f.elements.branch.value.trim(),
    r?.git?.id,
    r?.project,
    r?.nodes,
  ]);
}
function resultForRef(reply, reference) {
  const commit =
    reply.reference === reference
      ? reply.commit
      : reply.items?.find((row) => row.value === reference || row.sha === reference)?.sha;
  if (!/^[a-f0-9]{40}$/i.test(commit || '')) throw Error('Ревизия не подтверждена.');
  return commit;
}
const showGitChecks = (field, results) => {
  const different = new Set(results.map((r) => r.commit).filter(Boolean)).size > 1;
  field.hidden = false;
  paint(
    field,
    html`${results.map((r) => html`<div class="break ${r.commit ? 'good' : 'warn'}">${serverTitle(r.node)} · ${r.commit ? 'Доступ подтверждён · ' + r.commit.slice(0, 12) : r.message}</div>`)}
    ${different ? html`<small class="warn">На серверах разные ревизии. Выберите один и тот же коммит и проверьте снова.</small>` : ''}`,
  );
};
on('git-check-access', async (_, b) => {
  const f = b.form,
    r = refs.get(f),
    repo = address(f),
    reference = f.elements.branch.value.trim();
  const nodes = selected(f),
    scope = gitContext(f),
    result = f.querySelector('[data-git-verified]');
  if (!nodes.length || !reference) throw Error('Укажите сервер и ветку, тег или коммит.');
  result.hidden = false;
  result.textContent = 'Проверяем чтение выбранной ревизии…';
  const rows = await Promise.all(
    nodes.map(async (node) => {
      try {
        const reply = await request(node, 'refs', {
          repo,
          project: r.project,
          git_access: r.git?.id,
          verify_ref: reference,
        });
        return { node, commit: resultForRef(reply, reference) };
      } catch {
        return {
          node,
          message: 'Не подтверждён. Проверьте адрес, ревизию и выбранное подключение.',
        };
      }
    }),
  );
  if (!b.isConnected || !current(f, nodes) || gitContext(f) !== scope) return;
  showGitChecks(result, rows);
});
on('git-refs', async (_, b) => {
  const f = b.form,
    r = refs.get(f),
    repo = address(f);
  const nodes = selected(f),
    scope = gitContext(f);
  if (!nodes.length) throw Error('Выберите сервер.');
  const result = await request(nodes[0], 'refs', {
    repo,
    project: r.project,
    git_access: r.git?.id,
  });
  if (!b.isConnected || !current(f, nodes) || gitContext(f) !== scope) return;
  dialog(
    'Выберите ветку, тег или коммит',
    html`<div class="col">
      <small
        >${serverTitle(nodes[0])} · для проверки на всех выбранных серверах нажмите «Проверить
        доступ».</small
      >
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

// Repository credentials are scoped on the executor. The browser only
// receives public key material and opaque handles.
const keyDialogs = new WeakMap();
function suggestProject(source) {
  try {
    const name = new URL(gitURL(source)).pathname
      .split('/')
      .at(-1)
      .replace(/\.git$/, '')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+/, '');
    const slug = (/^[a-z]/.test(name) ? name : 'app-' + name).slice(0, 40).replace(/-+$/, '');
    return slug || '';
  } catch {
    return '';
  }
}
function projectName(f, url) {
  if (!f) return '';
  const input = f.elements.project;
  if (!input.value.trim()) {
    input.value = suggestProject(url);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }
  const project = input.value.trim();
  if (!project) throw Error('Введите название проекта в мастере.');
  return project;
}
function keyLink(item, original) {
  const provider = item.provider || guess(new URL(item.target).hostname);
  const option = grantLink({ kind: 'git', target: item.target, provider });
  if (original?.startsWith('https://')) {
    const u = new URL(original);
    const ssh = new URL(item.target);
    if (u.hostname === ssh.hostname && u.port && new URL(option.href).hostname === u.hostname) {
      const host = new URL(option.href);
      host.port = u.port;
      return { ...option, href: host.href };
    }
  }
  return option;
}
function keySetup(f, initial = '', previous = null) {
  const nodes = targets(f);
  if (!nodes.length) throw Error('Сначала выберите сервер.');
  const original = initial ? gitURL(initial) : '';
  const provider = original ? guess(new URL(original).hostname) : 'github';
  dialog(
    'Ключ репозитория Git · SSH',
    form(
      'create-git-key',
      html`
        <p>
          Ключ будет создан на сервере ${nodes.map(serverTitle).join(', ')}. В Git понадобится
          только публичная часть. Доступ к аккаунту не требуется. Один ключ подходит только для
          указанного репозитория, включая частный Git-сервер.
        </p>
        ${field('url', 'Репозиторий по HTTPS или SSH', original, { required: true, placeholder: 'https://github.com/team/app' })}
        <div data-ssh-result class="col" role="status"></div>
        ${select('provider', 'Git-сервер', gitProviders, provider)}
        ${
          f
            ? html`${toggle('remember', 'Сохранить для обновлений этого проекта', previous ? previous.remember : true)}
                <small
                  >Если снять отметку, доступ истечёт через 15 минут или после первого
                  деплоя.</small
                >`
            : html`<small
                >Подключение сохранится на выбранном сервере только для этого репозитория.</small
              >`
        }
        <div data-key-tools role="status"></div>
        <small data-progress role="status"></small>
      `,
      'Создать SSH-ключ',
    ),
  );
  const d = $('[data-form=create-git-key]');
  forms.set(d, { f, nodes });
  d.elements.url.focus();
  function update() {
    const area = d.querySelector('[data-ssh-result]');
    if (!d.elements.url.value.trim()) return paint(area, html``);
    try {
      const u = new URL(gitURL(d.elements.url.value));
      const target = sshRepository(u.href);
      d.elements.provider.value = guess(u.hostname);
      paint(
        area,
        html`<small class="break">Ссылка для деплоя · ${target}</small> ${
            u.protocol === 'https:' && u.hostname !== 'github.com'
              ? html`<small
                  >Для своего Git сверьте адрес с «Clone → SSH». Если порт или путь отличаются,
                  вставьте SSH-ссылку целиком.</small
                >`
              : u.hostname === 'github.com' && !u.port
                ? html`<small
                    >Подлинность GitHub.com проверяется по опубликованному ключу сервера.</small
                  >`
                : ''
          }`,
      );
    } catch (e) {
      paint(area, html`<small>${e.message}</small>`);
    }
  }
  update();
  if (previous) {
    d.elements.provider.value = previous.provider;
    d.querySelector('[data-progress]').textContent = previous.message;
  }
  d.elements.url.addEventListener('input', update);
}
// A pasted HTTPS link can turn into an SSH clone here. Check all destinations
// before generating even the first key. No repository URL is needed to do so.
async function keyTools(form, nodes) {
  const setup = forms.get(form);
  const slot = form.querySelector('[data-key-tools]');
  slot.replaceChildren();
  for (const node of nodes) {
    form.querySelector('[data-progress]').textContent =
      'Проверяем Git и OpenSSH · ' + serverTitle(node);
    // Older agents may already have the tools but no requirements endpoint.
    const report = await call(
      'package-requirements',
      { method: 'systemd', git: true, ssh: true },
      undefined,
      node,
    ).catch(() => null);
    if (!form.isConnected || !current(setup.f, nodes)) return false;
    const missing = report?.tools?.find(
      (t) => ['ssh', 'git'].includes(t.kind) && t.required && !t.ready,
    );
    if (!missing) continue;
    const pkg = missing.providers?.find((p) =>
      ['git', 'openssh-client', 'openssh-clients'].includes(p),
    );
    setup.missing = { node, pkg };
    paint(
      slot,
      html`<p>${serverTitle(node)} · ${missing.reason}</p>
        ${report.manager && pkg ? button('key-plan-component', 'Проверить установку ' + pkg) : html`<small>Проверьте доступ к пакетам и поддержку APT или DNF.</small>`}`,
    );
    return false;
  }
  return true;
}
on('key-plan-component', (_, b) => {
  const form = b.form;
  const {
    f,
    nodes,
    missing: { node, pkg },
  } = forms.get(form);
  const valid = () => signedIn() && current(f, nodes);
  if (!valid()) throw Error('Выберите исходный сервер.');
  const original = gitURL(form.elements.url.value);
  const previous = {
    provider: form.elements.provider.value,
    remember: !!form.elements.remember?.checked,
  };
  const restore = (message) => {
    if (valid()) keySetup(f, original, { ...previous, message });
  };
  return review(
    'install',
    { component: pkg },
    {
      node,
      valid,
      back: () => restore(''),
      async apply(op, payload, stillValid) {
        dialog(
          'Установка компонента',
          html`<p id="key-install-progress" role="status">
            Устанавливаем ${pkg} и проверяем версию на ${serverTitle(node)}…
          </p>`,
        );
        const progress = $('#key-install-progress');
        let note;
        try {
          const answer = await confirmedMutation(node, op, payload);
          note = answer
            ? writeWarning(answer, pkg + ' установлен. Можно продолжить создание ключа.')
            : 'Запрос на установку отправлен владельцу.';
        } catch (e) {
          note = e.message;
        }
        if (!stillValid()) return;
        if (f) f.querySelector('[data-action=recheck-tools]')?.click();
        if (progress.closest('#modal[open]')) restore(note);
        else toast(serverTitle(node) + ' · ' + note);
      },
    },
  );
});
on('deploy-key', (_, b) => {
  const f =
    b.form?.id === 'deploy-form' ? b.form : forms.get(b.form)?.f || profilesView()?.f || null;
  keySetup(f, f?.elements.repo.value.trim() || '');
});
onForm('create-git-key', async (d, form) => {
  const { f, nodes } = forms.get(form);
  if (!current(f, nodes)) throw Error('Изменился выбранный сервер. Откройте настройки заново.');
  const original = gitURL(d.url);
  const target = sshRepository(original);
  const project = projectName(f, target);
  const scope = f ? (d.remember ? 'project' : 'once') : 'server';
  const payload = {
    id: requestId(),
    kind: 'git',
    target,
    provider: d.provider,
    generate: true,
    defer_host: true,
    project,
    scope,
    label: new URL(target).pathname
      .slice(1)
      .replace(/\.git$/, '')
      .slice(0, 80),
  };
  const created = [];
  const busy = form.querySelector('[data-progress]');
  const submit = form.querySelector('button[type=submit]');
  submit.disabled = true;
  try {
    if (!(await keyTools(form, nodes))) return;
    if (
      gitURL(form.elements.url.value) !== original ||
      form.elements.provider.value !== d.provider ||
      (f && !!form.elements.remember.checked !== !!d.remember)
    ) {
      throw Error('Параметры изменились. Проверьте ссылку и нажмите «Создать SSH-ключ» ещё раз.');
    }
    for (const node of nodes) {
      busy.textContent = 'Создаём ключ · ' + serverTitle(node);
      const key = await request(node, 'save', payload);
      created.push({ ...key, node });
      if (!form.isConnected || !current(f, nodes))
        throw Error('Настройки изменились. Ключ отменён.');
    }
  } catch (e) {
    await Promise.allSettled(created.map((c) => request(c.node, 'revoke', { id: c.id })));
    throw e;
  } finally {
    submit.disabled = false;
    busy.textContent = '';
  }
  if (f)
    bind(f, {
      ...created[0],
      original,
      repo: target,
      branch: f.elements.branch.value,
      nodes,
      keys: created,
    });
  publicKeys(f, created, original);
});
function publicKeys(f, keys, original = '') {
  const first = keys[0];
  const option = keyLink(first, original);
  const needs = keys.some((k) => k.needs_host_key);
  const host = new URL(first.target).hostname;
  dialog(
    'Добавьте ключ в репозиторий',
    html`<div id="ssh-copy" class="col">
      <small class="break">${first.target}</small>
      <b>1. Скопируйте публичный ключ</b>
      ${keys.map(
        (entry, i) =>
          html`<div class="col">
            <label class="field"
              ><span>Публичный ключ · ${serverTitle(entry.node)}</span>
              <textarea readonly rows="3" data-public-key="${i}">${entry.public_key}</textarea>
            </label>
            <div class="actions">
              ${button('copy-git-key', 'Скопировать публичный ключ', { id: i })}
            </div>
          </div>`,
      )}
      <b>2. Сохраните ключ в Git</b>
      <a class="source-url break" href="${option.href}" target="_blank" rel="noopener noreferrer"
        >${option.label} ↗</a
      >
      <p>
        ${first.provider === 'github' ? 'В Title укажите Arivo, в Key вставьте публичный ключ. Снимите Allow write access и нажмите Add key.' : option.help}
      </p>
      <b>3. Проверьте доступ</b>
      ${
        needs
          ? html` <small class="break"
                >Подтвердите подлинность ${host}. Возьмите у администратора Git публичный ключ
                SSH-сервера или строку known_hosts. Проверьте отпечаток по независимому каналу. Это
                отдельный ключ сервера.</small
              >
              ${area('server_public', 'Проверенный ключ SSH-сервера', '', 'ssh-ed25519 AAAA…', 2)}`
          : ''
      }
      <div role="status" data-key-result></div>
      <div class="actions end">
        ${button('close', f ? 'Вернуться к проекту' : 'Закрыть')}${button('verify-git-key', 'Проверить доступ', { kind: 'primary' })}
      </div>
    </div>`,
  );
  keyDialogs.set($('#ssh-copy'), { f, keys });
}
on('copy-git-key', async (id, b) => {
  const text = b.closest('#ssh-copy').querySelector('[data-public-key="' + id + '"]');
  text.focus();
  text.select();
  try {
    await navigator.clipboard.writeText(text.value);
    toast('Публичный ключ скопирован');
  } catch {
    toast('Ключ выделен. Скопируйте его сочетанием клавиш или через меню.');
  }
});
on('public-git-key', (id, b) => {
  if (b.form?.id === 'deploy-form') {
    const f = b.form,
      c = refs.get(f).git;
    return publicKeys(f, c.keys || [{ ...c, node: selected(f)[0] }], c.original);
  }
  const { f, groups, nodes } = profilesView();
  publicKeys(
    f,
    groups[id].map((c, i) => ({ ...c, node: nodes[i] })),
  );
});
on('verify-git-key', async (_, b) => {
  const area = b.closest('#ssh-copy');
  const { f, keys } = keyDialogs.get(area);
  const result = area.querySelector('[data-key-result]');
  const known = area.querySelector('[name=server_public]')?.value.trim();
  if (
    !current(
      f,
      keys.map((c) => c.node),
    )
  )
    throw Error('Выберите исходный сервер.');
  const reference = f?.elements.branch.value.trim();
  const scope = f && gitContext(f),
    nodes = keys.map((k) => k.node);
  if (f && !reference) throw Error('Выберите ветку, тег или коммит.');
  if (keys.some((c) => c.needs_host_key) && !known)
    throw Error('Подтвердите публичный ключ SSH-сервера.');
  b.disabled = true;
  result.textContent = 'Проверяем чтение репозитория…';
  result.classList.remove('good');
  try {
    const rows = [];
    for (const c of keys) {
      if (!area.isConnected || !current(f, nodes) || (f && gitContext(f) !== scope)) return;
      try {
        if (c.needs_host_key) {
          await request(c.node, 'confirm-host', {
            id: c.id,
            public_key: c.public_key,
            known_host: known,
          });
          c.needs_host_key = false;
        }
        const reply = await request(c.node, 'refs', {
          repo: c.target,
          project: c.project || '',
          git_access: c.id,
          verify_ref: reference,
        });
        const commit = reference ? resultForRef(reply, reference) : reply.items?.[0]?.sha;
        if (!commit) throw Error();
        rows.push({ node: c.node, commit });
      } catch {
        rows.push({
          node: c.node,
          message: 'Чтение не подтверждено. Проверьте публичный ключ, адрес и ревизию.',
        });
      }
    }
    if (!area.isConnected || !current(f, nodes) || (f && gitContext(f) !== scope)) return;
    showGitChecks(result, rows);
    if (f) showGitChecks(f.querySelector('[data-git-verified]'), rows);
    if (rows.every((r) => r.commit) && new Set(rows.map((r) => r.commit)).size === 1) {
      result.append(
        document.createTextNode(
          f
            ? 'Вернитесь к проекту и нажмите «Определить по файлам».'
            : 'Подключение доступно в мастере «Из Git».',
        ),
      );
    }
  } finally {
    b.disabled = false;
  }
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
      account: !ctx.f && !ctx.project,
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

function accessDialog(kind, f, target = '', old = null, uses = null) {
  const registry = kind === 'registry',
    ssh = target.startsWith('ssh://');
  const nodes = uses ? uses.map((r) => r.node) : targets(f);
  const url = target && !registry ? new URL(gitURL(target)) : null;
  const project =
    f && !registry
      ? projectName(f, target)
      : f?.elements.project.value.trim() || old?.project || '';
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
          registry
            ? 'Адрес реестра'
            : f || project
              ? 'Репозиторий'
              : 'Адрес Git-сервера с префиксом установки',
          target,
          {
            required: true,
            readonly: !!old || !!target,
            placeholder: registry ? 'registry.example.org' : 'https://git.example.org/',
          },
        )}
        ${select('provider', registry ? 'Реестр' : 'Git-сервер', registry ? registryProviders : gitProviders, provider)}
        <div class="col" data-access-link></div>
        ${!old && !registry && !ssh ? html`<div class="actions">${button('deploy-key', 'Вместо токена создать SSH-ключ')}</div>` : ''}
        ${
          ssh
            ? html`
                ${url.hostname === 'github.com' && (!url.port || url.port === '22') ? html`<small>GitHub.com · публичный ключ сервера уже известен Arivo.</small>` : area('known_host', 'Проверенный ключ сервера из known_hosts', '', (url.port && url.port !== '22' ? '[' + url.hostname + ']:' + url.port : url.hostname) + ' ssh-ed25519 …', 2)}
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
        ${old ? html`<small>Проверим каждое назначение на выбранных серверах перед отдельным подтверждением. Доступ сохранится только на этих узлах. Срок проверки — до 15 минут.</small>` : ''}
        ${old && uses.some((r) => !r.instances.length) && (registry || (provider === 'other' && old.target === old.base)) ? field('probe', registry ? 'Проверить образ' : 'Проверить репозиторий', '', { required: true }) : ''}
        <small data-grant-progress role="status" hidden></small>
      `,
      old ? 'Подготовить замену' : f ? 'Применить' : 'Сохранить подключение',
    ),
  );
  const d = $('[data-form=grant-save]');
  forms.set(d, { f, kind, old, project, nodes, repo, ssh, uses });
  if (old) d.elements.provider.disabled = true;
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
  (target
    ? d.elements.known_host || d.elements.login || d.elements.generate
    : d.elements.target_address
  )?.focus();
}
on('git-connect', (_, b) => accessDialog('git', b.form, address(b.form)));
on('registry-connect', (host, b) => accessDialog('registry', b.form, host));
on('add-server-git', (id) => accessDialog('git', null, id));
on('add-server-registry', () => accessDialog('registry', null));

onForm('grant-save', async (data, d) => {
  const { f, kind, old, project, nodes, ssh, uses } = forms.get(d);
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
    provider: old?.provider || data.provider,
    known_host: data.known_host || '',
    generate: !!data.generate,
    defer_host: !!data.generate && !data.known_host,
    ca: data.ca || '',
    label: data.label.trim(),
    expires: data.until ? Math.floor(new Date(data.until).getTime() / 1000) : 0,
  };
  if (old) {
    if (uses.some((r) => r.unavailable)) throw Error('Проверьте доступность серверов.');
    payload.probe = data.probe?.trim() || '';
    return stageReplacement(d, old, uses, payload);
  }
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
    await Promise.allSettled(created.map((v) => request(v.node, 'revoke', { id: v.id })));
    throw e;
  } finally {
    d.querySelector('[type=submit]').disabled = false;
    busy.hidden = true;
  }
  const link = { ...created[0], nodes, keys: created };
  if (f) bind(f, link);
  d.reset();
  if (link.public_key) {
    publicKeys(f, created, target);
  } else if (f) {
    close();
    toast(link.temporary ? 'Доступ добавлен для одного запуска' : 'Доступ сохранён для проекта');
  } else await profiles(null);
});

const profileViews = new WeakMap();
async function profiles(f, kind = '') {
  const nodes = targets(f);
  if (!nodes.length) throw Error('Выберите сервер.');
  const settled = await Promise.allSettled(nodes.map((node) => request(node, 'list')));
  const lists = settled.map((r) =>
    r.status === 'fulfilled' && Array.isArray(r.value) ? r.value : [],
  );
  const failed = nodes.filter((_, i) => settled[i].status === 'rejected');
  if (!current(f, nodes)) return;
  const rows = lists[0].filter(
    (c) =>
      lists.every((list) =>
        list.some(
          (x) =>
            x.id === c.id &&
            x.kind === c.kind &&
            x.project === c.project &&
            x.target === c.target &&
            x.base === c.base,
        ),
      ) &&
      (!kind || c.kind === kind) &&
      (!f || !c.project || c.project === f.elements.project.value.trim()),
  );
  dialog(
    f ? 'Выберите подключение' : 'Git и реестры',
    html`<div class="col" id="source-profiles">
      <small>${nodes.map(serverTitle).join(', ')}</small>
      ${failed.length ? html`<small class="warn">Не проверены · ${failed.map(serverTitle).join(', ')}. Повторите после подключения. Успех на одном узле не подтверждает доступ на другом.</small>` : ''}
      ${kind === 'registry' ? '' : html`<small>«Мои репозитории» показывает только выданный провайдером доступ. У каждого сервера собственные подключения. Ключ одного репозитория нельзя использовать как общий.</small>`}
      ${
        rows.length
          ? rows.map(
              (c, i) =>
                html`<div class="box col">
                  <b class="break">${c.label}</b>
                  <small class="break"
                    >${c.kind === 'git' ? 'Git' : 'Реестр'} · ${c.target} ·
                    ${c.project || (c.target.startsWith('ssh:') ? 'Один репозиторий' : 'Общее подключение сервера')}${c.expires ? ' · до ' + stamp(c.expires) : ''}</small
                  >
                  <div class="actions">
                    ${c.public_key ? button('public-git-key', 'Публичный ключ', { id: i }) : ''}
                    ${!f && c.kind === 'git' && !c.project && !c.target.startsWith('ssh:') && c.provider !== 'other' ? button('browse-repos', 'Проверить и показать репозитории', { id: i }) : ''}
                    ${
                      f
                        ? html`${button('use-profile', 'Выбрать', { id: i })}${c.kind === 'git' && !c.project && !c.target.startsWith('ssh:') && c.provider !== 'other' ? button('browse-repos', 'Репозитории', { id: i }) : ''}`
                        : html`${button('rotate-profile', 'Где используется и как заменить', { id: i })}${button('revoke-profile', 'Удалить подключение', { id: i, kind: 'danger' })}`
                    }
                  </div>
                </div>`,
            )
          : html`<p>
              ${f ? 'Нет подходящих подключений на выбранных серверах. Добавьте доступ в мастере.' : 'Сохранённых подключений пока нет.'}
            </p>`
      }
      ${kind !== 'registry' ? html`<div class="actions">${button('github-account', 'Подключить GitHub', { symbol: 'branch' })}${button('deploy-key', 'Ключ репозитория Git')}</div>` : ''}
      ${
        !f
          ? html`<div class="actions">
              ${button('add-server-git', 'GitLab, Gitea или другой Git')}${button('add-server-registry', 'Добавить реестр', { symbol: 'plus' })}
            </div>`
          : button('close', 'Вернуться к проекту')
      }
    </div>`,
  );
  profileViews.set($('#source-profiles'), {
    rows,
    f,
    nodes,
    groups: rows.map((c) => lists.map((list) => list.find((x) => x.id === c.id))),
  });
}
const profilesView = () => profileViews.get($('#source-profiles'));
on('source-profiles', () => profiles(null));
on('git-saved', (_, b) => profiles(b.form, 'git'));
on('registry-saved', (_, b) => profiles(b.form, 'registry'));
on('rotate-profile', (id) => {
  const c = profilesView().rows[id];
  return inspectUses(c, (rows) => accessDialog(c.kind, null, c.target, c, rows));
});
on('revoke-profile', (id) => {
  const { rows, nodes } = profilesView();
  const c = rows[id];
  const node = nodes[0];
  const scope = c.project
    ? 'Проект · ' + c.project
    : c.target.startsWith('ssh:')
      ? 'Один репозиторий'
      : 'Все проекты этого сервера';
  confirmAction(
    'Удалить подключение из Arivo?',
    html`<span class="break"
        ><b>${c.label} · ${serverTitle(node)}</b><br />${scope} · ${c.target}</span
      >
      <br />Следующая сборка или обновление может потребовать новое подключение. Запущенные сервисы
      продолжат работу.
      ${c.kind === 'registry' ? 'Для полного отзыва удалите токен или смените пароль в реестре.' : c.target.startsWith('ssh:') || c.public_key ? 'Открытый ключ останется у Git-провайдера. Удалите его отдельно в Deploy keys репозитория.' : 'Токен Git останется действующим. Для полного отзыва отключите его у Git-провайдера.'}`,
    'Удалить из Arivo',
    async () => {
      if (node !== state.node) throw Error('Выбран другой сервер. Проверьте подключения заново.');
      const anchor = $('#modal [data-action=confirm]');
      await request(node, 'revoke', { id: c.id });
      if (!anchor.isConnected || !anchor.closest('dialog[open]') || node !== state.node) return;
      toast('Подключение удалено с сервера ' + serverTitle(node));
      await profiles(null);
    },
  );
});
on('use-profile', (id) => {
  const { rows, f, nodes } = profilesView(),
    c = rows[id];
  if (!current(f, nodes)) return;
  if (c.kind === 'git') {
    const ssh = c.target.startsWith('ssh:');
    const exact = !!c.project || ssh;
    const here = f.elements.repo.value.trim() ? address(f) : '';
    if (!here && !exact) {
      if (c.provider !== 'other') return browse({ f, nodes, c, priv: c.provider === 'github' });
      throw Error('Укажите ссылку в мастере.');
    }
    const clean = (v) => v.replace(/\.git$/, '');
    if (
      here &&
      (exact
        ? clean(ssh ? sshRepository(here) : here) !== clean(c.target)
        : !here.startsWith(c.base))
    )
      throw Error('Подключение относится к другому адресу.');
    if (exact) projectName(f, c.target);
    if (ssh) {
      const keys = profilesView().groups[id].map((v, i) => ({ ...v, node: nodes[i] }));
      bind(f, { ...c, repo: c.target, branch: f.elements.branch.value, nodes, keys });
      if (keys.some((v) => v.needs_host_key)) return publicKeys(f, keys);
      close();
      return;
    }
  }
  bind(f, { ...c, nodes });
  close();
});
function githubAccount(f) {
  const nodes = targets(f);
  if (!nodes.length) throw Error('Сначала выберите сервер.');
  dialog(
    'Подключить GitHub.com',
    form(
      'github-account',
      html`
        <small>${nodes.map(serverTitle).join(', ')}</small>
        <p>
          Один токен для выбранных репозиториев аккаунта. Подключение сохраняется на этих серверах и
          доступно их проектам.
        </p>
        <a
          class="source-url"
          target="_blank"
          rel="noopener noreferrer"
          href="https://github.com/settings/personal-access-tokens/new?name=Arivo&contents=read"
          >Создать токен GitHub для чтения ↗</a
        >
        <ol class="git-steps">
          <li>В Resource owner выберите свой аккаунт или организацию.</li>
          <li>В Repository access выберите All repositories или Only select repositories.</li>
          <li>Для Contents оставьте Read-only. Скопируйте токен в поле ниже.</li>
        </ol>
        <small
          >Для разных владельцев нужны отдельные подключения. Организация может потребовать
          одобрение.</small
        >
        ${field('token', 'Токен GitHub', '', { type: 'password', required: true, autocomplete: 'new-password', maxLength: 8192 })}
        ${field('label', 'Название подключения', 'GitHub.com', { required: true, maxLength: 90 })}
        <small role="status"></small>
      `,
      'Проверить и сохранить',
    ),
  );
  forms.set($('[data-form=github-account]'), { f, nodes });
}
on('github-account', (_, b) =>
  githubAccount(b.form?.id === 'deploy-form' ? b.form : profilesView()?.f || null),
);
onForm('github-account', async (d, form) => {
  const { f, nodes } = forms.get(form);
  if (!current(f, nodes)) throw Error('Сервер изменился. Откройте настройки заново.');
  const target = 'https://github.com/';
  const payload = {
    id: requestId(),
    kind: 'git',
    target,
    base: target,
    scope: 'server',
    provider: 'github',
    verify_account: true,
    secret: d.token.trim(),
    label: d.label.trim(),
  };
  const saved = [];
  const submit = form.querySelector('button[type=submit]');
  const status = form.querySelector('[role=status]');
  submit.disabled = true;
  try {
    for (const node of nodes) {
      status.textContent = 'Проверяем доступ к GitHub · ' + serverTitle(node);
      saved.push({ ...(await request(node, 'save', payload)), node });
      if (!form.isConnected || !current(f, nodes))
        throw Error('Настройки изменились. Подключение отменено.');
    }
  } catch (e) {
    await Promise.allSettled(saved.map((c) => request(c.node, 'revoke', { id: c.id })));
    throw e;
  } finally {
    form.elements.token.value = '';
    status.textContent = '';
    submit.disabled = false;
  }
  toast('GitHub подключён. Доступ сохранён.');
  if (f) return browse({ f, nodes, c: saved[0], priv: true });
  await profiles(null);
});
async function browse({ f, nodes, c, priv = false, page = 1, q = '' }) {
  if (!current(f, nodes)) return;
  dialog(
    'Репозитории · ' + c.label,
    html`<div class="col" id="source-profiles">
      <div role="status" id="repo-loading" class="row">
        <i class="task-ring"></i>Получаем список из Git…
      </div>
      ${button('repo-back', 'К подключениям')}
    </div>`,
  );
  const marker = $('#repo-loading');
  profileViews.set($('#source-profiles'), { f, nodes, c });
  let data;
  try {
    data = await request(nodes[0], 'repositories', { id: c.id, private: priv, page });
  } catch (e) {
    if (marker.isConnected) paint(marker, html`<p role="alert">${e.message}</p>`);
    return;
  }
  if (!marker.isConnected || !current(f, nodes)) return;
  const repositories = data.repositories;
  const next = data.more;
  const github = c.provider === 'github';
  dialog(
    'Репозитории · ' + c.label,
    html`<div class="col" id="source-profiles">
      ${field('repo-query', 'Поиск на странице', q, { type: 'search', placeholder: 'Владелец или название' })}
      ${github ? toggle('private', 'Только приватные', priv, 'private-repos') : ''}
      <div class="repo-choices">
        ${repositories.map(({ name, private: closed }, i) => (f ? button('use-repo', name + (closed ? ' · приватный' : ''), { id: i }) : html`<div data-repo-item class="break">${name}${closed ? ' · приватный' : ''}</div>`))}
        <small id="repo-empty" hidden>На этой странице совпадений нет.</small>
      </div>
      ${!repositories.length ? html`<p>Проверьте выбранного владельца и права доступа к приватным проектам. ${f ? 'Можно вставить ссылку прямо в мастер.' : ''}</p>` : ''}
      <div class="spread wrap">
        <small>Страница ${page} · ${repositories.length} репозиториев</small>
        <div class="actions">
          ${page > 1 ? button('repo-page', 'Назад', { id: page - 1 }) : ''}
          ${next ? button('repo-page', 'Дальше', { id: page + 1 }) : ''}
        </div>
      </div>
      <div class="actions">
        ${button('repo-back', 'К подключениям')}${button('close', 'Закрыть')}
      </div>
    </div>`,
  );
  const view = $('#source-profiles');
  const ctx = { f, nodes, c, priv, repositories, page, q };
  profileViews.set(view, ctx);
  const search = view.querySelector('[name=repo-query]');
  search.oninput = () => {
    ctx.q = search.value;
    let found = false;
    for (const entry of view.querySelectorAll('.repo-choices button,[data-repo-item]')) {
      entry.hidden = !searchKey(entry.textContent).includes(searchKey(ctx.q));
      found ||= !entry.hidden;
    }
    $('#repo-empty').hidden = found;
  };
  search.oninput();
}
on('repo-back', () => profiles(profilesView().f, 'git'));
onChange('private-repos', (_, el) => browse({ ...profilesView(), priv: el.checked, page: 1 }));
on('repo-page', (value) => browse({ ...profilesView(), page: Number(value) }));
on('browse-repos', (id) => {
  const { rows, f, nodes } = profilesView();
  const c = rows[id];
  return browse({ f, nodes, c, priv: c.provider === 'github' });
});
on('use-repo', (id) => {
  const { f, nodes, c, repositories } = profilesView();
  if (!current(f, nodes)) return;
  projectName(f, repositories[id].repo);
  bind(f, { ...c, ...repositories[id], nodes });
  close();
});
