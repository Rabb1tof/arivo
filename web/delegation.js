import {
  clientButton,
  showClientSecret,
  expireApproval,
  watchClientIssue,
} from './client-access.js';
import { updateDestination, reviewContext, placementHead } from './legacy.js';
import { phrase, setLabel, eventCaption } from './language.js';
import { instanceState } from './instance-state.js';
import { shortReference as abbreviate, reference } from './components.js';
import { profileButton } from './ssh-identity.js';
import { configureAlerts, watchSummary } from './ssh-alerts.js';
import { projectJournal } from './logs.js';
import { reviewDependencyBranch } from './dependency-branch.js';
import { detailChart, draw } from './charts.js';
import {
  $,
  html,
  paint,
  select,
  field,
  form,
  toggle,
  card,
  dialog,
  close,
  on,
  onChange,
  onForm,
  button,
  primary,
  icon,
  iconButton,
  stamp,
  shownStamp,
  facts,
  confirmAction,
  toast,
  empty,
  bytes,
} from './components.js';
import { state, panel, call, mutate, refresh, go, clearSession, signedIn } from './client.js';
import { stopMessage } from './infrastructure.js';
import { nodeName } from './targets.js';
import { confirmation, writeWarning } from './packages.js';

import {
  roles,
  zones,
  rights,
  modes,
  title,
  effective,
  groupRows,
  reviewTeam,
  checkAccess,
} from './team.js';
import { allowed, assignments, matches } from './member-access.js';
import { workflowAreas } from './workflow-access.js';
export const isRestricted = () => !!state.member && state.access?.role !== 'owner';
export const roleLabel = () =>
  state.access?.groups?.length && state.access.role !== 'groups'
    ? phrase('account.personal_groups')
    : roles[state.access?.role] || roles.owner;

export function teamEntry() {
  if (!state.accessVersion || isRestricted()) return '';
  return card(
    'Команда Arivo',
    html`<div class="col">
      <small
        >Приглашайте участников и назначайте доступ к панели лично или через группы. Системные
        пользователи Linux и SSH находятся в разделе «Серверы».</small
      >
      <div class="actions">
        ${button('members', 'Пользователи и группы Arivo', { symbol: 'people' })}${!state.member ? button('manage-api', 'Ключи API и MCP', { symbol: 'lock' }) : ''}
      </div>
    </div>`,
  );
}

export function automationEntry() {
  if (!state.accessVersion || state.member) return '';
  return html`<div class="card pad spread wrap">
    <div>
      <h2>API и MCP</h2>
      <small>Ключи для автоматизации и подключения AI-клиентов</small>
    </div>
    ${button('manage-api', 'Настроить доступ', { symbol: 'lock' })}
  </div>`;
}

const contexts = new WeakMap();
const context = () => contexts.get($('#delegation'));
// A later login can have the same account name and server. Invalidate
// pending grants synchronously with the session, before any status fetch.
let grantSession = 0;
window.addEventListener('session-ended', () => grantSession++);
function grantWindow(source) {
  const session = grantSession,
    owner = state.owner,
    member = state.member;
  return () =>
    signedIn() &&
    grantSession === session &&
    owner === state.owner &&
    member === state.member &&
    source?.isConnected &&
    !!source.closest('#modal[open]');
}
const labelFor = (row) =>
  row.role
    ? (row.pending
        ? row.invite_until > Date.now() / 1000
          ? 'Ожидает входа · '
          : 'Нужен код входа · '
        : '') + roles[row.role]
    : row.expired
      ? 'Срок истёк'
      : row.expires
        ? 'До ' + stamp(row.expires)
        : 'Без ограничения срока';

async function directory(type) {
  const api = type === 'api-keys';
  const session = grantSession,
    identity = state.owner,
    current = state.node;
  const [result, definitions] = await Promise.all([
    panel(type, { action: 'list' }),
    api ? null : panel('operations'),
  ]);
  if (!signedIn() || session !== grantSession || state.owner !== identity || current !== state.node)
    return;
  const list = api ? result.keys : result.members;
  const groups = result.groups || [];
  const rows = list.map(
    (row, i) =>
      html`<article class="grant-row">
        <div class="spread wrap">
          <b class="break">${row.name}</b><small>${labelFor(row)}</small>
        </div>
        <small class="break"
          >${row.role === 'owner' ? 'Управление установкой' : row.policy.targets.map((t) => [title(t.node), t.project, t.instance].filter(Boolean).join(' / ')).join(', ')}</small
        >
        ${api ? html`<small>${row.diagnostic ? 'Диагностика · ' : ''}Версия ${row.version} · ${row.policy.zones.map((z) => zones[z] || z).join(' · ')}</small>` : effective(row, groups)}
        ${
          state.member === row.id || (!api && state.member && row.role === 'owner')
            ? ''
            : html`<div class="actions">
                ${button('grant-edit', 'Изменить', { id: i })}
                ${api ? button('grant-rotate', 'Заменить ключ', { id: i }) : row.pending ? button('grant-rotate', row.invite_until ? 'Новый код' : 'Выдать код', { id: i }) : ''}
                ${button('grant-revoke', api ? 'Отозвать ключ' : 'Удалить участника', { id: i, kind: 'danger' })}
              </div>`
        }
      </article>`,
  );
  dialog(
    api ? 'API и MCP' : 'Пользователи и группы Arivo',
    html`<div id="delegation" class="col">
      ${
        api
          ? html` <div class="grant-row">
              <b>Подключение клиента</b>
              <small
                >Для MCP передайте адрес и ключ в настройках клиента. Используйте HTTPS или
                локальное подключение. Не вставляйте ключ в переписку.</small
              >
              <code class="break">${location.origin}/api/v1/mcp</code>
              <details>
                <summary>Прямой доступ к API</summary>
                <p>Передавайте ключ в заголовке <code>Authorization: Bearer &lt;ключ&gt;</code>.</p>
                <code class="break">GET /api/v1/openapi.json</code><br />
                <code class="break">GET /api/v1/control/capabilities</code>
                <p>
                  Для изменения передайте уникальный UUID в <code>request_id</code>. Повторяйте
                  запрос с тем же номером только для получения результата.
                </p>
              </details>
            </div>`
          : html`<div class="grant-row">
              <b>${result.owner}</b><small>Владелец установки · защищён от удаления</small>
            </div>`
      }
      <div class="actions">
        ${api && result.diagnostic_available ? button('grant-diagnostic', 'Диагностика', { symbol: 'monitor' }) : ''}
        ${primary('grant-new', api ? 'Создать ключ' : 'Пригласить пользователя', 'plus')}
        ${api ? '' : button('grant-draft', 'Создать без приглашения')}
        ${api ? '' : button('group-add', 'Создать группу', { symbol: 'plus' })}
      </div>
      ${
        api
          ? rows.length
            ? rows
            : html`<small>Ключей пока нет.</small>`
          : html`<div class="team-directory">
              <section class="col">
                <h3>Участники · ${rows.length}</h3>
                ${rows.length ? rows : html`<small>Чтобы дать коллеге доступ в Arivo, пригласите его или создайте запись без приглашения.</small>`}
              </section>
              <section class="col">${groupRows(groups, list)}</section>
            </div>`
      }
    </div>`,
  );
  contexts.set($('#delegation'), {
    list,
    groups,
    type,
    api,
    ops: (definitions || result).operations,
    components: (definitions || result).components || [],
    defaultExpires: result.default_expires || Math.floor(Date.now() / 1000) + 90 * 86400,
    unlimitedWrites: result.unlimited_writes === true,
  });
}
on('members', () => directory('team'));
on('manage-api', () => directory('api-keys'));
const choices = (key, items, selected) =>
  html`<div class="grant-choices">
    ${items.map(
      ([id, label]) =>
        html`<label>
          <input
            type="checkbox"
            name="${key}"
            value="${id}"
            ${selected.includes(id) ? 'checked' : ''}
          /><span class="break">${label}</span>
        </label>`,
    )}
  </div>`;

function ruleRow(ops, rule = {}) {
  return html`<div class="grant-row" data-rule>
    ${select(
      'rule_node',
      'Сервер',
      state.nodes.map((n) => [n.id, nodeName(n)]),
      rule.node || state.node,
    )}
    ${select(
      'rule_operation',
      'Действие',
      ops.map((o) => [o.scope + '.' + o.name, (zones[o.zone] || o.zone) + ' · ' + o.title]),
      rule.operation,
    )}
    ${field('rule_target', 'Только инстанс, если нужно', rule.resource, { placeholder: 'shop:prod' })}
    <div class="spread wrap">
      ${select('rule_mode', 'Разрешение', Object.entries(modes), rule.mode || 'deny')}
      ${button('drop-rule', 'Убрать')}
    </div>
    <small data-client-read hidden
      >Для списка и плана клиентов доступно только чтение с разрешением или запрет. Старое правило с
      подтверждением закрывает доступ до пересмотра.</small
    >
  </div>`;
}

