import {
  html,
  button,
  facts,
  confirmAction,
  stamp,
  toast,
  dialog,
  form,
  select,
  field,
  onForm,
  paint,
  $,
} from './components.js';
import { phrase } from './language.js';
import { panel, state } from './client.js';
import { nodeName } from './targets.js';

export const roles = {
  viewer: phrase('account.viewer'),
  operator: phrase('account.operator'),
  groups: phrase('account.groups'),
  owner: phrase('auth.owner'),
};
export const zones = {
  clients: 'Клиенты VPN и прокси',
  requests: 'Входящие обращения',
  dependencies: 'Зависимости приложений',
  'git-write': 'Запись обновлений в новую ветку Git',
  diagnostics: 'Диагностика приложений',
  availability: 'Проверки доступности',
  advisories: 'Исправления и поддержка',
  addresses: 'Полные IP обращений',
  servers: 'Серверы',
  infrastructure: 'Карта инфраструктуры',
  ssh: 'Временный доступ SSH',
  'linux-accounts': 'Пользователи и группы Linux',
  applications: 'Приложения',
  personal: 'Личные шаблоны',
  migration: 'Перенос с данными между серверами',
  services: 'Сервисы',
  systemd: 'Автозапуск и лимиты systemd',
  disks: 'Замеры дисков и SMART',
  mounts: 'Подключение хранилищ только для чтения',
  network: 'Сеть',
  panel: 'Панель',
  updates: 'Обновления',
  components: 'Список системных пакетов',
  'app-updates': 'Групповое обновление приложений',
  'package-install': 'Установка пакетов ОС',
  'os-updates': 'Обновление пакетов ОС',
  reboot: 'Перезагрузка сервера',
  logs: 'Журналы',
  access: 'Управление доступом',
  integrations: 'Интеграции',
  backup: 'Резервные копии',
  automation: 'Задания',
  profiles: 'Профили подготовки серверов',
  triggers: 'Правила по событиям',
  maintenance: 'Планы обслуживания',
  backups: 'Резервные копии',
  'backup-storage': 'Хранилище копий',
};
export const rights = {
  read: 'Чтение',
  change: 'Изменения',
  install: 'Установка',
  delete: 'Удаление',
};
export const modes = { deny: 'Запрещено', ask: 'С подтверждением', allow: 'Сразу' };
export const title = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });

const target = (t) => [title(t.node), t.project, t.instance].filter(Boolean).join(' / ');
const permission = (p) =>
  html`<div class="grant-review">
    <span>${p.targets.map(target).join(', ')}</span>
    <span>${p.zones.map((z) => zones[z] || z).join(' · ')}</span>
    <span
      >${p.rights.map((r) => rights[r]).join(', ')}${p.rights.some((r) => r !== 'read') ? ' · ' + modes[p.mode] : ''}</span
    >
    ${p.templates?.length ? html`<small>Только шаблоны · ${p.templates.join(', ')}</small>` : ''}
    ${p.zones.includes('package-install') ? html`<small>Установка пакетов · ${p.packages?.join(', ') || 'Пакеты не разрешены'}</small>` : ''}
    ${p.rules.map((r) => html`<small>${r.operation} · ${target({ node: r.node, project: r.resource })} · ${modes[r.mode]}</small>`)}
  </div>`;
