import {
  $,
  html,
  field,
  area,
  select,
  form,
  button,
  on,
  onForm,
  dialog,
  close,
  toast,
  stamp,
  heading,
  card,
} from './components.js';
import { state, signedIn, call, mutate, requestId, go } from './client.js';
import { nodeName } from './targets.js';

const screens = new WeakMap();
const checkedAccess = new WeakMap();
const owner = () => !state.member || state.access?.role === 'owner';
const selected = () => state.nodes.find((n) => n.id === state.node);
const here = () => nodeName(selected());
const visible = () => state.accessVersion >= 8 && owner();
const id64 = (v) => typeof v === 'string' && /^[a-f0-9]{64}$/.test(v);
const enabled = (n) => n?.snapshot?.privileges?.enabled ?? checkedAccess.get(n);
const olderAgent = (n) => !n.local && /^v?0\.(?:\d|1[0-8])\./.test(n.version || '');
function unavailable() {
  const n = selected();
  if (!n?.online) return 'Нет связи с сервером. Проверьте подключение и повторите сверку.';
  if (n.broker === false)
    return 'Исполнитель команд на этом сервере отключён. Для сверки подключите локальный исполнитель.';
  if (n.control === false)
    return 'Сервер подключён в режиме наблюдения. Для привязки нужно отдельное разрешение на управление.';
  if (!enabled(n)?.includes('compose-link')) {
    if (olderAgent(n))
      return 'Обновите агент до версии 0.19 или новее. Текущая версия не поддерживает сверку Compose.';
    return !Array.isArray(enabled(n))
      ? 'Не удалось получить разрешения. Обновите список или проверьте доступность исполнителя.'
      : 'Локальный администратор может разрешить сверку на этом узле командой sudo arivo settings --enable compose-link.';
  }
  return '';
}
export async function composeLinks(signal, node = state.node) {
  if (!visible() || node !== state.node) return [];
  const n = selected();
  // At startup a metrics snapshot may precede the broker's permissions.
  // Read only this owner's selected server, never infer a grant from its version.
  if (
    n?.online &&
    n.control !== false &&
    (n.local ? n.broker === true : n.broker !== false) &&
    n.version &&
    !olderAgent(n) &&
    !Array.isArray(n.snapshot?.privileges?.enabled)
  ) {
    const rights = await call('server-permissions', {}, signal, node).catch(() => null);
    if (n !== selected() || signal?.aborted || !visible()) return null;
    if (Array.isArray(rights?.enabled)) checkedAccess.set(n, rights.enabled);
    else checkedAccess.delete(n);
  }
  if (unavailable()) return [];
  const result = await call('compose-links', {}, signal, node).catch(() => null);
  return Array.isArray(result?.links) ? result.links : null;
}
export function composeEntry(group, inventory) {
  if (!visible() || !group || group.instances.size) return '';
  const row = inventory.composeLinks?.find((item) => item.project === group.name);
  const reason =
    unavailable() ||
    (inventory.composeLinks == null
      ? 'Не удалось проверить существующие связи. Обновите список.'
      : inventory.unreachable ||
          inventory.limited ||
          !inventory.sources?.docker?.complete ||
          group.items.some((v) => v.stale)
        ? 'Сначала обновите полный список контейнеров.'
        : '');
  if (row)
    return html`<div class="actions">
      ${button('compose-card', 'Открыть связанный проект', { id: row.project, symbol: 'projects' })}
    </div>`;
  return html`<div class="col tight">
    <div>
      ${button('compose-inspect', 'Взять под управление', { id: group.items[0].id, disabled: !!reason, symbol: 'projects' })}
    </div>
    ${reason ? html`<small class="break">${here()} · ${reason}</small>` : html`<small>Сначала сверим исходники. Контейнеры продолжат работу.</small>`}
  </div>`;
}
export function linkedCards(links) {
  if (!links)
    return html`<p class="gold">
      Не удалось загрузить связанные проекты. Обновите страницу для сверки.
    </p>`;
  return links.map(
    (v) =>
      html`<section class="card pad col tight" data-linked-project>
        <div class="spread wrap">
          <h3 class="break">${v.project}</h3>
          ${button('compose-card', 'Открыть проект', { id: v.project, symbol: 'projects', title: 'Открыть связанный проект ' + v.project })}
        </div>
        <span>Связан, запуск внешний</span>
        <small
          >Контейнеров при сверке · ${v.ids.length} ·
          ${stamp(v.created)}${v.draft ? ' · Есть черновик' : ''}</small
        >
      </section>`,
  );
}
on('compose-card', (project) => {
  close();
  go('compose-link', project);
});
on('compose-groups', () => go('services', 'docker', 'groups'));