function localExpiry(seconds) {
  const date = new Date(seconds * 1000);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}
function editGrant(ctx, row) {
  const { api, ops, groups, group, draft } = ctx;
  const diagnostic = api && (ctx.diagnostic || row?.diagnostic);
  const p = row?.policy?.targets?.length
    ? row.policy
    : diagnostic
      ? { zones: ['applications', 'servers', 'diagnostics'], rights: ['read'], mode: 'deny' }
      : {};
  const selected = p.targets?.length ? p.targets : [{ node: state.node }];
  const mixed =
    !api &&
    selected.some((t) => t.project !== selected[0].project || t.instance !== selected[0].instance);
  const known = [...new Set(ops.map((o) => o.zone))].map((k) => [k, zones[k] || k]);
  const allNodes = state.nodes.map((n) => [
    n.id,
    nodeName(n) + (!n.control ? ' · наблюдение' : ''),
  ]);

  dialog(
    group
      ? row
        ? 'Изменить группу'
        : 'Создать группу'
      : row
        ? 'Изменить доступ'
        : api
          ? 'Создать ключ API'
          : draft
            ? 'Создать участника'
            : 'Пригласить пользователя',
    form(
      'access-policy',
      html`
        ${
          diagnostic
            ? html`<div class="col tight" data-diagnostic>
                <b>Диагностика · только чтение</b>
                <div class="col tight break" data-diagnostic-scope></div>
                <small
                  >Без изменения настроек и чтения секретов. Несколько проектов можно перечислить
                  через запятую.</small
                >
              </div>`
            : ''
        }
        ${field('name', api ? 'Название ключа' : group ? 'Название группы' : 'Логин', row?.name, { required: true, maxLength: 64, placeholder: api ? 'Помощник по инфраструктуре' : group ? 'Разработка' : 'alex' })}
        ${draft ? html`<small>Участник появится в списке. Войти он сможет только после получения кода от вас. Пароль задаст сам.</small>` : ''}
        ${!api && !group ? html`<small>Латинские буквы и цифры. Также подходят точка, дефис и подчёркивание внутри логина.</small>` : ''}
        ${
          api
            ? ''
            : select(
                'role',
                group ? 'Права группы' : 'Личная роль',
                Object.entries(roles).filter(([id]) =>
                  id === 'owner'
                    ? !group && !state.member
                    : id !== 'groups' || (!group && (groups.length || row?.role === 'groups')),
                ),
                row?.role || 'viewer',
                'grant-role',
              )
        }
        ${
          !api && !group && groups.length
            ? html`<fieldset data-membership>
                <legend>Группы · по желанию</legend>
                ${choices(
                  'groups',
                  groups.map((g) => [g.id, g.name]),
                  row?.groups || [],
                )}
                <small
                  >Права групп добавляются к личным назначениям. Чтобы оставить только групповые
                  права, выберите роль «Только через группы».</small
                >
                <div data-inherited aria-live="polite"></div>
              </fieldset>`
            : ''
        }
        ${mixed ? html`<small>У этого назначения разные цели на серверах. Они сохранятся при изменении имени или групп.</small>` : ''}
        <div class="col" data-scoped>
          <fieldset>
            <legend>Где разрешён доступ</legend>
            ${choices(
              'nodes',
              allNodes,
              selected.map((t) => t.node),
            )}
            <small
              >${diagnostic ? 'Укажите проект и при необходимости инстанс. Область одинакова на выбранных серверах.' : 'Выбранные серверы. Для ограничения до проекта или инстанса заполните поля ниже.'}</small
            >
            <div class="grid2">
              ${field('project', 'Проект', diagnostic ? [...new Set(selected.map((t) => t.project))].join(', ') : selected[0]?.project, { placeholder: diagnostic ? 'shop' : 'Все проекты', required: diagnostic })}
              ${field('instance', 'Инстанс', selected[0]?.instance, { placeholder: 'Все инстансы' })}
            </div>
          </fieldset>
          ${
            diagnostic
              ? html`<div class="col tight" data-diagnostic>
                  ${toggle('diagnostic_logs', 'Разрешить чтение журналов выбранных служб', p.operations?.includes('node.service-log-read'))}
                  <small
                    >Содержимое логов может быть конфиденциальным. Выгрузка и общий журнал сервера
                    останутся закрыты.</small
                  >
                  <div>${button('diagnostic-advanced', 'Подробные настройки прав')}</div>
                </div>`
              : ''
          }
          <div class="col" data-advanced ${diagnostic ? 'hidden' : ''}>
            <fieldset>
              <legend>Зоны доступа</legend>
              <div class="actions">
                ${button('grant-zones', 'Выбрать все зоны')}${button('grant-none', 'Очистить')}
              </div>
              ${choices('zones', known, p.zones || ['applications'])}
            </fieldset>
            ${
              ctx.components.length
                ? html`<fieldset data-package-grant hidden>
                    <legend>Разрешённые пакеты ОС</legend>
                    <small
                      >Без выбора установка пакетов запрещена. Ключ сможет запросить установку
                      только выбранных компонентов и необходимых зависимостей. Изменения
                      подтверждает владелец.</small
                    >
                    <div class="actions">
                      ${button('grant-packages', 'Выбрать все пакеты')}${button('grant-no-packages', 'Очистить')}
                    </div>
                    ${choices(
                      'packages',
                      ctx.components.map((name) => [name, name]),
                      p.packages || [],
                    )}
                  </fieldset>`
                : ''
            }
            <fieldset data-writes>
              <legend>Что можно делать</legend>
              ${choices('rights', Object.entries(rights), p.rights || ['read'])}
              ${select('mode', 'Как применять изменения', Object.entries(modes), p.mode || 'ask')}
              ${button('grant-full', 'Полный доступ', { symbol: 'lock' })}
              <small
                >Только для выбранных целей. Обязательные подтверждения и ограничения агентов
                сохраняются.</small
              >
            </fieldset>
            <small data-viewer
              >Наблюдатель только читает данные. Доступ к логам задаётся зоной «Журналы».</small
            >
            <details data-limits ${p.rules?.length || p.templates?.length ? 'open' : ''}>
              <summary>Ограничения отдельных действий</summary>
              ${field('template_ids', 'Разрешённые шаблоны через запятую', p.templates?.join(', '), { placeholder: 'uptime-kuma, n8n' })}
              <small
                >Если список заполнен, будут доступны только эти шаблоны. Правила ниже действуют в
                пределах выбранных зон и этого назначения.</small
              >
              <div data-rules>${p.rules?.map((r) => ruleRow(ops, r))}</div>
              ${button('add-rule', 'Добавить правило', { symbol: 'plus' })}
            </details>
          </div>
          ${
            api
              ? html`
                  ${field('expires', 'Ключ действует до', row?.expires === 0 ? '' : localExpiry(row?.expires || ctx.defaultExpires), { type: 'datetime-local' })}
                  <small data-expiry></small>
                  ${row ? html`<div data-new-operations hidden></div>` : ''}
                  ${toggle('full_spec', 'Передать полную спецификацию через MCP и API', p.full_spec)}
                  <small
                    >Клиент сможет прочитать описание всех функций. Права на операции выдаются
                    отдельно.</small
                  >
                `
              : ''
          }
          ${diagnostic ? html`<div data-diagnostic>${button('diagnostic-examples', 'Посмотреть примеры доступа')}</div>` : ''}
          <div class="grant-review" role="status" data-review></div>
        </div>
        ${
          api
            ? ''
            : html`<div data-ownership hidden>
                ${toggle('confirm_owner', 'Дать управление всеми серверами, пользователями и настройками', false)}
                <small
                  >Основная учётная запись и выпуск ключей API останутся у владельца
                  установки.</small
                >
              </div>`
        }
      `,
      row
        ? api
          ? 'Сохранить права'
          : 'Проверить изменения'
        : group
          ? 'Создать группу'
          : draft
            ? 'Создать участника'
            : api
              ? 'Создать ключ'
              : 'Получить приглашение',
    ),
  );
  const f = $('[data-form=access-policy]');
  contexts.set(f, { ...ctx, row, mixed, diagnostic, initial: policyFields(f) });
  f.oninput = () => summarize(f);
  summarize(f);
  if (api && row) contexts.get(f).original = new FormData(f);
  f.elements.name.focus();
}
const policyFields = (f) =>
  JSON.stringify([...new FormData(f)].filter(([k]) => !['name', 'groups'].includes(k)));