export function effective(row, groups, open = false) {
  if (row.role === 'owner')
    return html`<small>Все серверы и настройки. Ключами API управляет владелец установки.</small>`;
  const inherited = groups.filter((g) => row.groups.includes(g.id));
  const direct = row.role !== 'groups';
  if (!direct && !inherited.length) return html`<small>Нет доступа к серверам и проектам.</small>`;
  return html`<details class="team-sources" ${open ? 'open' : ''}>
    <summary>Итоговые права${inherited.length ? ' · групп ' + inherited.length : ''}</summary>
    ${!open && row.id ? button('team-check', 'Проверить действие', { id: row.id }) : ''}
    ${direct ? html`<b>Лично · ${roles[row.role]}</b>${permission(row.policy)}` : ''}
    ${inherited.map((g) => html`<b>Группа «${g.name}» · ${roles[g.role]}</b>${permission(g.policy)}`)}
    <small
      >Доступ есть, если хотя бы одно назначение целиком разрешает действие на нужной цели.
      Ограничения действуют внутри своего назначения. Опасные изменения подтверждает
      владелец.</small
    >
  </details>`;
}
export function groupRows(groups, members) {
  return html`<h3>Группы · ${groups.length}</h3>
    <small>Сначала задайте права группы. Затем выберите группу в карточке участника.</small>
    ${groups.map((g, i) => {
      const people = members.filter((m) => m.groups.includes(g.id));
      return html`<article class="grant-row team-group">
        <b>${g.name}</b>
        <small
          >${roles[g.role]} ·
          ${people.length ? 'Участники · ' + people.map((m) => m.name).join(', ') : 'Пока без участников'}</small
        >
        <details>
          <summary>Права группы</summary>
          ${permission(g.policy)}
        </details>
        <div class="actions">
          ${button('group-change', 'Изменить', { id: i, title: 'Изменить группу ' + g.name })}
          ${button('group-delete', 'Удалить группу', { id: i, title: 'Удалить группу ' + g.name, kind: 'danger' })}
        </div>
      </article>`;
    })}`;
}

export async function reviewTeam(ctx, body, anchor, reload) {
  const source = (body.action.startsWith('group-') ? ctx.groups : ctx.list).find(
    (v) => v.id === body.id,
  );
  body = { ...body, version: source?.version };
  const review = await panel('team', { ...body, preview: true });
  if (!anchor.isConnected || !anchor.closest('dialog[open]')) return;
  const grouped = body.action.startsWith('group-');
  const remove = body.action === 'group-delete' || body.action === 'revoke';
  const name = grouped ? review.group.name : review.member.name;
  const ids = (g) => g.id !== review.group?.id;
  const groups = grouped
    ? [...ctx.groups.filter(ids), ...(remove ? [] : [review.group])]
    : ctx.groups;
  const active = state.owner,
    session = state.member;
  const warning =
    body.action === 'revoke'
      ? 'Участник больше не сможет войти в Arivo. Его файлы и запись в Linux останутся на сервере. Уже выданные SSH-ключи продолжат действовать. Для их отзыва откройте «Серверы → Доступ SSH → Выданные ключи».'
      : body.action === 'group-delete'
        ? 'Участники потеряют назначения этой группы. Личные права и доступ через другие группы сохранятся.'
        : 'Проверьте, кому и к каким ресурсам будет открыт доступ.';
  confirmAction(
    remove ? (grouped ? 'Удалить группу?' : 'Удалить участника из Arivo?') : 'Проверить изменения',
    html`<div class="col" data-team-impact>
      <b class="break">${name}</b>
      <span>${warning}</span>
      ${facts([
        ['Затронуто участников', review.impact.length],
        ['Завершится сеансов', review.sessions],
        ['Отменится запросов', review.requests],
      ])}
      ${grouped ? html`<b>${remove ? 'Снимаемые' : 'Новые'} права группы · ${roles[review.group.role]}</b>${permission(review.group.policy)}` : ''}
      ${review.impact.map((item) => {
        const old = ctx.list.find((v) => v.id === item.id);
        const renamed = old && old.name !== item.name;
        const assigned = groups.filter((g) => item.groups.includes(g.id)).map((g) => g.name);
        return html`<article class="grant-row">
          <b>${renamed ? old.name + ' → ' : ''}${item.name}</b>
          ${
            item.removed
              ? 'Доступ к панели будет закрыт'
              : grouped
                ? html`<small
                    >Останется ·
                    ${item.role === 'groups' ? assigned.join(', ') || 'Нет прав на серверы' : [roles[item.role], ...assigned].join(', ')}</small
                  >`
                : effective(review.member, groups, true)
          }
          ${item.pending ? html`<small>Прежний код приглашения перестанет действовать.${item.removed ? '' : ' Для первого входа выдайте новый код.'}</small>` : ''}
          ${item.sessions.map((s) => html`<small>Завершится сеанс · ${s.origin} · действовал до ${stamp(s.expires)}</small>`)}
          ${item.requests ? html`<small>Запросов без решения · ${item.requests}</small>` : ''}
        </article>`;
      })}
    </div>`,
    remove ? (grouped ? 'Удалить группу' : 'Удалить участника') : 'Сохранить',
    async () => {
      if (active !== state.owner || session !== state.member)
        throw Error('Сеанс изменился. Откройте список заново.');
      await panel('team', { ...body, confirm: true, plan: review.plan });
      toast(
        remove ? (grouped ? 'Группа удалена' : 'Участник удалён из Arivo') : 'Изменения сохранены',
      );
      await reload('team');
    },
    remove ? 'danger' : 'primary',
  );
}

