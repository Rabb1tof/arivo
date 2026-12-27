import {
  $,
  html,
  paint,
  field,
  dialog,
  form,
  button,
  primary,
  stamp,
  toast,
  empty,
  facts,
  on,
  onForm,
} from './components.js';
import { state, call, mutate, requestId } from './client.js';
import { nodeName } from './targets.js';

const providers = { outline: 'Outline', headscale: 'Headscale' };
const labels = {
  'issue-key': 'Выдать ключ',
  'revoke-key': 'Отозвать ключ',
  'add-user': 'Создать пользователя',
  invite: 'Выдать приглашение',
  'expire-invite': 'Отозвать приглашение',
  disconnect: 'Отключить узел',
};
const operation = (action) =>
  ['invite', 'issue-key'].includes(action)
    ? 'client-issue'
    : action === 'add-user'
      ? 'client-user'
      : 'client-revoke';
const states = {
  active: 'Действует',
  used: 'Использовано',
  expired: 'Срок истёк',
  online: 'В сети',
  offline: 'Не в сети',
};
const contexts = new WeakMap();
const restricted = () => state.member && state.access?.role !== 'owner';
const server = (node) => nodeName(state.nodes.find((n) => n.id === node) || { id: node });
const key = ({ provider, id }) => provider + '|' + id;
const identity = (ctx) =>
  html`<div class="client-identity">
    <b>${providers[ctx.provider]} · ${ctx.id}</b
    ><small>${server(ctx.node)}${ctx.endpoint ? ' · ' + ctx.endpoint : ''}</small>
  </div>`;
const present = (ctx, anchor) =>
  anchor?.isConnected &&
  anchor.closest('dialog[open]') &&
  state.node === ctx.node &&
  state.owner === ctx.owner &&
  state.member === ctx.member;
const back = (ctx) => button('client-open', 'К списку клиентов', { id: key(ctx) });

function permitted(ctx, name) {
  if (!restricted()) return true;
  const [project, instance] = ctx.id.split(':');
  const grants = [state.access?.policy, ...(state.access?.groups || []).map((g) => g.policy)];
  return grants.some((p) => {
    if (
      !p ||
      !p.targets.some(
        (t) =>
          t.node === ctx.node &&
          (!t.project || (t.project === project && (!t.instance || t.instance === instance))),
      )
    )
      return false;
    if (p.templates?.length && !p.templates.includes(ctx.provider)) return false;
    const mode = (op) => {
      const action = 'node.' + op;
      if (!p.operations.includes(action)) return 'deny';
      const rules = p.rules.filter((rule) => rule.operation === action && rule.node === ctx.node);
      const rule =
        rules.find((rule) => rule.resource === ctx.id) || rules.find((rule) => !rule.resource);
      return rule?.mode || (['client-list', 'client-plan'].includes(op) ? 'allow' : p.mode);
    };
    return (
      mode('client-list') === 'allow' &&
      (name === 'client-list' || (mode('client-plan') === 'allow' && mode(name) !== 'deny'))
    );
  });
}

export function supportsClients(node = state.nodes.find((n) => n.id === state.node)) {
  return !!node?.local || (node?.control !== false && !/^0\.(?:\d|1[0-6])\./.test(node?.version));
}

export function clientButton(p, label = 'Клиенты') {
  const ctx = { id: p.id, provider: p.template, node: state.node };
  const node = state.nodes.find((n) => n.id === state.node);
  if (
    !Object.hasOwn(providers, p.template) ||
    !permitted(ctx, 'client-list') ||
    node?.control === false
  )
    return '';
  if (!supportsClients(node))
    return html`<div class="col">
      <small>Для управления клиентами нужен агент Arivo 0.17.0 или новее.</small>
      ${restricted() ? '' : button('arivo-versions', 'Панель и агенты')}
    </div>`;
  if (!p.runtime.running)
    return html`<small>Для управления клиентами запустите ${providers[p.template]}.</small>`;
  return button('client-open', label, {
    id: key(ctx),
    symbol: 'security',
    title: label + ' · ' + providers[p.template] + ' · ' + p.id,
  });
}
function actionButton(ctx, action, entry) {
  const op = operation(action);
  if (
    !permitted(ctx, op) ||
    (op === 'client-issue' && ctx.blocked) ||
    (op === 'client-user' && ctx.full)
  )
    return '';
  const title = labels[action];
  return button('client-command', title, {
    id: entry?.target || action,
    kind: op === 'client-revoke' ? 'danger' : entry ? '' : 'primary',
    title: entry ? title + ' · ' + entry.title : title,
  });
}
function section(ctx, kind, label, hint, query) {
  const all = ctx.entries.filter((v) => v.kind === kind);
  const selected = all.filter((v) =>
    [v.title, v.subject, v.reference].join(' ').toLowerCase().includes(query),
  );
  if (query && !selected.length) return '';
  return html`<section class="client-group">
    <div class="spread wrap">
      <h3>${label} · ${selected.length}</h3>
      ${kind === 'key' ? actionButton(ctx, 'issue-key') : kind === 'user' ? actionButton(ctx, 'add-user') : ''}
    </div>
    ${
      selected.length
        ? selected.map(
            (v) =>
              html`<article class="client-row">
                <div>
                  <b>${v.title}</b
                  ><small
                    >${[v.subject, v.reference === v.title ? '' : v.reference].filter(Boolean).join(' · ')}</small
                  >
                  ${kind === 'user' ? '' : html`<small>${states[v.state] || 'Уточните статус'}${v.expires ? ' · ' + stamp(v.expires) : ''}</small>`}
                </div>
                ${Object.hasOwn(labels, v.action) ? actionButton(ctx, v.action, v) : ''}
              </article>`,
          )
        : html`<small>${hint}</small>`
    }
  </section>`;
}