function summarize(f) {
  const data = new FormData(f);
  const role = data.get('role');
  const viewer = role === 'viewer';
  const ctx = contexts.get(f);
  if (ctx.diagnostic) {
    if (ctx.review === policyFields(f)) return;
    ctx.review = null;
    f.elements.expires.required = true;
    const servers = data
      .getAll('nodes')
      .map((id) => title(id))
      .join(', ');
    const project = String(data.get('project')).trim();
    const instance = String(data.get('instance')).trim();
    const until = f.elements.expires.value.replace('T', ' ');
    paint(
      f.querySelector('[data-diagnostic-scope]'),
      html`
        <span
          >${servers || 'Выберите сервер'} ·
          ${project || 'Укажите проект'}${instance ? ' / ' + instance : ''}</span
        >
        <span
          >${until ? 'До ' + until : 'Укажите срок'} ·
          ${data.has('diagnostic_logs') ? 'Запрошено чтение журналов' : 'Без журналов'}</span
        >
        <small>Состояние, графики и диагностика выбранных служб</small>
      `,
    );
    f.querySelector('[data-expiry]').textContent =
      'Укажите срок действия ключа. После его окончания запросы будут отклонены.';
    f.querySelector('[data-review]').textContent =
      'Проверьте примеры для выбранной области до выдачи ключа. Команды на серверах не выполняются.';
    f.querySelector('[type=submit]').disabled = true;
    return;
  }
  f.querySelector('[data-scoped]').hidden = role === 'owner' || role === 'groups' || ctx.mixed;
  const membership = f.querySelector('[data-membership]');
  if (membership) {
    membership.hidden = role === 'owner';
    const ids = data.getAll('groups');
    paint(
      membership.querySelector('[data-inherited]'),
      html`${ids.length ? effective({ groups: ids, role: 'groups' }, ctx.groups, true) : role === 'groups' ? 'Без групп нет доступа к серверам.' : ''}`,
    );
  }
  const ownership = f.querySelector('[data-ownership]');
  if (ownership) ownership.hidden = role !== 'owner';
  f.querySelector('[data-writes]').hidden = viewer;
  f.querySelector('[data-viewer]').hidden = !viewer;
  for (const select of f.querySelectorAll('[name=rule_operation]')) {
    const box = select.closest('[data-rule]');
    const read = ['node.client-list', 'node.client-plan'].includes(select.value);
    const mode = box.querySelector('[name=rule_mode]');
    const approval = mode.querySelector('option[value=ask]');
    if (read && mode.value === 'ask') mode.value = 'deny';
    approval.hidden = approval.disabled = read;
    box.querySelector('[data-client-read]').hidden = !read;
    if (select.dataset.role === role) continue;
    select.dataset.role = role || '';
    for (const [i, option] of Array.from(select.options).entries()) {
      option.hidden = option.disabled = viewer && ctx.ops[i].right !== 'read';
    }
    select.closest('[data-rule]').hidden = !!select.selectedOptions[0]?.disabled;
  }
  const zonesChosen = data.getAll('zones');
  const actions = viewer ? ['read'] : data.getAll('rights');
  if (ctx.api) {
    if (ctx.row) {
      // Old keys keep their issued set. Endpoints added to existing zones
      // require a separate, named opt-in.
      const previous = ctx.row.policy;
      const offered = ctx.ops.filter(
        (op) =>
          previous.zones.includes(op.zone) &&
          previous.rights.includes(op.right) &&
          zonesChosen.includes(op.zone) &&
          actions.includes(op.right) &&
          !previous.operations?.includes(op.scope + '.' + op.name),
      );
      const ids = offered.map((op) => op.scope + '.' + op.name);
      if (JSON.stringify(ctx.additional) !== JSON.stringify(ids)) {
        ctx.additional = ids;
        const box = f.querySelector('[data-new-operations]');
        box.hidden = !ids.length;
        paint(
          box,
          ids.length
            ? html`<div class="grant-review">
                <b>Новые действия в выбранных зонах</b>
                <ul>
                  ${offered.map((op) => html`<li class="break">${op.title}</li>`)}
                </ul>
                ${toggle('add_operations', 'Добавить эти действия ключу', false)}
                <small>Без этой отметки ключ сохранит прежний набор действий в этих зонах.</small>
              </div>`
            : html``,
        );
      }
    }
    const expires = f.elements.expires;
    const required = actions.some((r) => r !== 'read') && !ctx.unlimitedWrites;
    if (required && !expires.required && !expires.value)
      expires.value = localExpiry(ctx.defaultExpires);
    expires.required = required;
    f.querySelector('[data-expiry]').textContent = required
      ? 'Для записи нужен срок действия. По умолчанию 90 дней. Бессрочную запись разрешает только администратор на сервере панели.'
      : 'По умолчанию 90 дней. Чтобы выдать ключ без срока, очистите дату.';
  }
  const grants = f.querySelector('[data-package-grant]');
  if (grants) grants.hidden = viewer || !zonesChosen.includes('package-install');
  paint(
    f.querySelector('[data-review]'),
    html`<b>Итог</b>
      <span
        >${data.getAll('nodes').map(title).join(', ') || 'Сервер не выбран'} ·
        ${data.get('project') || 'Все проекты'} ${data.get('instance')}</span
      >
      <span>Зон · ${zonesChosen.length} из ${f.querySelectorAll('[name=zones]').length}</span>
      <span
        >${actions.map((k) => rights[k]).join(', ') || 'Нет разрешений'}${actions.some((v) => v !== 'read') ? ' · ' + modes[data.get('mode')] : ''}</span
      > `,
  );
}
on('team-check', (id) => checkAccess(context().list.find((row) => row.id === id)));
on('grant-new', () => editGrant(context()));
on('grant-diagnostic', () => editGrant({ ...context(), diagnostic: true }));
function diagnosticScope(f) {
  const values = new FormData(f);
  const ctx = contexts.get(f);
  const project = String(values.get('project')).trim();
  const instance = String(values.get('instance')).trim();
  const projects = [...new Set(project.split(',').map((p) => p.trim()))];
  const nodes = values.getAll('nodes');
  if (!nodes.length || projects.some((name) => !name))
    throw Error('Выберите сервер и укажите проект.');
  const original = ctx.original;
  const unchanged =
    original &&
    ['nodes', 'project', 'instance'].every(
      (k) => JSON.stringify(original.getAll(k)) === JSON.stringify(values.getAll(k)),
    );
  const targets = unchanged
    ? ctx.row.policy.targets
    : nodes.flatMap((node) => projects.map((project) => ({ node, project, instance })));
  return { targets, logs: values.has('diagnostic_logs'), full_spec: values.has('full_spec') };
}
on('diagnostic-advanced', (_, b) => {
  const f = b.form,
    ctx = contexts.get(f);
  for (const zone of f.querySelectorAll('[name=zones]'))
    if (zone.value === 'logs') zone.checked = f.elements.diagnostic_logs.checked;
  ctx.diagnostic = false;
  ctx.advanced = true;
  for (const el of f.querySelectorAll('[data-diagnostic]')) el.hidden = true;
  f.querySelector('[data-advanced]').hidden = false;
  f.querySelector('[type=submit]').disabled = false;
  f.elements.project.required = false;
  summarize(f);
  f.querySelector('[data-review]').insertAdjacentText(
    'beforeend',
    'Подробный режим выдаёт все выбранные операции. Сверьте права перед сохранением.',
  );
});
on('diagnostic-examples', async (_, b) => {
  const f = b.form,
    ctx = contexts.get(f);
  if (!f.elements.expires.reportValidity()) return;
  const diagnostic = diagnosticScope(f);
  const signature = policyFields(f),
    visible = grantWindow(f);
  const result = await panel('api-keys', {
    action: 'preview-diagnostic',
    diagnostic,
    expires: Math.floor(new Date(f.elements.expires.value).getTime() / 1000),
  });
  if (!visible() || !ctx.diagnostic || signature !== policyFields(f)) return;
  const rows = result.items;
  const ready =
    rows.length === diagnostic.targets.length &&
    rows.every(
      (r) => r.status && r.metrics && r.diagnosis && !r.restart && (!diagnostic.logs || r.logs),
    );
  paint(
    f.querySelector('[data-review]'),
    html` ${rows.map(
        (r) =>
          html`<div class="col tight break">
            <b
              >${[title(r.target.node), r.target.project, r.target.instance].filter(Boolean).join(' / ')}</b
            >
            <span
              >${r.status && r.metrics && r.diagnosis ? 'Доступны состояние, диагностика и графики служб.' : 'Нет подтверждённой связи с узлом.'}</span
            >
            <small
              >${r.logs ? 'Доступно чтение журналов этих служб.' : diagnostic.logs ? 'Узел не подтвердил разрешение на чтение журналов.' : 'Журналы выключены.'}</small
            >
          </div>`,
      )}
      <small
        >Секреты, перезапуск, выгрузка логов и доступ вне выбранной области запрещены. Срок до
        ${stamp(result.expires)}.</small
      >`,
  );
  ctx.review = ready ? signature : null;
  f.querySelector('[type=submit]').disabled = !ready;
});
on('grant-draft', () => editGrant({ ...context(), draft: true }));
on('group-add', () => editGrant({ ...context(), group: true }));
on('group-change', (id) => editGrant({ ...context(), group: true }, context().groups[id]));
on('group-delete', (id, b) =>
  reviewTeam(context(), { action: 'group-delete', id: context().groups[id].id }, b, directory),
);
on('grant-edit', (id) => editGrant(context(), context().list[id]));
on('grant-zones', (_, b) => {
  for (const el of b.form.querySelectorAll('[name=zones]')) el.checked = true;
  summarize(b.form);
});
on('grant-none', (_, b) => {
  for (const el of b.form.querySelectorAll('[name=zones]')) el.checked = false;
  summarize(b.form);
});
for (const action of ['grant-packages', 'grant-no-packages']) {
  on(action, (_, b) => {
    for (const el of b.form.querySelectorAll('[name=packages]'))
      el.checked = action === 'grant-packages';
    summarize(b.form);
  });
}
on('grant-full', (_, b) => {
  const f = b.form;
  for (const el of f.querySelectorAll('[name=zones],[name=rights],[name=packages]'))
    el.checked = true;
  f.elements.mode.value = 'allow';
  summarize(f);
});
on('add-rule', (_, b) => {
  const { ops } = contexts.get(b.form);
  const form = new FormData(b.form);
  const zones = form.getAll('zones');
  const allowed = form.get('role') === 'viewer' ? ['read'] : form.getAll('rights');
  const op = ops.find((o) => zones.includes(o.zone) && allowed.includes(o.right));
  if (!op) throw Error('Сначала выберите зону доступа и разрешённые действия.');
  const box = document.createElement('div');
  paint(box, ruleRow(ops, { operation: op.scope + '.' + op.name, node: form.get('nodes') }));
  b.form.querySelector('[data-rules]').append(box.firstElementChild);
  summarize(b.form);
});
on('drop-rule', (_, b) => b.closest('[data-rule]').remove());