const checks = [
  ['overview', 'Состояние сервера'],
  ['projects', 'Видеть инстанс в списке', true],
  ['verify-instance', 'Проверять работу инстанса', true],
  ['lifecycle', 'Перезапустить инстанс', true],
  ['deploy', 'Развернуть Docker-образ', true],
  ['remove-instance', 'Удалить инстанс', true],
  ['ssh-users', 'Просматривать пользователей SSH'],
  ['ssh-apply', 'Выдать временный ключ SSH'],
  ['linux-accounts', 'Просматривать группы Linux'],
  ['linux-account-apply', 'Изменить пользователя Linux'],
  ['linux-account-delete', 'Удалить пользователя Linux'],
];
export function checkAccess(member) {
  const first = member.policy.targets[0];
  dialog(
    'Проверить действие',
    form(
      'team-check',
      html`
        <b>${member.name}</b>
        <small
          >${member.pending ? 'Проверяются права после принятия приглашения. ' : ''}Команда не
          запустится. Проверка учитывает назначения и режим агента. Наличие объекта и готовность
          сервера проверяются перед самой операцией.</small
        >
        ${select(
          'node',
          'Сервер',
          state.nodes.map((n) => [n.id, nodeName(n)]),
          first?.node || state.node,
        )}
        ${select('operation', 'Действие', checks, 'overview')}
        <div data-check-project class="grid2" hidden>
          ${field('project', 'Проект', first?.project || '', { placeholder: 'blog' })}
          ${field('instance', 'Инстанс', first?.instance || 'prod')}
        </div>
        <div data-check-result role="status" aria-live="polite"></div>
      `,
      'Проверить права',
      member.id,
    ),
  );
  const f = $('[data-form=team-check]');
  f.oninput = () => {
    f.querySelector('[data-check-result]').replaceChildren();
    const app = !!checks.find(([id]) => id === f.elements.operation.value)?.[2];
    f.querySelector('[data-check-project]').hidden = !app;
    f.elements.project.required = f.elements.instance.required = app;
  };
  f.elements.node.focus();
}

onForm('team-check', async (d, f) => {
  const input = JSON.stringify([...new FormData(f)]);
  const result = await panel('team', { action: 'check', id: f.dataset.id, ...d });
  if (!f.isConnected || input !== JSON.stringify([...new FormData(f)])) return;
  const caption = { allow: 'Разрешено', deny: 'Нет доступа', ask: 'Нужно подтверждение владельца' };
  paint(
    f.querySelector('[data-check-result]'),
    html`<div class="grant-review">
      <b>${caption[result.mode]}</b>
      ${result.sources.map((r) => html`<span>${r.group ? 'Группа «' + r.group + '»' : 'Личное назначение'} · ${caption[r.mode]}</span>`)}
      ${result.observer ? 'Агент в режиме наблюдения.' : !result.sources.length ? 'Ни одно назначение не разрешает это действие для выбранной цели.' : ''}
      ${!result.online ? html`<small>Сервер сейчас не в сети.</small>` : ''}
    </div>`,
  );
});