function contents(ctx, query) {
  const sections = (
    ctx.provider === 'outline'
      ? [section(ctx, 'key', 'Ключи', 'Ключей пока нет.', query)]
      : [
          section(
            ctx,
            'user',
            'Пользователи',
            'Сначала создайте пользователя Headscale, затем выдайте ему приглашение.',
            query,
          ),
          section(
            ctx,
            'invite',
            'Приглашения',
            'Одно приглашение действует 10 минут для одного нового устройства.',
            query,
          ),
          section(ctx, 'node', 'Узлы', 'Зарегистрированные устройства появятся здесь.', query),
        ]
  ).filter(Boolean);
  return html`${sections.length ? sections : empty('Совпадений нет. Проверьте имя или номер записи.')}`;
}

on('client-open', (value) => openClients(value, 0));
on('client-page', (position) => {
  const ctx = contexts.get($('#client-directory'));
  if (ctx) return openClients(key(ctx), Number(position));
});
async function openClients(value, offset) {
  const [provider, id] = value.split('|');
  if (!Object.hasOwn(providers, provider) || !id) return;
  const ctx = { id, provider, node: state.node, owner: state.owner, member: state.member };
  dialog(
    'Клиенты',
    html`<div class="col" id="client-directory">
      ${identity(ctx)}<span role="status">Получаем список из сервиса…</span>
    </div>`,
  );
  const anchor = $('#client-directory');
  try {
    const data = await call(
      'client-list',
      { id, ...(offset ? { offset } : {}) },
      undefined,
      ctx.node,
    );
    if (!present(ctx, anchor)) return;
    if (data.id !== id || data.provider !== provider || !Array.isArray(data.entries))
      throw Error('Сервис вернул неполные данные. Проверьте инстанс.');
    Object.assign(ctx, {
      endpoint: data.endpoint,
      local: data.local === true,
      full: data.capacity_reached === true,
      entries: data.entries,
      blocked: data.issue_blocked,
    });
    contexts.set(anchor, ctx);
    paint(
      anchor,
      html`${identity(ctx)}
        <small
          >${provider === 'outline' ? 'Каждый ключ даёт доступ до отзыва. Arivo показывает новый ключ один раз.' : 'Приглашение регистрирует устройство. После регистрации для отключения выберите сам узел.'}</small
        >
        ${data.local ? html`<small class="warn">Клиентские порты доступны только на сервере. Внешнее подключение через интернет сейчас закрыто.</small>` : ''}
        ${ctx.blocked ? html`<small class="warn">${ctx.blocked}</small>` : ''}
        ${ctx.entries.length > 5 ? field('client-filter', offset || data.next_offset != null ? 'Поиск на странице' : 'Поиск по имени или номеру', '', { type: 'search' }) : ''}
        <div id="client-entries" class="col">${contents(ctx, '')}</div>
        ${
          offset || data.next_offset != null
            ? html`<div class="actions wrap">
                ${offset ? button('client-page', 'Назад', { id: String(Math.max(0, offset - 256)) }) : ''}
                <small>${offset + 1}–${offset + ctx.entries.length} из ${data.total}</small>
                ${data.next_offset != null ? button('client-page', 'Далее', { id: String(data.next_offset) }) : ''}
              </div>`
            : ''
        }
        <div class="actions">
          ${button('client-open', 'Обновить', { id: value, symbol: 'rotate' })}
        </div> `,
    );
    const filter = anchor.querySelector('[name=client-filter]');
    if (filter)
      filter.oninput = () =>
        paint('#client-entries', contents(ctx, filter.value.trim().toLowerCase()));
  } catch (error) {
    if (!present(ctx, anchor)) return;
    paint(
      anchor,
      html`${identity(ctx)}
        <div role="alert" class="client-failure">
          <b>Не удалось получить клиентов</b>
          <p>
            ${error.message.includes('Неизвестная операция') ? 'Обновите агент Arivo на этом сервере.' : error.message}
          </p>
        </div>
        ${button('client-open', 'Повторить проверку', { id: value })}`,
    );
  }
}