function secretResult(type, result, visible) {
  if (!visible()) return;
  const api = type === 'api-keys';
  dialog(
    api ? 'Ключ создан' : 'Приглашение готово',
    html`<div class="col">
      <p>
        ${api ? 'Скопируйте ключ сейчас. Повторно он не показывается. Сохраните его в защищённых настройках клиента.' : 'Передайте участнику адрес панели, логин и одноразовый код по защищённому каналу. Срок действия — 24 часа.'}
      </p>
      ${
        api
          ? html`<small
              >${result.key?.expires ? 'Действует до ' + stamp(result.key.expires) : 'Без ограничения срока'}</small
            >`
          : facts([
              ['Адрес панели', location.origin],
              ['Логин', result.member.name],
            ])
      }
      <label class="field"
        ><span>${api ? 'Ключ API' : 'Код приглашения'}</span
        ><textarea rows="3" readonly id="new-access" spellcheck="false">
${api ? result.token : result.code}</textarea>
      </label>
      <div class="actions">
        ${button('copy-access', api ? 'Скопировать ключ' : 'Скопировать')}${api ? button('copy-api-example', 'Скопировать пример подключения без ключа') : ''}${primary('close', 'Готово')}
      </div>
    </div>`,
  );
  $('#new-access').select();
}
on('copy-api-example', async () => {
  if (!navigator.clipboard) throw Error('Копирование в этом браузере недоступно.');
  await navigator.clipboard.writeText(
    location.origin + '/api/v1/mcp\nAuthorization: Bearer <ключ>',
  );
  toast('Пример скопирован без ключа');
});
on('copy-access', async () => {
  const text = $('#new-access');
  text.select();
  if (!navigator.clipboard) throw Error('Скопируйте выделенное значение.');
  await navigator.clipboard.writeText(text.value);
  toast('Скопировано');
});
onForm('access-policy', async (d, f) => {
  const ctx = contexts.get(f);
  const { row, api, type, group, draft } = ctx;
  const values = new FormData(f);
  const project = d.project.trim(),
    instance = d.instance.trim();
  if (instance && !project && d.role !== 'owner') throw Error('Для инстанса укажите проект.');
  const policy = {
    targets: values.getAll('nodes').map((node) => ({ node, project, instance })),
    zones: values.getAll('zones'),
    rights: values.getAll('rights'),
    mode: d.mode,
    full_spec: !!d.full_spec,
    ...(state.accessVersion >= 4
      ? {
          packages: values.getAll('zones').includes('package-install')
            ? values.getAll('packages')
            : [],
        }
      : {}),
    templates: (d.template_ids || '')
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean),
    rules: [...f.querySelectorAll('[data-rule]:not([hidden])')].map((box) => {
      const val = (k) => box.querySelector('[name=rule_' + k + ']').value.trim();
      return {
        node: val('node'),
        operation: val('operation'),
        resource: val('target'),
        mode: val('mode'),
      };
    }),
  };
  const body = {
    action: group
      ? row
        ? 'group-edit'
        : 'group-create'
      : row
        ? 'edit'
        : api || draft
          ? 'create'
          : 'invite',
    id: row?.id,
    name: d.name.trim(),
    role: d.role,
    confirm_owner: !!d.confirm_owner,
    policy,
    expires: d.expires ? Math.floor(new Date(d.expires).getTime() / 1000) : 0,
  };
  if (!api && !group) {
    body.groups = d.role === 'owner' ? [] : values.getAll('groups');
    body.group_versions = Object.fromEntries(ctx.groups.map((g) => [g.id, g.version]));
  }
  if (row && api) {
    body.version = row.version;
    const changed = (key) =>
      JSON.stringify(ctx.original.getAll(key)) !== JSON.stringify(values.getAll(key));
    if (!changed('expires')) delete body.expires;
    if (d.add_operations) body.add_operations = ctx.additional;
    // Keep unedited restrictions, including mixed targets which a single
    // project input cannot represent.
    const fields = {
      targets: ['nodes', 'project', 'instance'],
      zones: ['zones'],
      rights: ['rights'],
      mode: ['mode'],
      full_spec: ['full_spec'],
      packages: ['packages'],
      templates: ['template_ids'],
      rules: ['rule_node', 'rule_operation', 'rule_target', 'rule_mode'],
    };
    const edits = Object.entries(fields).filter(([, keys]) => keys.some(changed));
    if (edits.length) {
      body.policy = { ...row.policy };
      delete body.policy.operations;
      for (const [key] of edits) body.policy[key] = policy[key];
    } else delete body.policy;
  }
  if (row && !api) {
    if (ctx.mixed && d.role !== row.role)
      throw Error('Для смены роли с разными целями используйте отдельные группы.');
    if (ctx.initial === policyFields(f)) delete body.policy;
    return reviewTeam(ctx, body, f, directory);
  }
  if (ctx.diagnostic) {
    if (ctx.review !== policyFields(f))
      throw Error('Проверьте примеры доступа для текущего выбора.');
    delete body.policy;
    body.diagnostic = diagnosticScope(f);
    delete body.add_operations;
  } else if (ctx.advanced) {
    if (!body.policy) body.policy = policy;
    if (project.includes(',')) body.policy.targets = diagnosticScope(f).targets;
    body.advanced = true;
  }
  const visible = grantWindow(f);
  if (!visible()) return;
  const result = await panel(type, body);
  if (!visible()) return;
  if (row || group || draft) {
    toast(
      group
        ? 'Группа создана'
        : draft
          ? 'Участник создан. Выдайте код, когда будете готовы.'
          : 'Права сохранены',
    );
    await directory(type);
  } else secretResult(type, result, visible);
});
on('grant-rotate', (id) => {
  const { type, list, api, unlimitedWrites } = context(),
    row = list[id];
  confirmAction(
    api ? 'Заменить ключ?' : 'Выдать новый код?',
    html`<p>Прежний ${api ? 'ключ' : 'код'} для «${row.name}» перестанет действовать.</p>
      ${api && row.writes && !row.expires && !unlimitedWrites ? html`<p>Новый ключ с записью будет действовать 90 дней.</p>` : ''}`,
    'Заменить',
    async () => {
      const visible = grantWindow($('#modal[open] [data-action=confirm]'));
      if (!visible()) return;
      let result;
      try {
        result = await panel(type, {
          id: row.id,
          version: row.version,
          action: api ? 'rotate' : 'reinvite',
        });
      } catch (error) {
        if (!visible()) return;
        if (!api || (error.apiError && !error.unknownOutcome && error.status < 500)) throw error;
        // A lost response must not turn a second click into a fresh rotation.
        const latest = await panel(type, { action: 'list' }).catch(() => null);
        if (!visible()) return;
        const current = latest?.keys?.find((key) => key.id === row.id);
        dialog(
          'Проверьте ключ API',
          html`<div class="col" role="alert">
            <p>Ответ на замену ключа «${row.name}» потерян. Прежняя версия · ${row.version}.</p>
            <p>
              ${current ? `Текущая версия · ${current.version}.` : 'Не удалось подтвердить текущую версию.'}
              Если версия изменилась, получить выданное значение повторно нельзя. Для нового
              значения замените ключ ещё раз.
            </p>
            ${button('manage-api', 'Открыть список ключей')}
          </div>`,
        );
        return;
      }
      secretResult(type, result, visible);
    },
  );
});
on('grant-revoke', (id, b) => {
  const { type, list, api } = context(),
    row = list[id];
  if (!api) return reviewTeam(context(), { id: row.id, action: 'revoke' }, b, directory);
  confirmAction(
    'Отозвать доступ?',
    html`<p class="break">${row.name} · Ключ перестанет работать.</p>`,
    'Отозвать',
    async () => {
      await panel(type, { id: row.id, version: row.version, action: 'revoke' });
      await directory(type);
    },
  );
});

