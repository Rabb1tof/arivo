import { dnsValues, dnsReview, checkDns } from './network-templates.js';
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
  onChange,
  onForm,
  button,
  icon,
  iconButton,
  primary,
  heading,
  segmented,
  tabs,
  help,
  close,
  dialog,
  empty,
  status,
  badge,
  facts,
  bytes,
  number,
  stamp,
  reference,
  card,
  confirmAction,
  toast,
} from './components.js';
import { state, call, mutate, go, refresh, panel } from './client.js';
import {
  background,
  checkDelivery,
  clearProfile,
  offerProfiles,
  profileRequest,
  syncProfile,
  useProfile,
} from './code-profiles.js';
import { checkDraft, verifyDraft } from './deploy-tools.js';
import { accessNode, accessIssue, accessNote, resolvePermissions } from './server-access.js';
import { explanation } from './access-rules.js';
import { domainEditor, domainValues } from './domain-fields.js';
import { domainPolicy, checkDomains } from './domain-policy.js';
import { freshDraft, freshFields, personalEnv, setupPersonal } from './personal.js';
import { readCatalog, chooseName, chooseZone, inventory, changeCatalog } from './catalog.js';
import { methods, header } from './projects.js';
import { submitDeployment, submitTask, deploying } from './deployments.js';
import { serverProxy } from './proxy.js';
import { gitURL } from './source-links.js';
import {
  attachConnections,
  linked,
  linkFields,
  reportImages,
  syncConnections,
} from './connections.js';
import {
  sourceSelector,
  sourceFields,
  syncSources,
  usesYaml,
  keepYaml,
  serverTitle,
} from './sources.js';
import { destinations, syncDestinations, selected, reviewPlacement } from './placements.js';
import { rotationFields, syncRotation, rotation } from './docker-logs.js';
import { instanceState } from './instance-state.js';
import {
  suggestedPort,
  editRevision,
  expectedBinding,
  verifyDirectBinding,
  directLegacyHint,
  publicationHint,
  directHint,
  directRisk,
  directPort,
  checkPort,
  validatePort,
} from './publication.js';
import { variableFields, readVariables, removedKeys } from './variables.js';
import { bindingLabel, containerPorts, readPorts } from './container-ports.js';
import {
  templateById,
  templateDraft,
  templateEnv,
  templatePorts,
  templateSetup,
  connectionPreview,
  telegramSetup,
} from './templates.js';
import {
  serviceInput,
  setProfile,
  chooseService,
  syncPublicUrl,
  composeEnv,
  readPaths,
  writePaths,
} from './compose.js';

import { blocked, launchImpact, readProtection, requirePlan } from './launch-impact.js';
const suggestions = new WeakMap();
const reviewedPlans = new WeakMap();
function sourceKey(f) {
  return JSON.stringify([
    f.targetNode,
    linked(f),
    ...['repo', 'branch', 'directory'].map((k) => f.elements[k].value.trim()),
  ]);
}

function payloadFor(f, config) {
  const remove = removedKeys(f);
  // Older agents reject unknown fields on preview and deployment.
  const { redirect_aliases, ...base } = config;
  return {
    config: redirect_aliases ? config : base,
    ...(f.editVersion ? { expected_config: f.editVersion } : {}),
    ...profileRequest(f),
    ...(keepYaml(f) ? { keep_compose: true } : {}),
    edit: f.existing,
    merge_env: f.existing,
    ...(remove.length ? { remove_env: remove } : {}),
  };
}

const numberField = (fieldName, label, value, min, max, step = 1) =>
  field(fieldName, label, value || '', { type: 'number', min, max, step, placeholder: 'Не задан' });
function model(f) {
  const data = Object.fromEntries(new FormData(f));
  const method = f.elements.method.value;
  const recipe = f.recipe;
  const repo = recipe?.repo || (data.repo?.trim() ? gitURL(data.repo) : '');
  const publication =
    f.direct || background(f) ? { domains: [], redirect_aliases: false } : domainValues(f);
  const env = personalEnv(f, readVariables(f, data.env), publication.domains[0]);
  const ports = recipe ? templatePorts(f) : method === 'systemd' ? [] : readPorts(f);
  return {
    project: data.project.trim(),
    instance: data.instance.trim(),
    ...linked(f),
    method,
    repo,
    branch: recipe?.branch || (repo ? data.branch.trim() : ''),
    ...(recipe ? { template: recipe.id, ...(recipe.recipe ? { recipe: recipe.recipe } : {}) } : {}),
    directory: repo ? data.directory.trim() : '',
    source: usesYaml(f) ? 'compose.yaml' : data.source.trim(),
    ...(usesYaml(f) && data.yaml ? { compose_yaml: data.yaml } : {}),
    version: data.version.trim(),
    service: method === 'compose' ? data.service.trim() : '',
    start: method !== 'compose' ? data.start : '',
    build: method === 'systemd' ? data.build : '',
    env: recipe ? templateEnv(f, env) : method === 'compose' ? composeEnv(f, env) : env,
    ...(!f.direct && method === 'compose' && data.paths.trim()
      ? { paths: readPaths(data.paths) }
      : f.editVersion && f.hadPaths
        ? { paths: [] }
        : {}),
    port: background(f) ? 0 : Number(data.port),
    publish: data.expose ? Number(data.publish) : 0,
    ...(f.direct && data.expose ? { direct_public: true } : {}),
    bind: method !== 'systemd' ? Number(data.bind) : 0,
    ...(ports.length || f.hadPorts ? { ports } : {}),
    ...(recipe?.id === 'adguard-home' ? { dns: dnsValues(f) } : {}),
    memory: Number(data.memory),
    cpu: Number(data.cpu),
    restart: data.restart,
    ...rotation(f, method, data),
    ...publication,
    health: background(f) ? '' : data.health.trim(),
  };
}
function settingsOnly(config) {
  const { publish, direct_public, domains, redirect_aliases, ...settings } = config;
  return JSON.stringify(settings);
}
function addressesOnly(f, config) {
  return (
    f.existing &&
    f.initial &&
    (!(f.recipe?.domain || f.recipe?.id === 'wg-easy') ||
      f.initial.domains[0] === config.domains[0]) &&
    !removedKeys(f).length &&
    settingsOnly(f.initial) === settingsOnly(config) &&
    (config.publish !== f.initial.publish ||
      config.redirect_aliases !== f.initial.redirect_aliases ||
      JSON.stringify(f.initial.domains) !== JSON.stringify(config.domains))
  );
}
function proposal(f) {
  const prefix = f.elements.project.value.trim(),
    instance = f.elements.instance.value.trim();
  const zone = f.elements.zone?.value || '';
  if (!zone || !prefix) return '';
  return prefix + (instance && instance !== 'prod' ? '-' + instance : '') + '.' + zone;
}
// Recompute for the actual destinations, including a second server selected
// inside this form. A private port binding is independent of publication.
function needsNetwork(f, draft) {
  // Removing the final public address still uses the binding operation.
  if (!draft && f.initial && (f.initial.publish || f.initial.domains?.length)) {
    try {
      draft = model(f);
    } catch {
      /* the draft may be incomplete while typing */
    }
  }
  if (draft)
    return !!(
      draft.publish ||
      draft.direct_public ||
      draft.domains?.length ||
      draft.dns ||
      draft.ports?.some((p) => p.public) ||
      addressesOnly(f, draft)
    );
  return (
    f.elements.expose.checked ||
    (!f.direct && !background(f) && !!f.elements.domains.value.trim()) ||
    !!f.elements.publicClient?.checked ||
    f.recipe?.id === 'adguard-home' ||
    !!f.querySelector('[name=bind-public]:checked:enabled')
  );
}
function launchAccess(f, draft) {
  let ids;
  try {
    ids = selected(f);
  } catch {
    ids = [state.node];
  }
  const publishing = needsNetwork(f, draft);
  const issues = ids
    .map((id) => {
      const node = accessNode(id);
      const busy = f.checkingPermissions.has(id)
        ? 'Проверяем разрешения выбранного сервера. Дождитесь ответа.'
        : '';
      return (
        accessIssue('app-deploy', { node, busy }) ||
        (publishing && accessIssue('network', { node }))
      );
    })
    .filter(Boolean);
  const slot = f.querySelector('[data-launch-permissions]');
  const stamp = JSON.stringify([ids, issues]);
  if (f.permissionStamp !== stamp) {
    f.permissionStamp = stamp;
    slot.hidden = !issues.length;
    paint(
      slot,
      html`${issues.map((item) => accessNote(item, { open: true, refresh: false }))}
      ${
        issues.length
          ? html`<small
                >${
                  issues.some((i) => i.key === 'network')
                    ? 'Для внутреннего запуска уберите домен и публичные порты, если это позволяет шаблон. Сверьте правила сети для каждого сервера.'
                    : 'Можно заполнить черновик или выбрать другой доступный сервер.'
                }</small
              >
              ${issues.some((i) => i.kind === 'policy' || i.kind === 'error' || i.kind === 'unavailable') ? html`<div>${button('check-launch-rights', 'Проверить разрешения', { symbol: 'rotate' })}<small data-rights-result class="break"></small></div>` : ''}`
          : ''
      }`,
    );
  }
  const submit = f.querySelector('[type=submit]');
  if (!f.hasAttribute('aria-busy') && !deploying(f.projectId)) {
    submit.disabled = !!issues.length;
    if (issues.length) submit.setAttribute('aria-describedby', slot.id);
    else submit.removeAttribute('aria-describedby');
  }
  return issues[0];
}