on('client-command', async (id, b) => {
  const ctx = contexts.get($('#client-directory'));
  if (!ctx || !present(ctx, b)) return;
  if (['issue-key', 'add-user'].includes(id)) {
    const user = id === 'add-user';
    dialog(
      labels[id],
      form(
        'client-editor',
        html`${identity(ctx)}
          ${field('name', user ? 'Имя пользователя Headscale' : 'Кому предназначен ключ', '', { required: true, autocomplete: 'off', maxLength: 32, placeholder: user ? 'team' : 'Ноутбук Ивана' })}
          <small
            >${user ? 'Маленькие латинские буквы, цифры и дефис. Права устройств определяет политика Headscale.' : 'Выберите узнаваемое имя. Его увидят в списке клиентов. Секреты сюда вводить не нужно.'}</small
          >
          ${back(ctx)} `,
        'Проверить',
      ),
    );
    const f = $('[data-form=client-editor]');
    contexts.set(f, { ctx, action: id });
    f.elements.name.focus();
    return;
  }
  const entry = ctx.entries.find((row) => row.target === id);
  if (!entry || !Object.hasOwn(labels, entry.action))
    throw Error('Список устарел. Обновите клиентов.');
  await review(ctx, { id: ctx.id, action: entry.action, target: id }, b);
});
onForm('client-editor', async (d, f) => {
  const { ctx, action } = contexts.get(f);
  await review(ctx, { id: ctx.id, action, name: d.name.trim() }, f);
});