export function memberSettings() {
  return {
    view: html`<div class="settings-single col">
      ${teamEntry()}
      ${card(
        'Мой доступ',
        html`<div class="col">
          ${facts([
            ['Логин', state.owner],
            ['Роль', roleLabel()],
          ])}
          ${isRestricted() ? effective({ ...state.access, groups: (state.access.groups || []).map((g) => g.id) }, state.access.groups || [], true) : ''}
          ${profileButton()}
          ${form(
            'change-member-password',
            html` ${field('password', 'Текущий пароль', '', { type: 'password', required: true, autocomplete: 'current-password' })}
              ${field('new_password', 'Новый пароль', '', { type: 'password', placeholder: 'От 12 символов', required: true, autocomplete: 'new-password' })}
              <small>После смены пароля войдите заново.</small>`,
            'Изменить пароль',
          )}
        </div>`,
      )}
      ${button('sign-out', 'Выйти')}
    </div>`,
  };
}
onForm('change-member-password', async (data) => {
  await panel('team', { action: 'password', ...data });
  clearSession();
});

const viewLog = (id) => can('service-log-read', id) || can('service-log-export', id);
const can = (name, id = '') =>
  allowed('node.' + name, id, ['overview', 'ssh-users'].includes(name));

export async function memberPage(signal) {
  const node = state.node;
  const apps = can('projects') ? await call('projects', {}, signal) : [];
  const p = apps.find((row) => row.id === state.id);
  if (p && state.route === 'project-logs' && viewLog(p.id))
    return projectJournal(
      p,
      html`<div class="actions">
        ${button('go', 'Назад к проектам', { id: 'overview' })}<b>${p.id}</b>
      </div>`,
      signal,
    );
  if (p && state.route === 'project-metrics' && can('history', p.id)) {
    const target = p.runtime.targets.includes(state.tab) ? state.tab : p.runtime.targets[0];
    const points = target ? await call('history', { series: target, range: 21600 }, signal) : [];
    return {
      view: html`<div class="col">
        ${button('go', 'Назад к проектам', { id: 'overview' })}
        ${card(
          p.id,
          html`<div class="col">
            ${select(
              'member-service',
              'Сервис',
              p.runtime.targets.map((s) => [s, s]),
              target,
              'member-target',
            )}
            <small>Последние 6 часов</small>
            <div id="member-cpu">${detailChart('cpu', points)}</div>
            <div id="member-ram">${detailChart('ram', points)}</div>
          </div>`,
        )}
      </div>`,
      mount() {
        draw($('#member-cpu svg'), points, 'cpu');
        draw($('#member-ram svg'), points, 'ram');
      },
    };
  }
  const whole = assignments().some((p) => p.targets.some((t) => t.node === node && !t.project));
  const overview = whole && can('overview') ? await call('overview', {}, signal) : null;
  return {
    view: html`<div class="col">
      <div class="spread wrap">
        <h2>${roleLabel()} · ${state.owner}</h2>
        ${select(
          'member-node',
          'Сервер',
          state.nodes.map((n) => [n.id, nodeName(n)]),
          state.node,
          'node',
        )}
      </div>
      ${allowed('node.services', '', true) ? button('go', 'Сервисы и контейнеры', { id: 'services', symbol: 'services' }) : ''}
      ${
        overview
          ? card(
              'Состояние сервера',
              facts([
                ['CPU', Math.round(overview.cpu) + '%'],
                ['Память', bytes(overview.ram)],
                [
                  'Свободно на диске',
                  overview.host?.capacity ? bytes(overview.free) : 'Нет данных',
                ],
              ]),
            )
          : ''
      }
      ${can('deploy') ? button('member-install', 'Развернуть образ', { kind: 'primary', symbol: 'plus' }) : ''}
      ${can('access-log') ? button('go', 'Обращения', { id: 'requests', symbol: 'events' }) : ''}
      ${can('backup-status') ? button('go', 'Резервные копии', { id: 'backups', symbol: 'disk' }) : ''}
      ${state.serverTools && allowed('panel.infrastructure') ? button('go', 'Карта', { id: 'infrastructure' }) : ''}
      ${workflowAreas().length ? button('go', 'Автоматизация', { id: 'workflows', symbol: 'list' }) : ''}
      ${state.serverTools && whole && allowed('node.linux-accounts', '', true) ? button('linux-open', 'Пользователи и группы Linux', { id: node, symbol: 'users' }) : ''}
      ${state.serverTools && can('ssh-users') && whole ? button('ssh-open', 'Доступ SSH', { id: node, symbol: 'terminal' }) : ''}
      ${
        apps.length
          ? apps.map((row) =>
              card(
                row.id,
                html`<div class="col">
                  ${facts([
                    [
                      'Состояние',
                      {
                        running: 'Запущен',
                        stopped: 'Остановлен',
                        unknown: 'Нет данных',
                        recovery: 'Нужна сверка состояния',
                      }[instanceState(row)],
                    ],
                    ['Версия', reference(row.version) || '—'],
                  ])}
                  <div class="actions">
                    ${clientButton(row)}
                    ${row.runtime.targets.length && can('history', row.id) ? button('member-metrics', 'Метрики', { id: row.id }) : ''}
                    ${row.runtime.targets.length && viewLog(row.id) ? button('member-logs', 'Логи', { id: row.id }) : ''}
                    ${
                      ['unknown', 'recovery'].includes(instanceState(row))
                        ? html`<small
                              >Обновите данные или попросите владельца проверить состояние
                              инстанса.</small
                            >${button('retry', 'Проверить состояние', { symbol: 'rotate' })}`
                        : can('lifecycle', row.id)
                          ? html` ${button('member-lifecycle', instanceState(row) === 'running' ? 'Перезапустить' : 'Запустить', { id: row.id + '|' + (instanceState(row) === 'running' ? 'restart' : 'start') })}
                            ${instanceState(row) === 'running' ? button('member-lifecycle', 'Остановить', { id: row.id + '|stop' }) : ''}`
                          : ''
                    }
                  </div>
                </div>`,
              ),
            )
          : empty('На этом сервере нет доступных проектов.')
      }
      <div class="actions">
        ${button('retry', 'Обновить', { symbol: 'rotate' })}${button('go', 'Мой доступ', { id: 'settings' })}
      </div>
    </div>`,
  };
}
on('member-logs', (id) => go('project-logs', id));
on('member-metrics', (id) => go('project-metrics', id));
onChange('member-target', (id) => go('project-metrics', state.id, id));
function afterAction(reply) {
  if (reply.state === 'pending')
    toast('Запрос отправлен владельцу. Решение появится в уведомлениях.');
  else if (reply.state === 'unknown')
    toast('Результат не подтверждён. Сверьте состояние приложения и журнал перед повтором.');
  else if (reply.state === 'running') toast('Операция выполняется. Дождитесь результата.');
  else if (reply.state === 'done') toast('Операция выполнена');
  else toast('Операция не подтверждена. Проверьте уведомления.');
  refreshBell();
  refresh();
}
on('member-lifecycle', async (value, b) => {
  const [id, action] = value.split('|');
  const node = state.node;
  const warning = title(node) + ' · ' + id;
  const message = action === 'stop' ? await stopMessage(warning, 'instance', id, b) : warning;
  if (!b.isConnected || node !== state.node) return;
  confirmAction(b.textContent + '?', message, b.textContent, async () => {
    if (!b.isConnected || node !== state.node)
      throw Error('Сервер изменился. Откройте проект заново.');
    afterAction(await mutate('lifecycle', { id, action }, node));
  });
});
on('member-install', () => {
  const t = assignments()
    .find((p) => matches(p, 'node.deploy'))
    ?.targets.find((t) => t.node === state.node);
  dialog(
    'Развернуть образ',
    form(
      'member-deploy',
      html`<small>${title(state.node)}</small>
        ${field('project', 'Проект', t?.project, { required: true })}
        ${field('instance', 'Инстанс', t?.instance || 'prod', { required: true })}
        ${field('source', 'Docker-образ', '', { required: true, placeholder: 'nginx:alpine' })}
        <small>Без публикации порта и без доступа к файлам сервера.</small>`,
      'Развернуть',
    ),
  );
});
onForm('member-deploy', async (data) => {
  const result = await mutate('deploy', { config: { ...data, method: 'docker' } });
  close();
  afterAction(result);
});