on('check-launch-rights', async (_, b) => {
  const f = b.form,
    start = selected(f),
    active = state.node;
  b.disabled = true;
  b.textContent = 'Проверяем права…';
  f.querySelector('[data-rights-result]').textContent = '';
  const isCurrent = () =>
    b.isConnected && state.node === active && JSON.stringify(start) === JSON.stringify(selected(f));
  try {
    const checks = [];
    for (const id of start) {
      const node = accessNode(id);
      if (
        !node?.online ||
        node.control === false ||
        node.broker === false ||
        !Array.isArray(node.snapshot?.privileges?.enabled)
      )
        continue;
      const limits = await call('server-permissions', {}, AbortSignal.timeout(12000), id).catch(
        () => null,
      );
      if (!isCurrent() || accessNode(id) !== node) return;
      if (!Array.isArray(limits?.enabled) || limits.error) {
        f.querySelector('[data-rights-result]').textContent =
          serverTitle(id) +
          ' · Не удалось подтвердить разрешения. Проверьте подключение и повторите проверку.';
        return;
      }
      checks.push({ node, limits });
    }
    // A partial result cannot authorize a different set of destinations.
    if (isCurrent() && checks.every(({ node }) => accessNode(node.id) === node)) {
      for (const { node, limits } of checks)
        node.snapshot = { ...node.snapshot, privileges: limits };
      const blocked = launchAccess(f);
      syncDestinations(f);
      if (!blocked) toast('Разрешения проверены. Черновик сохранён.');
    }
  } finally {
    if (b.isConnected) {
      b.disabled = false;
      b.textContent = 'Проверить разрешения';
    }
  }
});