async function review(ctx, request, anchor) {
  if (!present(ctx, anchor)) throw Error('Сервер изменился. Откройте клиентов заново.');
  const requested = Math.floor(Date.now() / 1000);
  const result = await call('client-plan', request, undefined, ctx.node);
  if (!present(ctx, anchor)) return;
  const op = operation(request.action);
  const deadline =
    result.valid_for == null ? result.prepared + 900 : requested + Math.min(900, result.valid_for);
  if (
    !ctx.endpoint ||
    result.endpoint !== ctx.endpoint ||
    (result.local === true) !== ctx.local ||
    !Number.isSafeInteger(deadline) ||
    deadline * 1000 <= Date.now()
  ) {
    dialog(
      'Проверьте клиентов заново',
      html`<div class="col">
        <p role="alert">
          Адрес, режим доступа или срок плана изменились. Обновите список перед подтверждением.
        </p>
        ${back(ctx)}
      </div>`,
    );
    return;
  }
  if (
    op !== result.operation ||
    result.action !== request.action ||
    result.id !== ctx.id ||
    result.provider !== ctx.provider ||
    !result.plan ||
    !result.prepared
  )
    throw Error('Клиент или сервис изменился. Заново проверьте действие.');
  const revoke = op === 'client-revoke';
  dialog(
    'Проверить действие',
    form(
      'client-apply',
      html`
        ${identity(ctx)}
        <div class="grant-review">
          <b>${result.title}</b><span>${result.recipient}</span>
          <span>${result.impact}</span>
        </div>
        ${result.local && !revoke ? html`<small class="warn">Внешний доступ к клиентским портам закрыт.</small>` : ''}
        ${
          revoke
            ? html`<label class="row"
                ><input type="checkbox" class="switch" name="verified" required />
                <span>Проверил адресата и возможное отключение</span></label
              >`
            : ''
        }
        ${restricted() ? html`<small>Окончательное решение принимает владелец. Секреты доступны только ему.</small>` : ''}
        <small
          >Подтвердите до ${stamp(deadline)}. Перед выполнением сервис будет проверен
          повторно.</small
        >
        ${back(ctx)}
      `,
      restricted() ? 'Отправить владельцу' : labels[request.action],
    ),
  );
  const f = $('[data-form=client-apply]');
  contexts.set(f, {
    ctx,
    op,
    request,
    plan: result.plan,
    prepared: result.prepared,
    uuid: requestId(),
    deadline,
  });
  expireApproval(f, deadline);
}
export function expireApproval(container, deadline) {
  const expire = () => {
    if (!container.isConnected) return;
    for (const b of container.querySelectorAll('button[type=submit],[data-action=decide-yes]'))
      b.disabled = true;
    const notice = container.querySelector('[role=alert]') || document.createElement('p');
    notice.setAttribute('role', 'alert');
    notice.textContent = 'Срок подтверждения истёк. Запросите новый план.';
    if (!notice.isConnected) container.append(notice);
  };
  if (deadline * 1000 <= Date.now()) {
    expire();
    return;
  }
  const alarm = setTimeout(expire, deadline * 1000 - Date.now());
  $('#modal')?.addEventListener('close', () => clearTimeout(alarm), { once: true });
}
onForm('client-apply', async (d, f) => {
  const { ctx, op, request, plan, prepared, uuid, deadline } = contexts.get(f);
  if (Date.now() >= deadline * 1000) throw Error('План истёк. Обновите список клиентов.');
  if (!present(ctx, f) || !permitted(ctx, op)) throw Error('Откройте список клиентов заново.');
  if (op === 'client-revoke' && !d.verified) throw Error('Сначала проверьте адресата.');
  let result;
  try {
    result = await mutate(op, { ...request, plan, prepared, confirm: true }, ctx.node, {
      requestId: uuid,
    });
  } catch (error) {
    if (!present(ctx, f)) return;
    dialog(
      'Проверьте результат',
      html`<div class="col">
        ${identity(ctx)}
        <p role="alert">
          ${error.apiError ? error.message : 'Ответ не получен. Действие могло выполниться.'}
        </p>
        <p>
          Проверьте список клиентов.
          ${op === 'client-issue' ? 'Если доступ появился, а ключ не получен, отзовите его перед новой выдачей.' : 'Убедитесь в состоянии записи перед новой командой.'}
        </p>
        ${back(ctx)}
      </div>`,
    );
    return;
  }
  if (!present(ctx, f)) return;
  if (result.one_time) return showClientSecret(result.one_time, ctx.node);
  const pending = result.state === 'pending';
  const message = pending
    ? 'Запрос отправлен владельцу. Решение появится в уведомлениях.'
    : result.repeat || op === 'client-issue'
      ? 'Одноразовый ответ уже недоступен. Проверьте список и отзовите доступ перед повторной выдачей.'
      : result.applied
        ? {
            disconnect: 'Узел отключён. Для следующего входа нужна повторная регистрация.',
            'expire-invite': 'Приглашение отозвано. Привязанные устройства сохранили доступ.',
            'add-user': 'Пользователь создан. Теперь выдайте ему приглашение в списке клиентов.',
            'revoke-key': 'Ключ отозван. Он больше не даёт доступ к сервису.',
          }[request.action]
        : 'Обновите список для проверки результата.';
  dialog(
    pending ? 'Ожидает подтверждения' : 'Результат',
    html`<div class="col">
      ${identity(ctx)}
      <p role="status">${message}</p>
      ${back(ctx)}
    </div>`,
  );
});

export function showClientSecret(issued, node) {
  if (restricted() || !issued?.credential || !Object.hasOwn(providers, issued.provider))
    throw Error('Проверьте результат у владельца панели.');
  const outline = issued.provider === 'outline';
  dialog(
    outline ? 'Ключ Outline выдан' : 'Приглашение Headscale готово',
    html`<div class="col" id="client-delivery">
      ${identity({ ...issued, node })}
      <b class="break">${issued.recipient}</b>
      <small
        >${outline ? 'Добавьте ключ в приложение Outline. Доступ сохранится до отзыва.' : 'Зарегистрируйте одно устройство на указанном сервере Headscale до ' + stamp(issued.expires) + '. Уже подключённое устройство продолжит работать после этого срока.'}</small
      >
      <p>
        Скопируйте сейчас и передайте получателю по защищённому каналу. После закрытия окна Arivo не
        покажет значение повторно.
      </p>
      <label class="field"
        ><span>${outline ? 'Ключ подключения' : 'Одноразовое приглашение'}</span>
        <textarea
          id="client-secret"
          autocomplete="off"
          spellcheck="false"
          readonly
          rows="4"
        ></textarea>
      </label>
      <small>Не вставляйте секрет в командную строку, журналы или переписку с агентом.</small>
      <div class="actions">
        ${button('client-copy', 'Скопировать')}${primary('close', 'Готово')}
      </div>
    </div>`,
  );
  const field = $('#client-secret');
  field.value = issued.credential;
  field.select();
}
on('client-copy', async () => {
  const input = $('#client-secret');
  if (!input) return;
  input.select();
  if (!navigator.clipboard) throw Error('Скопируйте выделенное значение.');
  await navigator.clipboard.writeText(input.value);
  toast('Скопировано');
});