let badgeCount = 0,
  decisionCount = 0,
  timer,
  generation = 0;
const messageState = {
  pending: phrase('inbox.awaiting'),
  running: phrase('inbox.running'),
  rejected: phrase('inbox.rejected'),
  done: phrase('inbox.done'),
  failed: phrase('state.failed'),
  unknown: phrase('inbox.unknown'),
  expired: phrase('inbox.expired'),
  cancelled: phrase('inbox.revoked'),
};
export function bell() {
  if (!state.accessVersion) return '';
  return html`<button
    type="button"
    class="icon notice-bell"
    data-action="inbox"
    aria-label="${phrase('inbox.title')}"
  >
    ${icon('alerts', 19)}<span class="notice-number" hidden></span>
  </button>`;
}
function updateBadges() {
  for (const button of document.querySelectorAll('.notice-bell')) {
    const count = button.querySelector('span');
    count.hidden = !badgeCount && !decisionCount;
    count.textContent = badgeCount > 99 ? '99+' : badgeCount || '!';
    setLabel(
      button,
      'aria-label',
      phrase('inbox.counts', { unread: badgeCount, decisions: decisionCount }),
    );
  }
}
function remember(result) {
  badgeCount = result.unread;
  decisionCount = result.decisions;
  updateBadges();
}
const bellInterval = (reply) => (reply?.poll_after_seconds === 5 ? 5000 : 60000);
export async function refreshBell() {
  // The pending list owns its refresh timer. A focus/visibility event
  // must not supersede that request with a count-only response.
  if ($('#modal[open] #inbox[aria-busy=true]')) return;
  clearTimeout(timer);
  const seq = ++generation;
  if (!signedIn() || !state.accessVersion) return;
  let result;
  try {
    if (!document.hidden) {
      result = await panel('inbox', { action: 'list', summary: true });
      if (seq !== generation || !signedIn()) return;
      remember(result);
      const list = $('#notice-list');
      if (
        list &&
        $('#modal').open &&
        result.latest_event &&
        lastInbox?.latest_event !== result.latest_event
      ) {
        if (
          !list.scrollTop &&
          !list.querySelector('details[open]') &&
          !list.contains(document.activeElement) &&
          activeInboxFilter === 'all'
        ) {
          return inbox('all');
        }
        const update = $('#inbox [data-new-notices]');
        if (update) update.hidden = false;
      }
    }
  } catch {
    /* The inbox is also available on demand. */
  }
  if (seq === generation && signedIn()) timer = setTimeout(refreshBell, bellInterval(result));
}
window.addEventListener('workflow-request', refreshBell);
window.addEventListener('signed-out', () => {
  clearTimeout(timer);
  generation++;
  lastInbox = undefined;
  activeInboxFilter = 'all';
  badgeCount = decisionCount = 0;
});
window.addEventListener('visibilitychange', () => {
  if (!document.hidden) refreshBell();
});
const names = {
  project: 'Проект',
  instance: 'Инстанс',
  method: 'Запуск',
  service: 'Сервис',
  template: 'Шаблон',
  port: 'Порт',
  publish: 'Публикация',
  domains: 'Домены',
  version: 'Версия',
  action: 'Действие',
  target: 'Цель',
  delete_data: 'Удалить данные',
  minutes: 'Минуты',
  variables: 'Переменных',
  source: 'Источник',
  start: 'Запуск',
  build: 'Сборка',
  update_id: 'Инстанс',
  revision: 'Коммит',
  channel: 'Канал',
  message_language: phrase('language.message'),
  enabled: 'Включено',
  branch: 'Ветка',
};
let lastInbox,
  activeInboxFilter = 'all';
const category = {
  update: phrase('inbox.update'),
  security: phrase('inbox.access'),
  error: phrase('state.failed'),
  deploy: phrase('inbox.deploy'),
  backup: phrase('inbox.backup'),
  schedule: phrase('inbox.job'),
  alert: phrase('inbox.alert'),
};
function destination(row) {
  if (row.destination === 'workload' && row.target && row.container)
    return ['workload', row.target, phrase('inbox.container')];
  if (row.destination === 'ssh-users' && !isRestricted() && row.node)
    return ['ssh-users', '', phrase('inbox.ssh')];
  if (row.kind !== 'update' || isRestricted()) return null;
  switch (updateDestination(row)) {
    case 'security':
      return ['updates', 'security', phrase('inbox.check')];
    case 'templates':
      return ['templates', '', phrase('inbox.templates')];
    case 'panel':
      return ['updates', 'panel', phrase('inbox.panel')];
    case 'system':
      return ['updates', 'system', phrase('inbox.packages')];
    default:
      return ['updates', '', phrase('inbox.updates')];
  }
}
// Older notifications included both the node name and a UTC minute
// inside the title. Keep all events but display each in the browser's zone.
function noticeContent(row) {
  const messages = row.title.split('\n').filter(Boolean);
  if (row.destination !== 'ssh-users' || row.kind !== 'security') return { messages };
  let happened;
  const lines = messages.map((line, i) => {
    const part = line.match(
      /^(?:SSH · (?:[^·\n]+ · )?)?(\d{4}-\d\d-\d\d) (\d\d:\d\d(?::\d\d)?) UTC · (.+)$/,
    );
    if (!part) return line;
    const at = Date.parse(part[1] + 'T' + part[2] + 'Z') / 1000;
    if (!Number.isFinite(at)) return line;
    // Key reminders carry the expiration date, not the time of a login.
    if (!i && !part[3].startsWith('Срок ключа')) {
      happened = at;
      return part[3];
    }
    return part[3] + ' · ' + stamp(at);
  });
  return { messages: lines, happened };
}
function placementReview(row) {
  return row.operation === 'panel.placement-start' || row.operation === 'panel.placement-stop'
    ? reviewContext(row)
    : null;
}
const systemRequest = (row) =>
  /^node\.(server-reboot|package-(install|upgrade|refresh|cancel))$/.test(row?.operation);