function sync(f) {
  const method = f.elements.method.value;
  const git = f.dataset.source === 'git';
  f.querySelector('[data-repo]').hidden = !git;
  f.elements.repo.disabled = !git;
  f.elements.repo.required = git;
  f.querySelector('[data-git]').hidden = !git || !f.elements.repo.value.trim();
  $('#detect-hint').textContent = 'Ветка ' + (f.elements.branch.value || 'main');
  f.elements.source.closest('.field-help').querySelector('[data-action=help]').dataset.id = git
    ? method === 'docker'
      ? 'Если файл называется Dockerfile, поле можно оставить пустым.'
      : method === 'compose'
        ? 'Путь к файлу в репозитории.'
        : 'Путь к исполняемому файлу или задайте команду в «Профи».'
    : method === 'docker'
      ? 'Укажите готовый Docker-образ с тегом.'
      : 'Укажите имя файла из /srv/arivo/sources.';
  const commands = [
    method === 'systemd' ? f.elements.build.value : '',
    method !== 'compose' ? f.elements.start.value : '',
  ].filter(Boolean);
  paint(
    '#command-hint',
    commands.length
      ? html`<small>Команды из «Профи»</small
          >${commands.map((cmd) => html`<code class="break">${cmd}</code>`)}`
      : html``,
  );
  for (const node of f.querySelectorAll('[data-methods]'))
    node.hidden = !node.dataset.methods.split(' ').includes(method);
  for (const input of f.querySelectorAll('#container-ports input, #container-ports select'))
    input.disabled = method === 'systemd';
  const title = f.elements.source.closest('label').querySelector('span');
  title.textContent =
    method === 'docker'
      ? git
        ? 'Путь к Dockerfile'
        : 'Образ с тегом'
      : method === 'compose'
        ? 'Путь к файлу Compose'
        : git
          ? 'Путь к программе после сборки'
          : 'Файл на сервере';
  f.elements.source.placeholder =
    method === 'docker'
      ? git
        ? 'Dockerfile'
        : 'nginx:alpine'
      : method === 'compose'
        ? 'compose.yaml'
        : git
          ? 'target/release/app'
          : 'my-app';
  syncRotation(f, method);
  syncSources(f);
  syncConnections(f);
  checkDraft(f);
  f.elements.port.closest('label').querySelector('span').textContent =
    method === 'systemd' ? (f.direct ? 'Порт приложения' : 'Локальный порт') : 'Порт контейнера';
  const domainSlot = method === 'compose' ? $('#compose-domain-slot') : $('#other-domain-slot');
  if ($('#domain-fields').parentNode !== domainSlot) domainSlot.append($('#domain-fields'));
  const { expose, publish, port, domains, bind } = f.elements;
  for (const name of [
    '#target-names',
    '#domain-fields .domain-editor',
    '#target-zones',
    '#domain-hint',
    '#compose-paths',
  ]) {
    $(name).hidden =
      !!f.direct ||
      !!(
        f.recipe &&
        (name === '#compose-paths' ||
          !f.recipe.port ||
          ['adminer', 'adguard-home'].includes(f.recipe.id))
      );
  }
  $('#no-proxy-note').hidden = !f.direct || !!(f.recipe && !f.recipe.port);
  if (f.recipe) {
    domains.required = f.recipe.domain && !f.direct;
    domains.placeholder = f.recipe.domain ? 'app.example.org' : 'Без домена';
    expose.closest('label').hidden =
      !f.recipe.port ||
      f.recipe.domain ||
      ['wg-easy', 'amneziawg', '3x-ui', 'adminer', 'adguard-home'].includes(f.recipe.id);
    bind.closest('label').hidden = !f.recipe.port || f.recipe.id === 'headscale';
    if (['headscale', 'adguard-home'].includes(f.recipe.id)) port.readOnly = true;
  }
  const publishing = expose.checked;
  const native = f.direct && method === 'systemd';
  publish.readOnly = !!native;
  port.min = method === 'systemd' ? '1024' : '1';
  $('#publication-risk').textContent = f.direct ? directRisk(method) : publicationHint;
  $('#direct-restart').hidden =
    !f.direct ||
    !f.existing ||
    !f.initial ||
    f.initial.publish === (publishing ? Number(publish.value) : 0);
  $('#publish-options').hidden = !publishing;
  publish.disabled = !publishing;
  publish.required = publishing;
  port.required = publishing || (!f.direct && !!domains.value.trim());
  $('#launch-port').hidden =
    !!f.recipe || (!f.direct && f.dataset.mode === 'simple' && !port.required && !port.value);
  const localPort = directPort(Number(port.value), method === 'systemd' ? 0 : Number(bind.value));
  if (publishing && (native || !publish.dataset.manual)) {
    publish.value = native
      ? port.value
      : f.direct
        ? localPort || ''
        : suggestedPort(Number(port.value), method, Number(bind.value));
  }
  if (f.direct) {
    const external = publishing ? Number(publish.value) : 0;
    $('#direct-status').textContent = localPort
      ? external
        ? 'localhost:' + localPort + ' · IP:' + external
        : 'Только localhost:' + localPort
      : 'Без прокси · порт не задан';
  }
  syncProfile(f);
  checkPort(f);
  syncPublicUrl(f);
  const paths = f.elements.paths.value.trim();
  $('#compose-paths summary').textContent = paths ? 'Изменить маршруты' : 'Добавить путь для API';
  const summary = $('#route-summary');
  summary.hidden = !!f.direct || !paths || !!f.dataset.preview;
  if (paths)
    paint(
      summary,
      html`<div>
          <span>/</span><code>${f.elements.service.value}:${f.elements.port.value}</code>
        </div>
        ${paths.split('\n').map((line) => {
          const [prefix, service] = line.trim().split(/\s+/);
          return html`<div><span>${prefix}</span><code>${service || '—'}</code></div>`;
        })}`,
    );
  const target = f.elements.service.value;
  const compact =
    method === 'compose' &&
    target &&
    f.elements.source.dataset.auto &&
    !f.existing &&
    $('#compose-error').hidden;
  if (compact) f.dataset.detected = 'true';
  else delete f.dataset.detected;
  const auto = $('#chosen-file');
  if (compact)
    paint(
      auto,
      html`<div class="grow break">
          <b
            >Docker Compose ·
            ${target}${f.elements.port.value ? ':' + f.elements.port.value : ''}</b
          >
          <small>${f.elements.source.value}</small>
        </div>
        ${button('change-detected', f.dataset.expanded ? 'Свернуть' : 'Изменить')}`,
    );
  const host = proposal(f);
  paint(
    '#domain-hint',
    host &&
      (!f.elements.domains.value.trim() ||
        (f.elements.domains.value === f.elements.domains.dataset.suggestion &&
          f.elements.domains.value !== host))
      ? html`<button type="button" class="suggest" data-action="use-host" data-id="${host}">
          ${icon('plus', 15)}${host}
        </button>`
      : html``,
  );
  launchAccess(f);
}
on('change-detected', (_, b) => {
  const f = b.form;
  if (f.dataset.expanded) delete f.dataset.expanded;
  else f.dataset.expanded = 'true';
  sync(f);
});
on('use-host', (id) => {
  const f = $('#deploy-form');
  f.elements.domains.value = id;
  f.elements.domains.dataset.suggestion = id;
  f.elements.domains.dispatchEvent(new Event('input', { bubbles: true }));
  invalidatePreview(f);
  sync(f);
});
on('detect', async (_, el) => {
  const f = el.form;
  const d = Object.fromEntries(new FormData(f));
  const at = sourceKey(f);
  let r;
  const title = el.innerHTML;
  el.disabled = true;
  el.textContent = 'Проверяем компоненты…';
  try {
    const [target] = selected(f);
    await verifyDraft(f, true);
    if (!f.isConnected || sourceKey(f) !== at || selected(f)[0] !== target) return;
    el.textContent = 'Читаем репозиторий…';
    r = await mutate(
      'detect',
      {
        repo: gitURL(d.repo),
        ...(linked(f).connections?.git
          ? { git_access: linked(f).connections.git, project: d.project.trim() }
          : {}),
        branch: d.branch.trim(),
        directory: d.directory.trim(),
      },
      target,
    );
  } catch (error) {
    if (f.isConnected && sourceKey(f) === at) {
      paint('#detected', html`<div role="status" class="error">${error.message}</div>`);
      f.querySelector('[data-action=git-connect]').focus();
    }
    return;
  } finally {
    el.disabled = false;
    el.innerHTML = title;
  }
  if (!f.isConnected || sourceKey(f) !== at) return;
  suggestions.set(f, r.compose || {});
  reportImages(f, {}, { Dockerfile: r.base_images || [] });
  delete f.dataset.expanded;
  const offers = offerProfiles(f, r);
  const ideas = [];
  for (const path of r.files) {
    if (
      offers &&
      (['package.json', 'requirements.txt', 'pyproject.toml'].includes(path) ||
        path.endsWith('.csproj'))
    )
      continue;
    if (/^(docker-)?compose([.-][\w.+-]+)?\.ya?ml$/.test(path)) ideas.push(['compose', path]);
    else if (path === 'Dockerfile') ideas.push(['docker', path]);
    else ideas.push(['systemd', path]);
  }
  paint(
    '#detected',
    html`${offers}
      <div class="actions">
        ${ideas.length ? ideas.map(([key, path]) => button('choose-detected', methods[key] + ' · ' + path + (path === r.recommended ? ' · Рекомендуем' : ''), { id: key + ':' + path, disabled: f.elements.method.disabled && key !== f.elements.method.value, title: r.compose?.[path]?.issue || path })) : offers ? '' : html`<small>Выберите способ и задайте команды вручную.</small>`}
      </div>`,
  );
  if (
    !offers &&
    r.recommended &&
    !f.elements.method.disabled &&
    !f.elements.source.value.trim() &&
    !f.elements.start.value &&
    !f.elements.build.value
  )
    chooseFile('compose:' + r.recommended, el);
});
on('apply-profile', (id, b) => {
  const f = b.form;
  const item = f.codeChoices?.find((p) => p.id === id);
  if (
    !item ||
    f.dataset.source !== 'git' ||
    (f.elements.method.disabled && f.elements.method.value !== 'systemd')
  )
    throw Error('Определите файлы заново.');
  f.elements.method.value = 'systemd';
  resetLaunch(f);
  useProfile(f, item, item.mode === 'bot' ? 'polling' : item.mode);
  f.dataset.dirty = 'yes';
  sync(f);
  $('#code-profile').scrollIntoView({ block: 'nearest' });
});
on('bot-delivery', (mode, b) => {
  const f = b.form;
  useProfile(f, f.code.item, mode);
  invalidatePreview(f);
  sync(f);
  f.querySelector('[data-action=bot-delivery][aria-pressed=true]')?.focus();
});
on('code-profile-edit', (_, b) => {
  const f = b.form;
  setMode(f, 'pro');
  f.elements.start.focus();
});
on('clear-profile', (_, b) => {
  const f = b.form;
  clearProfile(f);
  invalidatePreview(f);
  setMode(f, 'pro');
  f.elements.start.focus();
});
on('choose-detected', (id, b) => chooseFile(id, b));
function chooseFile(id, b) {
  const [method, file] = id.split(':'),
    f = b.form;
  if (f.elements.method.disabled && f.elements.method.value !== method) return;
  clearProfile(f);
  if (f.elements.method.value !== method) {
    f.elements.method.value = method;
    resetLaunch(f);
  }
  if (method === 'compose') {
    const keep = f.elements.source.value === file;
    f.elements.source.value = file;
    f.elements.source.dataset.auto = 'true';
    setProfile(f, suggestions.get(f)?.[file], keep);
    if (!suggestions.get(f)?.[file]?.issue) delete f.dataset.expanded;
  } else if (method !== 'systemd') f.elements.source.value = file;
  else {
    const options = {
      'package.json': ['npm ci && npm run build --if-present', 'npm start'],
      'Cargo.toml': ['cargo build --release', ''],
      'go.mod': ['go build -o server .', 'exec ./server'],
      'requirements.txt': [
        'python3 -m venv .venv && .venv/bin/pip install -r requirements.txt',
        'exec .venv/bin/python main.py',
      ],
      Makefile: ['make', ''],
    };
    const [build, start] =
      options[file] ||
      (file.endsWith('.csproj') ? ['dotnet publish -c Release -o publish', ''] : ['', '']);
    f.elements.build.value = build;
    f.elements.start.value = start;
    f.elements.source.value = '';
  }
  invalidatePreview(f);
  sync(f);
}
function deploymentLabel(f) {
  const others = f.querySelectorAll('.also-deploy input:checked').length;
  if (others) return 'Проверить серверы · ' + (others + 1);
  if (f.dataset.preview === 'confirmed') return 'Подтвердить запуск';
  if (!f.existing) return 'Развернуть';
  try {
    if (addressesOnly(f, model(f))) return 'Сохранить адреса';
  } catch {
    // An incomplete draft cannot qualify for an address-only update.
  }
  return 'Обновить инстанс';
}
function invalidatePreview(f) {
  $('#map-preview').replaceChildren();
  reviewedPlans.delete(f);
  delete f.dataset.preview;
  delete f.dataset.hash;
  delete f.dataset.revision;
  delete f.dataset.buildReview;
  $('#route-summary').hidden = !f.elements.paths.value.trim();
  const submit = f.querySelector('button[type=submit]');
  if (!f.hasAttribute('aria-busy'))
    (submit.querySelector('[data-deploy-label]') || submit).textContent = deploymentLabel(f);
}
function resetLaunch(form) {
  clearProfile(form);
  const controls = form.elements;
  controls.source.value = '';
  delete controls.source.dataset.auto;
  controls.start.value = '';
  controls.build.value = '';
  delete form.dataset.expanded;
  delete controls.paths.dataset.manual;
  controls.paths.value = '';
  setProfile(form, null);
  if (controls.method.value === 'systemd') controls.bind.value = '';
  invalidatePreview(form);
}
export async function editor(signal) {
  const edit = state.route === 'edit-project',
    fork = state.route === 'fork';
  const [items, book, access, nodes, gateway] = await Promise.all([
    call('projects', {}, signal),
    readCatalog(signal),
    state.node === 'local' ? panel('access', {}, signal) : null,
    edit ? state.nodes : panel('nodes', {}, signal),
    serverProxy(signal),
  ]);
  await resolvePermissions(
    nodes.find((n) => n.id === state.node),
    signal,
  );
  if (!signal.aborted) state.nodes = nodes;
  const free = inventory(book, items, gateway?.routes.filter((r) => r.enabled) || [], access)
    .filter((r) => r.kind === 'free')
    .map((r) => r.host);
  let p = items.find((i) => i.id === state.id);
  if ((edit || fork) && !p) throw Error('Базовый инстанс не найден');
  if (fork) p = items.find((v) => v.project === p.project && v.instance === 'prod') || p;
  const mine =
    !edit && !fork && state.tab === 'mine'
      ? await panel('personal-template', { id: state.id }, signal)
      : null;
  if (mine) p = freshDraft(mine, items);
  const advanced = edit || !!(mine?.recipe.require_start || mine?.recipe.require_build);
  const templateId = mine ? '' : edit || fork ? p?.template : state.id;
  const recipe = templateId
    ? await templateById(templateId, signal, edit && p.template_hash ? p.id : '')
    : null;
  if (recipe?.id === 'adguard-home') {
    recipe.dnsOptions = await call('dns-options', edit ? { id: p.id } : {}, signal).catch(
      (error) => ({ error: error.message }),
    );
  }
  if (recipe && !edit) {
    const defaults = templateDraft(recipe, items);
    p = fork ? { ...defaults, project: p.project, id: p.id } : defaults;
  }
  p = p || {
    method: 'docker',
    instance: 'prod',
    branch: 'main',
    service: '',
    restart: 'on-failure',
    variables: [],
    domains: [],
  };
  const source = card(
    edit
      ? 'Запуск инстанса'
      : mine
        ? 'Независимая установка'
        : recipe
          ? 'Установка из шаблона'
          : 'Источник и запуск',
    html` <div class="col" id="project-source">
      ${edit ? '' : recipe ? html`<div class="spread wrap"><small>Сервер · ${nodes.find((n) => n.id === state.node)?.snapshot?.host?.name || state.node}</small>${button('go', 'Другой шаблон', { id: 'templates' })}</div>` : destinations(nodes, state.node)}
      ${field('project', 'Название проекта', p.project, { required: true, maxLength: 40, readonly: edit || fork, placeholder: 'my-api' })}
      <div ${edit || fork ? '' : 'data-pro'}>
        ${field('instance', 'Имя инстанса', fork ? 'test' : p.instance, { required: true, readonly: edit, maxLength: 40 })}
      </div>
      ${recipe ? templateSetup(recipe, p, edit, gateway?.engine === 'none' && gateway.managed !== false) : ''}
      ${mine ? freshFields(mine) : ''}
      <div class="col field-source" ${recipe || mine ? 'hidden' : ''}>
        <span class="soft">Источник</span>
        ${sourceSelector(p, edit, fork)}
      </div>
      <div data-deploy-tools hidden></div>
      <div data-repo class="col">
        ${field('repo', 'Ссылка на репозиторий Git', p.repo, { placeholder: 'https://github.com/team/app.git' })}
        ${linkFields('git')}
        <div class="col" data-git>
          <div class="grid2" data-pro>
            ${field('branch', 'Ветка, тег или коммит', p.branch || 'main')}${field('directory', 'Каталог проекта', p.directory, { placeholder: 'Корень репозитория' })}
          </div>
          <div id="chosen-file" class="row"></div>
          <div class="actions choose-options">
            ${button('detect', 'Определить по файлам', { symbol: 'branch' })}<small
              id="detect-hint"
            ></small>
          </div>
          <div id="detected" class="choose-options"></div>
          <div id="code-profile"></div>
        </div>
      </div>
      <div class="col choose-options" ${recipe ? 'hidden' : ''}>
        ${select('method', 'Способ запуска', Object.entries(methods), p.method, 'launch-method')}
        ${sourceFields(p)}
      </div>
      ${recipe ? '' : linkFields('registry')}
      <div data-methods="compose" class="col compose-settings">
        <div id="compose-target" class="choose-options" ${recipe ? 'hidden' : ''}>
          ${serviceInput(p.service)}
        </div>
        <small class="choose-options" id="compose-port" hidden></small>
        <div id="compose-error" class="error" hidden></div>
        <div id="compose-domain-slot"></div>
        <div id="compose-vars" class="col" hidden></div>
        <div id="route-summary" class="domainExample" hidden></div>
        <details id="compose-paths">
          <summary>Маршруты по домену</summary>
          ${area('paths', 'Путь, сервис и порт', writePaths(p.paths), '/api api:5000', 3, 'Один путь на строку. Префикс передаётся приложению. Остальные запросы получит основной сервис.')}
        </details>
      </div>
      <div id="other-domain-slot">
        <div id="domain-fields">
          <div id="no-proxy-note" class="row" hidden>
            <b id="direct-status"></b
            >${help(directHint + ' Укажите внутренний порт для приложения. Бот может работать без порта. Порты контейнера ниже 1024 получают на сервере номер 18000 плюс номер порта.', 'Порты без прокси')}
          </div>
          <div class="target-names" id="target-names">${chooseName(free)}</div>
          ${domainEditor('domains', fork ? [] : p.domains, !fork && p.redirect_aliases, false, domainPolicy({ template: recipe?.id }))}
          <div class="target-zones" id="target-zones">${chooseZone(book.zones)}</div>
          <div id="domain-hint"></div>
          <div id="launch-port">
            ${field('port', 'Порт', (fork && p.method === 'systemd' ? '' : p.port) || '', { type: 'number', min: 1, max: 65535, placeholder: 'Не задан', hint: 'В Docker укажите порт, который слушает приложение внутри контейнера. Для systemd укажите порт сервиса и используйте HOST и PORT. Внешние порты из Compose автоматически не открываются.' })}
          </div>
          ${toggle('expose', 'Открыть доступ по IP и порту', edit && !!p.publish)}
          <div class="col" id="publish-options" hidden>
            ${numberField('publish', 'Внешний порт сервера', edit ? p.publish : '', 1024, 65535)}
            <div class="port-status" role="status"></div>
            <div class="row">
              <small class="warn" id="publication-risk"></small
              >${help('На одном IP или имени браузер может отправить cookie панели на другой порт. Для недоверенного приложения используйте отдельное имя или профиль браузера. Для защищённого доступа подключите домен с HTTPS.', 'Риски прямого доступа')}
            </div>
          </div>
          <small id="direct-restart" hidden>Изменение прямого доступа перезапустит инстанс.</small>
          <div ${recipe ? '' : 'data-pro'} data-methods="docker compose">
            ${field('bind', 'Локальный порт сервера', fork ? '' : p.bind || '', { type: 'number', min: 1024, max: 65535, placeholder: 'По умолчанию', hint: 'Этот порт доступен через 127.0.0.1 на сервере. В режиме без прокси он заменяет автоматически выбранный. Если указать тот же порт для прямого доступа по IP, он будет доступен на всех интерфейсах.' })}
          </div>
        </div>
      </div>
      <div data-pro class="col">
        <div data-methods="systemd">${field('build', 'Команда сборки', p.build)}</div>
        <div data-methods="systemd docker">
          ${field('start', 'Команда запуска', p.start, { placeholder: 'По умолчанию' })}
        </div>
        ${field('version', 'Версия', fork && !recipe ? '' : p.version, { readonly: !!recipe, placeholder: 'По коммиту или номеру релиза' })}
      </div>
      <div data-simple id="command-hint"></div>
      <div data-methods="compose">
        ${button('preview', 'Предпросмотр запуска', { symbol: 'net' })}
      </div>
      <div id="map-preview"></div>
    </div>`,
    segmented(
      'Режим настройки',
      'editor-mode',
      [
        ['simple', 'Простой'],
        ['pro', 'Профи'],
      ],
      advanced ? 'pro' : 'simple',
    ),
    'В простом режиме задайте имя и источник. Для сайта укажите порт. По умолчанию прямой доступ по IP закрыт. В «Профи» доступны команды, переменные, локальный порт и лимиты. При переключении заполненные поля сохраняются.',
  );
  const config = card(
    'Ресурсы и запуск',
    html`<div class="grid2">
        ${numberField('cpu', 'CPU, ядер', p.cpu, 0.01, 256, 0.01)}${numberField('memory', 'ОЗУ, МиБ', p.memory, 16, 1048576)}
      </div>
      ${select(
        'restart',
        'Перезапуск',
        [
          ['', recipe ? 'По шаблону' : 'По умолчанию для способа запуска'],
          ['on-failure', 'При ошибке'],
          ['always', 'Всегда'],
          ['no', 'Вручную'],
        ],
        p.restart,
      )}
      ${field('health', 'Путь проверки HTTP', p.health, { placeholder: '/health' })}
      ${rotationFields(p, edit && state.tab === 'logs')}
      ${recipe ? '' : containerPorts(edit ? p.ports : [])} `,
    '',
    'Пустые лимиты отключают дополнительное ограничение. Для Compose лимит применяется к каждому сервису.',
  );
  const variables = card(
    'Переменные окружения',
    variableFields(edit ? p.variables : [], fork, !!recipe),
  );
  return {
    view: html`${edit || fork ? header(p, items, edit ? 'edit-project' : 'fork') : ''}
      <form
        class="editor"
        data-form="deploy"
        id="deploy-form"
        data-mode="${advanced ? 'pro' : 'simple'}"
        data-source="${recipe ? 'template' : p.repo ? 'git' : p.method}"
        data-compose="${p.inline_compose ? 'inline' : 'server'}"
      >
        <div class="col">${source}</div>
        <div data-pro class="col">
          ${recipe && (!edit || !p.variables.length || recipe.id === 'adguard-home') ? '' : variables}${config}
        </div>
        <div class="col deploy-bottom">
          <small data-simple id="advanced-note"></small>
          <div id="save-status" role="status" hidden></div>
          <div
            class="col"
            id="launch-permissions"
            data-launch-permissions
            role="status"
            hidden
          ></div>
          <div class="error" role="alert"></div>
          <div class="actions end">
            ${button('go', 'Отмена', { id: 'projects' })}
            <button class="btn primary" type="submit">
              ${icon('cloud')}
              <span data-deploy-label>${edit ? 'Обновить инстанс' : 'Развернуть'}</span>
            </button>
          </div>
        </div>
      </form>`,
    mount() {
      const f = $('#deploy-form');
      f.checkingPermissions = new Set();
      f.direct = gateway?.engine === 'none' && gateway.managed !== false;
      f.recipe = recipe;
      if (edit) {
        f.originalBinding = p;
        if (!p.config_version) $('#direct-restart').textContent = directLegacyHint;
        else if (instanceState(p) === 'stopped')
          $('#direct-restart').textContent =
            'При изменении только прямого порта инстанс останется остановленным. Новое развёртывание запустит приложение.';
      }
      f.savedYaml = edit && !!p.inline_compose;
      f.elements.method.disabled = edit || !!recipe;
      if (mine) setupPersonal(f, mine);
      f.savedVars = edit ? p.variables : [];
      f.existing = edit;
      if (edit) f.subject = p;
      f.editVersion = edit ? p.config_version : '';
      f.openedRevision = edit ? editRevision(p) : '';
      f.hadPaths = edit && !!p.paths?.length;
      f.hadPorts = edit && !!p.ports?.length;
      syncDestinations(f);
      f.projectId = edit ? p.id : '';
      if (!recipe) attachConnections(f, p, edit);
      if (edit && p.publish) f.elements.publish.dataset.manual = 'true';
      if (edit && p.port) f.elements.port.dataset.manual = 'true';
      f.oninput = (e) => {
        f.dataset.dirty = 'yes';
        f.querySelector('[role=alert]').textContent = '';
        $('#save-status').hidden = true;
        if (e.target.closest('[data-pro]')) {
          $('#advanced-note').textContent =
            'Вы задали параметры в «Профи». Они сохранятся при запуске.';
        }
        const name = e.target.name;
        if (['dnsIP', 'dnsClients'].includes(name) && f.elements.dnsConfirm)
          f.elements.dnsConfirm.checked = false;
        if (!recipe && ['repo', 'branch', 'directory', 'source', 'yaml', 'method'].includes(name))
          reportImages(f);
        if (name === 'destination' || name === 'additional') {
          const id = e.target.value;
          const destination = accessNode(id);
          if (
            (name === 'destination' || e.target.checked) &&
            destination &&
            !Array.isArray(destination.snapshot?.privileges?.enabled) &&
            !f.checkingPermissions.has(id)
          ) {
            f.checkingPermissions.add(id);
            void resolvePermissions(destination, signal).finally(() => {
              f.checkingPermissions.delete(id);
              if (!f.isConnected || signal.aborted || destination !== accessNode(id)) return;
              launchAccess(f);
              syncDestinations(f);
            });
          }
          if (name === 'destination') {
            clearProfile(f);
            f.elements.expose.checked = false;
            delete f.elements.publish.dataset.manual;
            delete f.serverIp;
            suggestions.delete(f);
            $('#detected').replaceChildren();
            $('#target-names').replaceChildren();
            $('#target-zones').replaceChildren();
          }
          syncDestinations(f);
        }
        if (['repo', 'branch', 'directory'].includes(name)) {
          clearProfile(f);
          $('#detected').replaceChildren();
          suggestions.delete(f);
          if (f.elements.source.dataset.auto && !edit) {
            f.elements.source.value = '';
            delete f.elements.source.dataset.auto;
          }
          setProfile(f, null, edit);
        }
        if (name === 'yaml') setProfile(f, null, edit);
        if (name === 'source' && f.elements.method.value === 'compose') {
          delete f.elements.source.dataset.auto;
          setProfile(f, suggestions.get(f)?.[f.elements.source.value.trim()]);
        }
        if (name === 'service') chooseService(f);
        if (['paths', 'port', 'publish', 'compose.PUBLIC_URL'].includes(name))
          e.target.dataset.manual = 'true';
        if (name === 'port') delete e.target.dataset.suggested;
        sync(f);
        invalidatePreview(f);
      };
      f.addEventListener(
        'invalid',
        (e) => {
          if (e.target.closest('[data-pro]')) setMode(f, 'pro');
          if (e.target.closest('[data-rotation]')) e.target.closest('[data-rotation]').open = true;
        },
        true,
      );
      sync(f);
      if (edit) {
        f.initial = model(f);
        if (deploying(p.id)) {
          $('#save-status').hidden = false;
          $('#save-status').textContent =
            'Изменения ещё применяются. Страница обновится после завершения.';
          for (const input of f.querySelectorAll('input,textarea,select,button'))
            input.disabled = true;
        }
      }
      if (edit && state.tab === 'variables') $('#variables')?.focus();
      if (edit && state.tab === 'logs' && p.method !== 'systemd') {
        f.querySelector('[data-rotation]').scrollIntoView({ block: 'center' });
        f.elements.log_size_mib.focus({ preventScroll: true });
      }
    },
  };
}
onChange('destination', async (id, el) => {
  const f = el.form;
  if (!id) return;
  syncDestinations(f);
  const [book, items, access, gateway] = await Promise.all([
    readCatalog(undefined, id),
    call('projects', {}, undefined, id),
    id === 'local' ? panel('access') : null,
    serverProxy(undefined, id),
  ]);
  if (!f.isConnected || id !== f.targetNode) return;
  f.direct = gateway?.engine === 'none' && gateway.managed !== false;
  const free = inventory(book, items, gateway?.routes.filter((r) => r.enabled) || [], access)
    .filter((r) => r.kind === 'free')
    .map((r) => r.host);
  paint('#target-names', html`${chooseName(free)}`);
  paint('#target-zones', html`${chooseZone(book.zones)}`);
  sync(f);
});
function markSelection(f, action, value) {
  for (const b of f.querySelectorAll('[data-action="' + action + '"]')) {
    b.classList.toggle('on', b.dataset.id === value);
    b.setAttribute('aria-pressed', String(b.dataset.id === value));
  }
}
function setMode(f, value) {
  f.dataset.mode = value;
  markSelection(f, 'editor-mode', value);
  sync(f);
}
on('editor-mode', (id, b) => setMode(b.form, id));
on('source-kind', (id, b) => {
  const f = b.form;
  if (id === 'templates') return go('templates');
  if (f.dataset.source === id) return;
  f.dataset.source = id;
  if (id !== 'git') f.elements.method.value = id;
  suggestions.delete(f);
  markSelection(f, 'source-kind', id);
  resetLaunch(f);
  $('#detected').replaceChildren();
  sync(f);
});
on('compose-kind', (id, b) => {
  const f = b.form;
  if (f.dataset.compose === id) return;
  f.dataset.compose = id;
  markSelection(f, 'compose-kind', id);
  setProfile(f, null, f.existing);
  invalidatePreview(f);
  sync(f);
  (id === 'inline' ? f.elements.yaml : f.elements.source).focus();
});
onChange('launch-method', (_, el) => {
  resetLaunch(el.form);
  sync(el.form);
});
async function preview(f) {
  invalidatePreview(f);
  const config = model(f);
  const payload = payloadFor(f, config);
  const [target] = selected(f);
  await verifyDraft(f);
  if (
    !f.isConnected ||
    target !== selected(f)[0] ||
    JSON.stringify(payload) !== JSON.stringify(payloadFor(f, model(f)))
  )
    throw Error('Настройки изменились. Проверьте запуск заново.');
  const [result, safety] = await Promise.all([
    mutate('preview', payload, target),
    readProtection(f.subject, target),
  ]);
  if (f.recipe && result.hash !== f.recipe.hash)
    throw Error('Шаблон изменился. Откройте каталог заново.');
  const telegram = await telegramSetup(config);
  if (
    !f.isConnected ||
    target !== selected(f)[0] ||
    JSON.stringify(payload) !== JSON.stringify(payloadFor(f, model(f)))
  )
    throw Error('Настройки изменились. Проверьте порты заново.');
  if (result.compose && !f.recipe) {
    reportImages(f, result.images, result.base_images);
    f.serverIp = result.server_ip;
    const profile = { ...result.compose };
    const detected = suggestions.get(f)?.[config.source];
    if (detected) {
      profile.defaults = detected.defaults;
      if (detected.primary === profile.primary && detected.paths)
        profile.paths = detected.paths.filter((r) => profile.services[r.service]?.includes(r.port));
    }
    setProfile(f, profile, true);
    sync(f);
  }
  if (result.choose_service)
    throw Error('Укажите основной сервис из файла Compose и проверьте настройки.');
  if (result.missing?.length) {
    const missing = result.missing[0];
    if (f.savedVars.includes(missing)) {
      setMode(f, 'pro');
      $('#variables').focus();
      throw Error(
        'Нужна переменная ' + missing + '. Отмените удаление или задайте новое значение.',
      );
    }
    f.elements.namedItem('compose.' + missing)?.focus();
    throw Error('Заполните обязательные переменные · ' + result.missing.join(', '));
  }
  const resolved = model(f);
  const revision = resolved.repo && !f.recipe ? result.revision : '';
  if (resolved.repo && !f.recipe && !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(revision || ''))
    throw Error('Сервер не подтвердил коммит Git. Обновите агент и проверьте репозиторий заново.');
  paint(
    '#map-preview',
    html`<div class="domainExample">
      <b>${f.recipe ? f.recipe.name + ' · ' + f.recipe.version : 'Изменения при деплое'}</b>
      ${revision ? html`<div data-reviewed-commit><span>Коммит Git</span>${reference(revision)}</div>` : ''}
      ${result.services?.length ? html`<small>Сервисы · ${result.services.join(', ')}</small>` : ''}
      ${launchImpact(result, f.subject, safety)}
      ${!result.launch_plan && (f.existing || result.build_review || resolved.log_rotation || Object.keys(result.deployment_review || {}).some((key) => key.startsWith('Логи Compose'))) && result.deployment_review ? html`<section class="col"><b>${f.existing ? 'Сравнение с текущим релизом' : 'Сборка и запуск'}</b>${facts(Object.entries(result.deployment_review))}</section>` : ''}
      ${f.existing && resolved.log_rotation && JSON.stringify(f.initial?.log_rotation) !== JSON.stringify(resolved.log_rotation) ? html`<small class="warn">После подтверждения приложение перезапустится. Старые логи контейнеров могут стать недоступны.</small>` : ''}
      ${telegram}
      ${usesYaml(f) ? html`<small>${serverTitle(target)} · После запуска проверенный файл Compose сохранится для обновлений.</small>` : ''}
      ${connectionPreview(resolved)} ${dnsReview(resolved.dns)}
      ${result.changes.length ? result.changes.map((c) => html`<div><span>${c.service}</span><code>${c.isolated_name ? 'Уникальное имя' : 'Снять публикацию ' + JSON.stringify(c.removed_ports)}</code></div>`) : !f.recipe && resolved.method === 'compose' ? html`<small>Исходный файл не публикует порты.</small>` : ''}
      ${resolved.ports?.map((p) => html`<div><span>Напрямую</span><code>${bindingLabel(p)}</code></div>`)}
      ${resolved.ports?.some((p) => p.public) ? html`<small class="warn">Доступ на всех IPv4 без прокси. Проверьте ограничения у провайдера и в Docker.</small>` : ''}
      <div>
        <span>${result.service || resolved.source}${resolved.port ? ':' + resolved.port : ''}</span
        ><b
          >${resolved.direct_public ? 'IP сервера:' + resolved.publish : result.bind ? '127.0.0.1:' + result.bind : 'Внутренняя сеть Docker'}</b
        >
      </div>
      ${[
        ...resolved.domains,
        ...(resolved.publish && !resolved.direct_public ? ['IP:' + resolved.publish] : []),
      ].map(
        (host) =>
          html`<div><span>${host}/</span><code>${resolved.service}:${resolved.port}</code></div>
            ${resolved.paths?.map((r) => html`<div><span>${host}${r.prefix}</span><code>${r.service}:${r.port}</code></div>`)}`,
      )}
    </div>`,
  );
  $('#route-summary').hidden = true;
  if (f.existing) requirePlan(result, f.subject.id);
  if (blocked(result)) {
    $('#map-preview').scrollIntoView({ block: 'nearest' });
    throw Error('Запуск заблокирован. Исправьте условия и пересчитайте план. Черновик сохранён.');
  }
  if (result.launch_guard) reviewedPlans.set(f, result.launch_guard);
  f.dataset.preview = 'confirmed';
  if (result.hash) f.dataset.hash = result.hash;
  if (result.build_review) f.dataset.buildReview = result.build_review;
  else delete f.dataset.buildReview;
  if (revision) f.dataset.revision = revision;
  return (
    !!revision ||
    !!f.personal ||
    !!result.build_review ||
    !!resolved.log_rotation ||
    Object.keys(result.deployment_review || {}).some((key) => key.startsWith('Логи Compose')) ||
    (f.existing && !!result.deployment_review) ||
    usesYaml(f) ||
    !!f.recipe ||
    result.changes.length > 0 ||
    resolved.domains.length > 0 ||
    resolved.publish > 0 ||
    !!resolved.ports?.length
  );
}
on('preview', (_, b) => preview(b.form));
onForm('deploy', async (data, f) => {
  const node = state.node;
  const submit = f.querySelector('button[type=submit]');
  f.setAttribute('aria-busy', 'true');
  submit.disabled = true;
  submit.textContent = 'Разворачиваем…';
  const note = $('#save-status');
  note.hidden = false;
  note.textContent = 'Проверяем настройки…';
  try {
    checkDelivery(f);
    const draft = model(f);
    const denied = launchAccess(f, draft);
    if (denied) throw Error(explanation(denied));
    checkDomains(draft, draft.domains, true);
    checkDns(f, draft);
    const targets = selected(f);
    const current = () =>
      f.isConnected &&
      node === state.node &&
      JSON.stringify(targets) === JSON.stringify(selected(f));
    await validatePort(f);
    if (!current()) return;
    if (f.existing) {
      const latest = (await call('projects', {}, undefined, node)).find(
        (p) => p.id === f.projectId,
      );
      if (!current()) return;
      if (!latest || editRevision(latest) !== f.openedRevision) {
        invalidatePreview(f);
        throw Error(
          'Настройки инстанса изменились. Черновик остался на этой странице. Сверьте домены и порты в актуальных настройках перед повторным запуском.',
        );
      }
      if (f.direct && addressesOnly(f, draft)) {
        await verifyDirectBinding(latest, instanceState(f.originalBinding), node);
        if (!current()) return;
      }
    }
    if (JSON.stringify(draft) !== JSON.stringify(model(f)))
      throw Error('Настройки изменились. Проверьте запуск заново.');
    if (addressesOnly(f, draft)) {
      checkDomains(f.initial, draft.domains);
      note.textContent = 'Сохраняем адреса без пересборки приложения…';
      submit.textContent = 'Сохраняем…';
      const changes = {
        id: f.projectId,
        ...expectedBinding(f.originalBinding, f.direct),
      };
      if (draft.redirect_aliases !== f.initial.redirect_aliases)
        changes.redirect_aliases = draft.redirect_aliases;
      if (draft.publish !== f.initial.publish) {
        changes.publish = draft.publish;
        if (draft.direct_public) changes.direct_public = true;
      }
      if (JSON.stringify(draft.domains) !== JSON.stringify(f.initial.domains))
        changes.domains = draft.domains;
      if (changes.domains) {
        const removed = f.initial.domains.filter((d) => !draft.domains.includes(d));
        if (removed.length) await changeCatalog('add', removed);
        if (!f.isConnected || node !== state.node) return;
        changes.previous_domains = f.initial.domains;
      }
      const result = await submitTask('bind-domains', changes, {
        id: f.projectId,
        method: draft.method,
      });
      if (f.isConnected && node === state.node) {
        toast(
          result.publish && !result.runtime.running
            ? 'Порт откроется при запуске инстанса'
            : 'Адреса сохранены без пересборки',
        );
        go('project', f.projectId);
      }
      return;
    }
    note.textContent = 'Проверяем компоненты выбранных серверов…';
    await verifyDraft(f);
    if (!current()) return;
    if (JSON.stringify(draft) !== JSON.stringify(model(f)))
      throw Error('Настройки изменились. Проверьте запуск заново.');
    if (!f.existing && draft.method === 'systemd' && !draft.repo && targets.length === 1) {
      note.textContent = 'Проверяем файл на ' + serverTitle(targets[0]) + '…';
      await mutate('preview', payloadFor(f, draft), targets[0]);
      if (!current() || JSON.stringify(draft) !== JSON.stringify(model(f)))
        throw Error('Настройки изменились. Проверьте путь ещё раз.');
    }
    if (
      (f.existing ||
        draft.method === 'compose' ||
        draft.ports?.length ||
        draft.log_rotation ||
        draft.repo) &&
      f.dataset.preview !== 'confirmed'
    ) {
      note.textContent = 'Проверяем настройки. Запуск ещё не начался.';
      submit.textContent = 'Проверяем…';
      if ((await preview(f)) && targets.length === 1) {
        note.textContent =
          'Проверьте изменения и нажмите «Подтвердить запуск». Настройки ещё не сохранены.';
        toast('Предпросмотр готов. Подтвердите запуск.');
        $('#map-preview').scrollIntoView({ block: 'nearest' });
        return;
      }
      if (!f.isConnected || node !== state.node) return;
      submit.textContent = 'Разворачиваем…';
    }
    if (!current()) return;
    if (targets.length > 1) {
      const config = model(f);
      const automaticUrl = f.elements.namedItem('compose.PUBLIC_URL');
      if (!config.domains.length && automaticUrl?.value && !automaticUrl.dataset.manual)
        throw Error('Для нескольких серверов укажите общий домен или задайте PUBLIC_URL вручную.');
      note.textContent = 'Проверяем все выбранные серверы…';
      await reviewPlacement({ mode: 'deploy', targets, config }, f);
      note.hidden = true;
      return;
    }
    note.textContent = 'Разворачиваем инстанс. Можно перейти в другой раздел.';
    const config = model(f);
    f.submittedAccess = true;
    const r = await submitDeployment(
      {
        ...payloadFor(f, config),
        preview: f.dataset.hash,
        launch_guard: reviewedPlans.get(f),
        ...(f.dataset.buildReview ? { reviewed_builds: f.dataset.buildReview } : {}),
        ...(f.dataset.revision
          ? f.existing
            ? { reviewed_revision: f.dataset.revision }
            : { placement_revision: f.dataset.revision, manual_create: true }
          : {}),
      },
      config,
      targets[0],
    );
    if (current()) {
      if (targets[0] === node) go('project', r.id);
      else
        window.dispatchEvent(
          new CustomEvent('task-open', {
            detail: { node: targets[0], route: 'project', id: r.id },
          }),
        );
    }
  } catch (error) {
    if (reviewedPlans.has(f) && f.isConnected) {
      invalidatePreview(f);
      f.submittedAccess = false;
      note.hidden = false;
      note.textContent = 'Черновик сохранён. Перед повтором сверьте состояние и пересчитайте план.';
    } else note.hidden = true;
    throw error;
  } finally {
    if (f.isConnected) {
      submit.disabled = false;
      syncDestinations(f);
      submit.textContent = deploymentLabel(f);
      f.removeAttribute('aria-busy');
      launchAccess(f);
    }
  }
});