function live(screen) {
  return (
    screen &&
    screens.get(screen.root) === screen &&
    screen.root.isConnected &&
    screen.root.closest('dialog[open]') &&
    state.node === screen.node &&
    visible() &&
    signedIn()
  );
}
function screenFor(element) {
  const screen = screens.get(element.closest('[data-compose-screen]'));
  if (!live(screen)) throw Error('Сервер или проект изменился. Откройте карточку заново.');
  return screen;
}
function show(title, screen, body) {
  dialog(
    title,
    html`<div class="col break compose-review" data-compose-screen>
      <b>${screen.project} · ${here()}</b>${body}
    </div>`,
  );
  screen.root = $('dialog [data-compose-screen]');
  screens.set(screen.root, screen);
}
const split = (s) =>
  s
    .split(/[,\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
function fields(v) {
  const s = v.input || {};
  return form(
    'compose-source',
    html`
      <small
        >Проверим метки всех участников, файлы и окружение в разрешённой папке. Содержимое останется
        на сервере.</small
      >
      <details ${v.input ? 'open' : ''}>
        <summary>Уточнить источник</summary>
        <div class="col">
          <small
            >Для этого проекта доступна папка /srv/arivo/sources/${v.project} или назначенный
            локально каталог. Можно выбрать другую папку внутри него.</small
          >
          ${field('directory', 'Папка на сервере', s.directory || '', { placeholder: 'Из меток Compose' })}
          ${area('files', 'Файлы Compose по порядку', s.files || '', 'compose.yaml\ncompose.override.yaml', 2)}
          ${area('environment', 'Файлы подстановки по порядку', s.environment || '', 'По одному имени в строке', 2)}
          <small
            >Укажите имена без содержимого. При явном выборе укажите весь комплект. Без заданного
            окружения проверим .env. Отдельные env_file возьмём из YAML.</small
          >
          ${field('profiles', 'Активные профили', s.profiles || '', { placeholder: 'Через запятую' })}
          ${field('replicas', 'Реплики из --scale', s.replicas || '', { placeholder: 'api=2, worker=3' })}
          ${field('commit', 'Коммит локального Git', s.commit || '', { placeholder: 'Полный идентификатор HEAD' })}
          <small
            >Для Git нужен точный коммит уже доступной на узле копии. Внешние файлы и образы не
            скачиваются.</small
          >
        </div>
      </details>
      <div class="actions">${button('close', 'Оставить под наблюдением')}</div>
    `,
    'Сверить файлы',
  );
}
export function startLink(group) {
  if (
    !visible() ||
    unavailable() ||
    !group ||
    group.instances.size ||
    group.items.some((v) => v.stale)
  )
    throw Error(unavailable() || 'Обновите список Compose.');
  const selection = {
    project: group.name,
    engine: group.items[0].docker.engine,
    ids: group.items.map((v) => v.docker.id).sort(),
  };
  if (!id64(selection.engine) || !selection.ids.length || !selection.ids.every(id64))
    throw Error('Нет проверенных идентификаторов Docker.');
  const s = { project: group.name, selection, node: state.node };
  show('Внешний Compose', s, fields(s));
}
function sourceInput(d) {
  const replicas = {};
  for (const entry of split(d.replicas)) {
    const m = /^([A-Za-z0-9][A-Za-z0-9_.-]*)=([1-9]\d?)$/.exec(entry);
    if (!m || Number(m[2]) > 64 || Object.hasOwn(replicas, m[1]))
      throw Error('Укажите реплики в формате api=2, worker=3.');
    replicas[m[1]] = Number(m[2]);
  }
  return {
    directory: d.directory.trim(),
    files: split(d.files),
    environment: split(d.environment),
    profiles: split(d.profiles),
    commit: d.commit.trim(),
    replicas,
  };
}

const problems = {
  directory:
    'Папка не разрешена для этого проекта. Укажите каталог внутри разрешённого корня или попросите администратора назначить его на сервере.',
  input: 'Файл Compose отсутствует или недоступен. Сверьте права, тип и расположение файла.',
  source:
    'Нужен источник. Укажите доступную папку и полный комплект файлов. Проверьте права чтения и отсутствие ссылок.',
  ambiguous:
    'Найдено несколько вариантов или нет основного файла. Перечислите файлы в порядке запуска.',
  origins: 'Метки указывают разные источники. Сверьте участников на сервере.',
  'context-file': 'Нет доступа к файлу подстановки. Проверьте расположение и права чтения.',
  environment:
    'Окружение не совпадает. Сверьте порядок файлов, env_file сервиса и переменные оболочки при запуске.',
  'service-file': 'Проверьте env_file сервиса. Файл должен находиться в разрешённом каталоге.',
  profiles: 'Уточните список активных профилей Compose.',
  git: 'Проверьте точную ревизию, наличие локальных объектов и совпадение YAML с коммитом.',
  format:
    'Формат, версия или источник требуют ручной проверки. Внешние include, сборка и неподдержанные параметры закрывают привязку.',
  engine: 'Изменился Docker Engine. Заново откройте нужный сервер.',
  inventory: 'Не удалось получить состояние Docker. Обновите список.',
  members: 'Изменились состав или ID контейнеров. Загрузите список заново.',
  owner: 'Не подтверждена принадлежность. Проверьте метки, владельца и состояние всех участников.',
  replicas: 'Проверьте число реплик. Если при запуске использовали --scale, укажите его отдельно.',
  service: 'Этот сервис отсутствует в выбранном составе. Проверьте профили и порядок файлов.',
  volumes:
    'Подключено другое хранилище. Новый том может оказаться пустым. Сверьте физические имена и пути до переноса.',
  data: 'Не удалось сопоставить том или каталог хоста. Проверьте путь, права и принадлежность.',
  network: 'Сети различаются или их принадлежность неизвестна. Сверьте сети проекта.',
  ports: 'Порты отличаются. Уточните адреса и пробросы.',
  command: 'Изменились условия запуска. Сверьте команду и точку входа на сервере.',
  image: 'Образ не совпадает или недоступен локально. Проверьте версию на сервере.',
  settings: 'Параметры контейнера не совпадают. Сверьте настройки запуска.',
  variable:
    'Переменная или источник подстановки неизвестны. Восстановите окружение запуска на сервере.',
  drift: 'Состав, данные или исходники изменились с момента привязки. Прежний план недействителен.',
};
const values = {
  unknown: 'Не подтверждено',
  running: 'Используется',
  changed: 'Изменено',
  set: 'Задано',
  present: 'Есть',
  missing: 'Нет',
};
const phase = {
  running: 'Работает',
  exited: 'Завершён',
  created: 'Создан',
  paused: 'Приостановлен',
};
function memberInfo(m) {
  return html`<details class="box break">
    <summary>${m.service} · ${m.name} · ${phase[m.state] || 'Проверить состояние'}</summary>
    <div class="col tight">
      <small>ID контейнера</small><code class="break">${m.id}</code>
      <small>Образ · ${m.image}</small><code class="break">${m.image_id}</code>
      <small>Команда · ${m.command || 'Из образа'} · аргументы скрыты</small>
      <small>Точка входа · ${m.entrypoint || 'Из образа'}</small>
      <small>Порты · ${m.ports.join(', ') || 'Нет публикации'}</small>
      <small>Сети · ${m.networks.join(', ') || 'Нет'}</small>
      <small>Данные · ${m.mounts.join(', ') || 'Нет подключений'}</small>
    </div>
  </details>`;
}
function sourceInfo(src) {
  return html`<div class="col tight break">
    <small>Папка · ${src.directory || 'Не подтверждена'}</small>
    ${src.files?.map((p, i) => html`<span>Compose ${i + 1} · ${p}</span>`)}
    ${src.environment?.map((p, i) => html`<span>Окружение ${i + 1} · ${p}</span>`)}
    ${src.profiles?.length ? html`<small>Профили · ${src.profiles.join(', ')}</small>` : ''}
    ${src.commit ? html`<small>Git · ${src.commit}</small>` : ''}
  </div>`;
}
function reportBody(r) {
  return html`<div class="col">
    ${r.issues.map(
      (i) =>
        html`<div class="box col tight">
          <b class="gold"
            >${i.service ? i.service + ' · ' : ''}${problems[i.field] || 'Сверьте состояние на сервере.'}</b
          >
          ${
            i.current !== 'unknown'
              ? html`<div class="launch-pair">
                  <div><small>Работает сейчас</small> ${values[i.current] || i.current || '—'}</div>
                  <div>
                    <small>Указано в файле</small> ${values[i.proposed] || i.proposed || '—'}
                  </div>
                </div>`
              : ''
          }
        </div>`,
    )}
    ${sourceInfo(r.source)}
    ${Object.entries(r.service_files || {}).map(([k, arr]) => html`<small>${k} · env_file · ${arr.join(' → ')}</small>`)}
    ${Object.entries(r.variables || {}).map(([k, arr]) => (arr.length ? html`<small>${k} · переменные · ${arr.join(', ')} · значения скрыты</small>` : ''))}
    ${r.members.map(memberInfo)}
  </div>`;
}

function sameIds(a, b) {
  return (
    Array.isArray(a) &&
    Array.isArray(b) &&
    a.length === b.length &&
    [...a].sort().every((id, i) => id64(id) && id === [...b].sort()[i])
  );
}
async function inspect(s, plan = false) {
  if (unavailable()) throw Error(unavailable());
  s.plan = plan;
  const payload = s.link
    ? { project: s.project, version: s.link.version }
    : { project: s.project, selection: s.selection };
  show(
    'Сверка Compose',
    s,
    html`<p role="status">Проверяем файлы, контейнеры, сети и подключённые данные…</p>
      ${button('close', 'Отмена')}`,
  );
  const marker = s.root;
  let reply;
  try {
    reply = await call(plan ? 'compose-plan' : 'compose-review', payload, undefined, s.node);
  } catch {
    if (live(s) && marker === s.root)
      show(
        'Не удалось сверить проект',
        s,
        html`<p role="alert">
            ${unavailable() || 'Проверьте связь, версию агента и разрешение compose-link. Контейнеры не изменены.'}
          </p>
          <div class="actions">
            ${button('compose-again', 'Повторить сверку')}${button('close', 'Закрыть')}
          </div>`,
      );
    return;
  }
  if (!live(s) || marker !== s.root) return;
  const r = reply.review;
  const target = s.link || s.selection;
  if (
    !r ||
    !Array.isArray(r.members) ||
    !Array.isArray(r.issues) ||
    reply.project !== s.project ||
    reply.engine !== target.engine ||
    (s.link && (!reply.linked || reply.version !== s.link.version)) ||
    (reply.ready &&
      (!r.members.length ||
        !sameIds(
          target.ids,
          r.members.map((m) => m.id),
        )))
  ) {
    show(
      'Сверка устарела',
      s,
      html`<p>Обновите список проектов и проверьте состав ещё раз.</p>
        ${button('close', 'Закрыть')}`,
    );
    return;
  }
  const reason = unavailable();
  if (reason) {
    show(
      'Сверка недоступна',
      s,
      html`<p role="alert">${reason}</p>
        ${button('close', 'Закрыть')}`,
    );
    return;
  }
  const ok = reply.ready === true && !r.issues.length && id64(reply.token);
  s.receipt = ok ? reply.token : '';
  s.report = r;
  const caption =
    'Сервисов · ' +
    new Set(r.members.map((m) => m.service)).size +
    ' · контейнеров · ' +
    r.members.length;
  s.summary = [
    here(),
    s.project,
    ok ? 'Состав совпадает' : 'Нужна сверка',
    caption,
    ...r.issues.map((i) => problems[i.field] || 'Требуется проверка на сервере.'),
  ].join('\n');
  if (plan) {
    const proposal = reply.plan;
    const valid = ok && proposal?.current && proposal.draft && proposal.affected?.length;
    show(
      'План первой правки',
      s,
      html`
        <strong class="${valid ? 'gold' : 'bad'}"
          >${valid ? 'Предпросмотр · запуск внешний' : 'План недействителен. Сверьте проект заново.'}</strong
        >
        ${
          valid
            ? html`<div class="box col tight">
                <b>${proposal.draft.service}</b>
                ${draftLines(proposal.draft)}
                <small>Затронутые контейнеры</small>
                ${proposal.affected.map((id) => html`<code class="break">${id}</code>`)}
              </div>`
            : ''
        }
        <p>
          Замена контейнеров может вызвать простой. Записи в слое контейнера могут исчезнуть.
          Состояние этого слоя и проверенная копия внешних данных не подтверждены.
        </p>
        <small
          >Согласуйте окно работ, проверьте восстановление томов и каталогов. Миграция данных
          требует отдельного плана. Откат образа не вернёт прежнюю базу.</small
        >
        <small
          >Применение закрыто. Запуск остаётся у владельца исходника. Сверьте данные, состояние
          служб и фактические подключения после внешнего изменения.</small
        >
        <div>${button('close', 'Отменить применение')}</div>
        ${reportBody(r)}
      `,
    );
    return;
  }
  const missing = r.issues.some((i) =>
    [
      'input',
      'context-file',
      'source',
      'directory',
      'variable',
      'git',
      'service-file',
      'ambiguous',
    ].includes(i.field),
  );
  show(
    ok
      ? reply.linked
        ? 'Связь подтверждена'
        : 'Можно связать'
      : missing
        ? 'Нужен источник'
        : r.issues.some((i) => i.current !== 'unknown')
          ? 'Есть расхождения'
          : 'Нужна сверка',
    s,
    html`
      <b role="status" class="${ok ? 'good' : 'gold'}"
        >${ok ? caption : 'Мешают привязке · ' + r.issues.length}</b
      >
      ${ok ? html`<p>Состав, образы, команды, окружение, тома и сети совпадают. Доступные ранее действия сохранятся. Новых прав и автодеплоя не будет.</p>` : ''}
      ${reply.linked && !s.link ? button('compose-card', 'Открыть связанный проект', { id: s.project }) : ''}
      ${
        !s.link && !reply.linked
          ? html`<div class="actions">
              ${button('compose-choose', 'Уточнить источник')}${button('close', 'Оставить под наблюдением')}
            </div>`
          : ''
      }
      <div>${button('compose-copy', 'Скопировать безопасную сводку')}</div>
      ${reportBody(r)}
      ${
        ok && !reply.linked
          ? html`<div class="box col">
              <b>${s.project} на ${here()} · ${caption}</b>
              <p>
                Изменится только запись в Arivo. Контейнеры и файлы останутся на месте.
                Остановленные службы не запустятся.
              </p>
              <div>${button('compose-accept', 'Связать без перезапуска', { kind: 'primary' })}</div>
            </div>`
          : ''
      }
      ${ok && s.link ? draftForm(s) : ''} ${s.link ? button('close', 'Вернуться к проекту') : ''}
    `,
  );
}

onForm('compose-source', async (d, f) => {
  const s = screenFor(f);
  s.input = d;
  s.selection.source = sourceInput(d);
  return inspect(s);
});
on('compose-choose', (_, b) => {
  const s = screenFor(b);
  const source = s.report?.source;
  s.input ??= {};
  if (source?.files?.length) {
    if (!s.input.directory) s.input.directory = source.directory;
    if (!s.input.files) s.input.files = source.files.join('\n');
    if (!s.input.environment) s.input.environment = source.environment.join('\n');
  }
  s.receipt = '';
  show('Уточнить источник', s, fields(s));
});
on('compose-again', (_, b) => {
  const s = screenFor(b);
  return inspect(s, s.plan);
});
on('compose-copy', async (_, b) => {
  const s = screenFor(b);
  if (!navigator.clipboard) throw Error('Для копирования откройте защищённое соединение.');
  await navigator.clipboard.writeText(s.summary);
  toast('Сводка скопирована без значений переменных');
});

function draftLines(d) {
  return html`${d.image ? html`<small>Новый образ · ${d.image}</small>` : ''}
  ${d.replicas ? html`<small>Реплик после применения · ${d.replicas}</small>` : ''}`;
}
function draftForm(s) {
  const d = s.link.draft || {};
  return form(
    'compose-draft',
    html`
      <strong>Черновик первой правки</strong>
      <small
        >Укажите новый образ или число реплик. Arivo сохранит черновик отдельно от файлов и
        Git.</small
      >
      ${select(
        'service',
        'Сервис',
        [...new Set(s.report.members.map((m) => m.service))].map((k) => [k, k]),
        d.service,
      )}
      ${field('image', 'Образ без учётных данных', d.image || '', { placeholder: 'registry.example.org/app:2', maxLength: 240 })}
      ${field('replicas', 'Число реплик', d.replicas || '', { type: 'number', min: 1, max: 64 })}
    `,
    'Сохранить черновик',
  );
}
async function change(s, action, data) {
  if (!live(s) || s.busy || (action !== 'unlink' && !s.receipt)) return;
  if (unavailable()) throw Error(unavailable());
  s.busy = true;
  const node = s.node,
    project = s.project;
  const operation = requestId();
  let passed = false;
  try {
    const reply = await mutate('compose-' + action, { project, ...data }, node, {
      requestId: operation,
    });
    passed =
      reply?.project === project && reply.linked === (action !== 'unlink') && !!reply.version;
  } catch {
    // Never submit again after a lost response. Reconcile only the selected
    // project and generation using the read-only list of recorded links.
  }
  if (!live(s)) return;
  if (!passed) {
    const list = await composeLinks(undefined, node);
    if (!live(s)) return;
    const current = list?.find((v) => v.project === project);
    const target = s.link || s.selection;
    passed =
      !unavailable() &&
      Array.isArray(list) &&
      (action === 'unlink'
        ? !current
        : current?.operation === operation &&
          current?.engine === target.engine &&
          sameIds(current.ids, target.ids) &&
          (action === 'link' ||
            (current.version !== s.link.version &&
              current.draft?.service === data.draft.service &&
              current.draft.image === data.draft.image &&
              current.draft.replicas === data.draft.replicas)));
  }
  if (!passed) {
    show(
      'Сверьте состояние',
      s,
      html`<p role="alert">
          Изменение не подтверждено. Проверьте права, состав и запись в проектах. Запрос не
          повторялся.
        </p>
        <div class="actions">
          ${button('compose-list', 'К проектам')}${button('close', 'Закрыть')}
        </div>`,
    );
    return;
  }
  close();
  toast(
    action === 'link'
      ? 'Проект связан без перезапуска'
      : action === 'draft'
        ? 'Черновик сохранён без применения'
        : 'Удалена только связь. Проект продолжает работать.',
  );
  if (action === 'unlink') go('projects');
  else go('compose-link', project);
}
on('compose-accept', (_, b) => {
  const s = screenFor(b);
  return change(s, 'link', { selection: s.selection, token: s.receipt, confirm: true });
});
onForm('compose-draft', (d, f) => {
  const s = screenFor(f);
  const draft = {
    service: d.service,
    image: d.image.trim(),
    replicas: d.replicas ? Number(d.replicas) : null,
  };
  if (!draft.image && !draft.replicas) throw Error('Укажите образ или число реплик.');
  return change(s, 'draft', { version: s.link.version, token: s.receipt, draft });
});
on('compose-detach', (_, b) => {
  const s = screenFor(b);
  return change(s, 'unlink', { version: s.link.version, confirm: true });
});
on('compose-list', () => {
  close();
  go('projects');
});

export async function composeCard(signal) {
  const node = state.node,
    project = state.id;
  const links = await composeLinks(signal, node);
  const link = links?.find((v) => v.project === project);
  if (!link)
    return {
      view: html`<div class="card pad col">
        <p>
          ${unavailable() || (!links ? 'Связи недоступны. Проверьте соединение и права.' : 'Проект не связан на выбранном сервере.')}
        </p>
        <div class="actions">
          ${button('retry', 'Проверить заново')}${button('compose-list', 'К проектам')}
        </div>
      </div>`,
    };
  const source = await call('services', {}, signal, node).catch(() => null);
  if (signal.aborted || node !== state.node) return;
  const members = (source?.items || []).filter(
    (v) => v.stack === project && v.docker?.engine === link.engine && !v.managed_by,
  );
  const matches =
    source?.sources?.docker?.complete &&
    !members.some((v) => v.stale) &&
    sameIds(
      link.ids,
      members.map((m) => m.docker.id),
    );
  const open = () => ({ node, link, project });
  return {
    view: html`<div class="col" data-linked-card>
      ${heading(project, button('compose-list', 'К проектам'))}
      <section class="card pad col">
        <b class="break">${here()} · Связан, запуск внешний</b>
        <small
          >Связь создана ${stamp(link.created)} · Автодеплой Arivo выключен. Изменения на сервере
          или в Git требуют новой сверки.</small
        >
        ${!matches ? html`<p class="gold">Текущий состав не подтверждён. Получите новую сверку перед правкой.</p>` : ''}
        ${sourceInfo(link.source)}
        <div class="actions">
          ${button('compose-recheck', 'Сверить и подготовить черновик', { kind: 'primary' })}
          ${button('compose-groups', 'К сервисам')}${button('compose-unlink', 'Отвязать', { kind: 'danger' })}
        </div>
      </section>
      ${
        link.draft
          ? card(
              'Черновик · ' + link.draft.service,
              html`<div class="col break">
                ${draftLines(link.draft)}
                <small>Исходные файлы и рабочий запуск не изменялись.</small>
                <div>${button('compose-first-plan', 'Проверить план первой правки')}</div>
              </div>`,
            )
          : ''
      }
      ${card(
        'Контейнеры · ' + link.ids.length,
        html`<div class="col">
          ${link.ids.map((id) => {
            const row = members.find((v) => v.docker.id === id);
            return html`<div class="box col tight break">
              <b>${row ? row.docker.service + ' · ' + row.name : 'Нет подтверждения'}</b
              ><code class="break">${id}</code>
              ${row && !row.stale ? html`<div>${button('compose-service', 'Состояние и доступные действия', { id })}</div>` : ''}
            </div>`;
          })}
        </div>`,
      )}
    </div>`,
    mount() {
      const el = $('[data-linked-card]');
      screens.set(el, { open, members, node });
    },
  };
}
function fromCard(b) {
  const v = screens.get(b.closest('[data-linked-card]'));
  if (!b.isConnected || !v || v.node !== state.node || !signedIn() || !visible())
    throw Error('Обновите карточку.');
  return v;
}
on('compose-service', (id, b) => {
  const item = fromCard(b).members.find((m) => m.docker.id === id);
  if (item) go('workload', item.id, id);
});
on('compose-recheck', (_, b) => inspect(fromCard(b).open()));
on('compose-first-plan', (_, b) => inspect(fromCard(b).open(), true));
on('compose-unlink', (_, b) => {
  const s = fromCard(b).open();
  show(
    'Отвязать проект',
    s,
    html`<p>
        Arivo удалит связь и её черновик. Контейнеры, файлы, данные, сеть, независимые настройки и
        права останутся как есть.
      </p>
      <div class="actions">
        ${button('close', 'Отмена')}${button('compose-detach', 'Отвязать без остановки', { kind: 'danger' })}
      </div>`,
  );
});