const verifySystem = {
  label: messageState.unknown,
  text: 'Нет подтверждения результата. Сверьте состояние сервера. Не повторяйте команду.',
  warning: true,
};
function systemNotice(row) {
  if (!systemRequest(row)) return null;
  if (row.state === 'unknown') return verifySystem;
  if (row.state !== 'done') return null;
  const action = row.operation.slice(5);
  const message = confirmation(action, row.result);
  if (!message) return verifySystem;
  const reboot = action === 'server-reboot';
  return {
    label: reboot ? 'Запрос принят' : row.result.scheduled ? 'Запланировано' : messageState.done,
    text: writeWarning(row.result, message),
    warning: reboot || !!writeWarning(row.result),
  };
}
function notice(row) {
  const { messages, happened } = noticeContent(row);
  const system = systemNotice(row);
  const [main, ...lines] = messages;
  const source = eventCaption(row);
  const titleText = source || abbreviate(main),
    detail = source ? [] : lines.slice(0, 2).map(abbreviate);
  const long =
    !!source ||
    titleText !== main ||
    lines.length > 2 ||
    lines.some((l) => abbreviate(l) !== l) ||
    (!!row.resource && abbreviate(row.resource) !== row.resource);
  const action = destination(row);
  const server = row.node && state.nodes.find((n) => n.id === row.node);
  const missing = action && row.node && !server && action[1] !== 'panel';
  const label = row.can_decide
    ? phrase('inbox.decide')
    : row.destination === 'ssh-users'
      ? 'SSH'
      : system?.label || category[row.kind] || messageState[row.state] || phrase('inbox.operation');
  const meta = [
    row.actor,
    placementReview(row)?.instance ||
      (missing ? phrase('inbox.missing_node', { node: row.node }) : server && title(row.node)),
    row.resolved_by && phrase('inbox.approver', { user: row.resolved_by }),
  ].filter(Boolean);
  return html`<article class="notice-item ${row.read ? '' : 'unread'}" data-notice="${row.id}">
    <div class="notice-body">
      <div class="notice-meta">
        ${!row.read ? html`<span class="notice-dot" role="img" aria-label="${phrase('inbox.unread')}"></span>` : ''}
        <small
          class="${row.can_decide ? 'gold' : row.kind === 'error' || row.state === 'failed' ? 'bad' : ''}"
          >${label}</small
        >
        <time
          title="${happened ? phrase('inbox.received', { time: shownStamp(row.created) }) : phrase('inbox.local')}"
          >${happened ? shownStamp(happened) : shownStamp(row.created, false)}</time
        >
        ${!source && String(row.id || '').startsWith('event-') ? html`<small>${phrase('language.original')}</small>` : ''}
      </div>
      <b class="break">${titleText}</b>
      ${
        row.times
          ? html`<div class="col tight">
              <b class="${row.resolved ? 'good' : 'warn'}"
                >${row.resolved ? 'Восстановлено · ' + stamp(row.resolved) : 'Проблема продолжается'}
                · повторов · ${row.repeats}</b
              >
              <small>Начало · ${stamp(row.first)} · ID ${row.container.slice(0, 12)}</small>
              <details>
                <summary>Посмотреть повторы</summary>
                ${row.times.map((t) => html`<div>${stamp(t)}</div>`)}
                ${row.repeats > row.times.length ? html`<small>Показаны последние ${row.times.length} отметок</small>` : ''}
                <small
                  >Входящие Arivo · доставлено для ${state.owner}. Для внешних каналов проверяйте
                  отдельные квитанции.</small
                >
                ${!isRestricted() ? button('go', 'Журнал доставки', { id: 'deliveries' }) : ''}
              </details>
            </div>`
          : ''
      }
      ${system ? html`<small class="break ${system.warning ? 'warn' : ''}">${system.text}</small>` : ''}
      ${detail.map((line) => html`<span class="notice-line break">${line}</span>`)}
      ${meta.length ? html`<small class="break">${meta.map((item, i) => html`${i ? ' · ' : ''}${item}`)}</small>` : ''}
      ${row.resource ? html`<code class="break">${abbreviate(row.resource)}</code>` : ''}
      ${
        long
          ? html`<details>
              <summary>${source ? phrase('language.original') : phrase('action.details')}</summary>
              <div class="notice-full break" lang="${source ? 'en' : 'und'}" dir="auto">
                <bdi
                  >${row.kind === 'security' && row.destination === 'ssh-users' ? messages.join('\n') : row.title}</bdi
                >${row.resource ? html`<br /><code>${row.resource}</code>` : ''}
              </div>
            </details>`
          : ''
      }
    </div>
    ${
      action || row.can_decide || !row.read
        ? html`<div class="actions notice-tools">
            ${row.can_decide ? button('review-op', phrase('inbox.review'), { id: row.operation_id, kind: 'primary' }) : ''}
            ${missing ? button('go', phrase('inbox.servers'), { id: 'nodes' }) : action ? button('notice-open', action[2], { id: row.id }) : ''}
            ${!row.can_decide && !row.read ? iconButton('read-notice', phrase('inbox.read'), 'check', row.id, 'ghost') : ''}
          </div>`
        : ''
    }
  </article>`;
}
async function inbox(filter = 'all', change = {}, showSsh = false) {
  const seq = ++generation;
  clearTimeout(timer);
  const previous = $('#notice-list');
  const expand = showSsh || !!previous?.querySelector('.ssh-watches[open]');
  const scroll = activeInboxFilter === filter && previous ? previous.scrollTop : 0;
  if (!previous)
    dialog(
      phrase('inbox.title'),
      html`<div id="inbox"><p role="status">${phrase('inbox.loading')}</p></div>`,
    );
  const marker = $('#inbox');
  const alive = () => seq === generation && signedIn() && marker.isConnected && $('#modal').open;
  let r;
  try {
    marker.setAttribute('aria-busy', 'true');
    r = await panel('inbox', change);
  } catch (e) {
    if (alive()) {
      if (previous) throw e;
      paint(
        marker,
        html`<p role="alert">${e.message}</p>
          ${button('inbox', phrase('action.retry'), { id: filter })}`,
      );
    }
    return;
  } finally {
    if (seq === generation) marker.removeAttribute('aria-busy');
    if (seq === generation && signedIn()) timer = setTimeout(refreshBell, bellInterval(r));
  }
  if (!alive()) return;
  remember(r);
  lastInbox = r;
  activeInboxFilter = filter;
  const list = r.items.filter(
    (row) =>
      filter === 'all' ||
      (filter === 'pending'
        ? row.can_decide
        : filter === 'problems'
          ? row.repeats && !row.resolved
          : row.kind === 'update'),
  );
  dialog(
    phrase('inbox.title'),
    html`<div class="col" id="inbox">
      <div class="spread wrap notice-controls">
        <div class="actions" role="group" aria-label="${phrase('inbox.filter')}">
          ${[
            ['all', phrase('inbox.all')],
            ['pending', phrase('inbox.approvals', { count: r.decisions })],
            ['update', phrase('inbox.filter_updates')],
            ...(r.items.some((item) => item.repeats)
              ? [
                  [
                    'problems',
                    phrase('inbox.problems', {
                      count: r.items.filter((item) => item.repeats && !item.resolved).length,
                    }),
                  ],
                ]
              : []),
          ].map(
            ([key, label]) =>
              html`<button
                class="btn ${filter === key ? 'primary' : ''}"
                type="button"
                aria-label="${label}"
                aria-pressed="${String(filter === key)}"
                data-action="inbox"
                data-id="${key}"
              >
                ${key === 'pending' ? html`<span class="notice-label-wide">${label}</span><span class="notice-label-small">${phrase('inbox.decisions', { count: r.decisions })}</span>` : label}
              </button>`,
          )}
        </div>
        ${r.unread ? button('read-all', phrase('inbox.read_all'), { id: filter, kind: 'ghost' }) : ''}
      </div>
      <button type="button" class="btn" data-action="inbox" data-id="all" data-new-notices hidden>
        ${phrase('inbox.show_new')}
      </button>
      <div id="notice-list" role="region" aria-label="${phrase('inbox.list')}" tabindex="0">
        ${watchSummary(r.ssh_watches, expand)}
        ${list.length ? list.map(notice) : empty(filter === 'pending' ? phrase('inbox.no_approvals') : filter === 'update' ? phrase('inbox.no_updates') : phrase('inbox.empty'))}
      </div>
    </div>`,
  );
  const d = $('#modal');
  const anchor = [...document.querySelectorAll('#head .notice-bell')]
    .find((el) => el.getClientRects().length)
    ?.getBoundingClientRect();
  const right =
    anchor && anchor.width ? Math.max(14, Math.min(innerWidth - anchor.right, innerWidth / 5)) : 20;
  d.style.setProperty('--notice-right', right + 'px');
  $('#notice-list').scrollTop = scroll;
  $('#inbox [data-action=inbox][aria-pressed=true]')?.focus({ preventScroll: true });
}
on('inbox', (filter) => inbox(filter || 'all'));
on('ssh-watch-edit', (id, el) => configureAlerts(id, el, () => inbox(activeInboxFilter, {}, true)));
on('read-all', (filter) => inbox(filter, { action: 'read-all' }));
on('read-notice', (id) => inbox(activeInboxFilter, { action: 'read', id }));
on('notice-open', (id, opener) => {
  if (!opener.isConnected || !opener.closest('dialog[open]')) return;
  const row = lastInbox?.items.find((i) => i.id === id);
  const action = row && destination(row);
  if (!action) return;
  const [route, tab] = action;
  const selected = row.node && state.nodes.find((n) => n.id === row.node);
  if (row.node && !selected && tab !== 'panel') {
    close();
    go('nodes');
    return;
  }
  const seq = generation;
  if (!row.read)
    panel('inbox', { action: 'read', id })
      .then((r) => {
        if (signedIn() && seq === generation) remember(r);
      })
      .catch(() => {});
  close();
  if (selected && selected.id !== state.node && tab !== 'panel') {
    window.dispatchEvent(
      new CustomEvent('task-open', {
        detail: { node: selected.id, route, id: tab, tab: row.container },
      }),
    );
  } else go(route, tab, row.container || '');
});
on('review-op', (id) => {
  const row = lastInbox.items.find((r) => r.operation_id === id);
  if (!row?.can_decide) return;
  if (row.operation === 'node.dependency-branch') {
    return reviewDependencyBranch(row, title(row.node), refreshBell);
  }
  const placement = placementReview(row);
  const parallel = placement?.parallel_required === true;
  const summary = { ...row.summary };
  const main = [['Запросил', row.actor]];
  if (!placement) {
    main.push(['Сервер', title(row.node)]);
    if (row.resource) main.push(['Объект', row.resource]);
  }
  main.push(['Подтвердить до', stamp(row.expires)]);
  let approve =
    row.operation === 'node.save-cleanup' ? 'Сохранить правила' : 'Подтвердить один раз';
  if (placement) {
    // The hub receives the request. The source and destinations belong to the plan.
    main.push(...placementHead(summary, parallel));
    approve =
      row.operation === 'panel.placement-stop'
        ? 'Остановить источник'
        : parallel
          ? 'Разрешить параллельный запуск'
          : 'Разрешить запуск';
  }
  const values = Object.entries(summary).map(([k, v]) => {
    if (placement) return [html`<span class="break">${k}</span>`, v];
    if (row.operation === 'node.access-log-save' && Array.isArray(v)) {
      const list = v.join(', ');
      return [
        k,
        v.length > 4 || list.length > 128
          ? html`<details class="break">
              <summary>Показать список · ${v.length}</summary>
              ${list}
            </details>`
          : list,
      ];
    }
    if (row.operation === 'node.save-cleanup' && typeof v === 'string') {
      return [k, html`<span class="clean-review break">${v}</span>`];
    }
    return [names[k.replace('config.', '')] || k, typeof v === 'string' ? v : JSON.stringify(v)];
  });
  dialog(
    'Проверить план',
    html`<div class="col">
      <b>${row.title}</b>
      ${parallel ? html`<strong class="warn">Несколько фоновых процессов могут дважды обработать одну и ту же задачу.</strong>` : ''}
      ${facts([...main, ...values])}
      <small>${impact(row)}</small>
      <div class="actions">
        ${button('decide-no', 'Отклонить', { id })}${primary('decide-yes', approve, 'check', id)}
      </div>
    </div>`,
  );
  if (row.operation?.startsWith('node.client-'))
    expireApproval($('#modal [data-action=decide-yes]').closest('.col'), row.expires);
});
function impact(row) {
  if (row.operation === 'node.server-reboot')
    return 'После подтверждения сервер перезагрузится. Работа приложений и связь с сервером прервутся.';
  if (row.operation === 'panel.invite')
    return 'Панель откроет порт приёма агентов. Только вы увидите одноразовый код в этом окне. Не закрывайте его до получения кода.';
  if (row.operation === 'panel.disable-fleet')
    return 'Работа приложений продолжится. Чтобы возобновить приём, создайте новое приглашение с тем же адресом и портом.';
  if (row.operation === 'node.access-log-save')
    return 'Сверьте источники и историю. Фильтры проектов и доменов действуют вместе только для запросов через прокси. При смене источника возможен перезапуск прокси.';
  if (row.operation === 'node.access-log-clear')
    return 'Удалится вся история обращений выбранного сервера. Это действие нельзя отменить.';
  if (row.operation === 'node.client-issue')
    return 'Ключ увидите только вы, один раз. В запросивший клиент вернётся только статус.';
  if (row.operation === 'node.client-revoke')
    return 'Проверьте получателя. Изменение может прервать доступ к серверу.';
  if (row.operation === 'panel.placement-start')
    return placementReview(row)?.parallel_required
      ? 'Сначала убедитесь, что повторная обработка задач безопасна.'
      : 'Проверьте параметры на каждом сервере назначения. Запуск не переносит данные томов и баз данных.';
  if (row.operation === 'panel.placement-stop')
    return 'Проверьте, что трафик и задачи уже направлены на новый сервер. Обращения к прежнему адресу могут прерваться.';
  if (row.operation === 'panel.migration-start')
    return 'Приложение может быть временно недоступно. Проверьте серверы, режим переноса и необходимость второго запуска.';
  if (row.operation === 'panel.care-start' || row.operation === 'panel.care-resume')
    return 'Подтверждается только показанный порядок работ. При сбое план остановится. Перезагрузка требует отдельного решения.';
  if (row.operation === 'panel.profile-apply')
    return 'Будут применены только выбранные настройки на этом сервере. Сетевой и SSH-доступ изменяются отдельно.';
  if (row.operation === 'panel.trigger-save')
    return 'Правило проверяется раз в минуту. Его права зависят от доступа автора и разрешений на сервере.';
  if (row.operation === 'node.linux-account-apply' || row.operation === 'node.linux-account-delete')
    return 'Изменится системная запись Linux. Проверьте сервер, имя и последствия. Пароли и права входа в Arivo не изменятся.';
  if (row.operation === 'node.ssh-apply')
    return 'Ключ даёт системный доступ. Проверьте отпечаток, срок и независимый способ входа. Отзыв не завершает открытый сеанс.';
  if (row.operation === 'panel.infrastructure-link')
    return 'Изменится только ручная запись на карте. Настройки служб и сети сохранятся.';
  if (row.operation === 'node.save-cleanup')
    return reviewContext(row)?.automatic
      ? 'Внимание! При каждом запуске будут удаляться все подходящие файлы без нового запроса. Для журнала systemd это затрагивает все службы.'
      : 'Меняются настройки очистки на этом сервере. Сохранение не запускает удаление.';
  if (row.operation === 'node.cleanup-run')
    return 'Удаление необратимо. Изменение состава или правил отменит этот план.';
  if (row.operation === 'node.disk-mount')
    return 'Раздел станет доступен для чтения с системными правами до перезагрузки.';
  if (row.operation === 'node.unit-apply')
    return 'Автозапуск влияет на будущие загрузки. Лимиты применяются сразу и могут повлиять на работающую службу.';
  if (row.operation === 'node.remove-instance')
    return row.summary.delete_data
      ? 'Инстанс и связанные данные будут удалены. Проверьте копию перед подтверждением.'
      : 'Инстанс будет удалён с сохранением постоянных данных.';
  if (row.operation === 'node.save-storage')
    return 'Изменится интервал записи истории метрик. Сервисы продолжат работать.';
  if (/proxy|ports|network|access-|route-/.test(row.operation))
    return 'Может измениться доступ по сети. Проверьте доступ по SSH и условия отката.';
  if (/deploy|lifecycle|service-|release|system-update|rollback/.test(row.operation))
    return 'Возможен перезапуск или простой. Для изменения данных заранее проверьте резервную копию.';
  return 'Разрешение действует один раз и только для этого запроса.';
}
async function decide(id, approve) {
  const plan = lastInbox?.items.find((r) => r.operation_id === id);
  const system = approve && systemRequest(plan);
  const session = grantSession;
  const client = plan?.operation?.startsWith('node.client-');
  if (client && approve && Date.now() >= plan.expires * 1000)
    throw Error('План истёк. Обновите список.');
  const buttons = $('#modal').querySelectorAll('[data-action^=decide-]');
  const track =
    approve && plan?.operation === 'node.client-issue'
      ? watchClientIssue(plan.node, plan.resource, buttons[0])
      : null;
  buttons.forEach((b) => (b.disabled = true));
  const report = ({ text, warning }) => {
    if (!signedIn() || session !== grantSession) return;
    if (!buttons[0]?.isConnected || !$('#modal').open)
      return toast(title(plan.node) + ' · ' + text);
    dialog(
      plan.title,
      html`<div class="col">
        <b class="break">${title(plan.node)}</b>
        <p role="${warning ? 'alert' : 'status'}">${text}</p>
        ${button('inbox', 'К уведомлениям')}
      </div>`,
    );
    refreshBell();
  };
  try {
    const result = await panel('decision', { id, approve });
    if (system) {
      if (
        result?.operation_id !== id ||
        result.node !== plan.node ||
        result.operation !== plan.operation
      )
        return report(verifySystem);
      return report(systemNotice(result) || verifySystem);
    }
    if (result?.state === 'unknown')
      toast(result.result?.error || 'Проверьте фактический результат. Не повторяйте команду.');
    const reveal = track?.(result?.node === plan?.node ? result.one_time : null);
    if (result?.one_time) {
      if (approve && plan?.operation === 'panel.invite' && result.one_time.kind === 'agent') {
        const { showAgentInvitation } = await import('./fleet.js');
        if (buttons[0]?.isConnected && $('#modal').open && signedIn())
          showAgentInvitation(result.one_time, result.one_time);
        else if (signedIn())
          toast(
            'Приглашение создано, но окно закрыто. Проверьте подключение агентов. Код истечёт через 10 минут.',
          );
      }
      if (reveal) showClientSecret(result.one_time, result.node);
      refreshBell();
      return;
    }
    if (!buttons[0]?.isConnected || !$('#modal').open) return;
    await inbox('pending');
  } catch (error) {
    track?.(null);
    if (system && (!signedIn() || session !== grantSession)) return;
    if (system && (!error.apiError || error.status >= 500 || error.unknownOutcome))
      return report(verifySystem);
    if (!client || !approve) throw error;
    if (!buttons[0]?.isConnected || !$('#modal').open) return;
    dialog(
      'Проверьте результат',
      html`<div class="col">
        <p role="alert">${error.apiError ? error.message : 'Не получен ответ на подтверждение.'}</p>
        <p>
          Откройте список клиентов ${plan.resource} на сервере ${title(plan.node)}. Если доступ
          появился, а ключ не получен, отзовите его перед новой выдачей.
        </p>
        ${button('inbox', 'К уведомлениям')}
      </div>`,
    );
    refreshBell();
  } finally {
    buttons.forEach((b) => (b.disabled = false));
  }
}
on('decide-no', (id) => decide(id, false));
on('decide-yes', (id) => decide(id, true));
export { updateBadges };
