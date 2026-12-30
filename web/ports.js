import { searchKey } from './format.js';
import {
  $,
  html,
  help,
  paint,
  form,
  field,
  select,
  on,
  onChange,
  onForm,
  button,
  primary,
  iconButton,
  dialog,
  close,
  toast,
  empty,
  stamp,
  tabs,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { nodeName } from './targets.js';
import { dnsRules } from './network-templates.js';
import { accessIssue, accessNote } from './server-access.js';

const protocols = [
  ['tcp', 'TCP'],
  ['udp', 'UDP'],
];
const policies = [
  ['allow', 'Разрешить'],
  ['deny', 'Запретить'],
  ['reject', 'Отклонять с ответом'],
  ['limit', 'Ограничить частоту'],
];
const verdict = {
  allow: 'Разрешено',
  deny: 'Запрещено',
  reject: 'Отклоняется',
  limit: 'Ограничена частота',
  unknown: 'Недостаточно данных',
};
const proto = (value) => (value === 'any' ? 'TCP и UDP' : value.toUpperCase());
const family = (r) => (r.family ? 'IPv6' : 'IPv4');
const port = (r) => (r.port === 'any' ? 'Все порты' : r.port.replaceAll(':', '-'));
const origin = (r) => (r.source.endsWith('/0') ? 'Все адреса' : r.source);
const notes = (items) => items.map((text) => html`<small class="gold break">${text}</small>`);
const color = (value) => (value === 'allow' ? 'good' : value === 'limit' ? 'gold' : 'bad');
let current;

function active() {
  if (!current || current.node !== state.node || state.route !== 'ports' || current.signal.aborted)
    throw new DOMException('Сервер изменился', 'AbortError');
  return current;
}
function access(r) {
  return html`<span class="${color(r.policy)}">${verdict[r.policy] || r.policy}</span> ·
    ${origin(r)} ${r.source_port !== 'any' ? html` · порт отправителя ${r.source_port}` : ''}
    ${!r.destination.endsWith('/0') ? html` → ${r.destination}` : ''}
    ${r.direction.startsWith('in_') ? html` · ${r.direction.slice(3)}` : ''}`;
}
function detail(r) {
  const direction = r.direction.startsWith('route ')
    ? 'Пересылка'
    : r.direction.startsWith('out')
      ? 'Исходящие'
      : 'Входящие';
  return html`<div class="port-detail">
    <strong>${port(r)} · ${proto(r.protocol)} · ${family(r)}</strong>
    <div>${access(r)}</div>
    <small
      >${direction}${!r.direction.startsWith('in') && r.direction !== 'out' ? ' · ' + r.direction : ''}
      ${r.profile ? ' · ' + r.profile : ''}${r.source_profile ? ' · ' + r.source_profile : ''}${r.logging ? ' · ' + r.logging : ''}
      ${r.comment ? ' · ' + r.comment : ''}</small
    >
  </div>`;
}
function matchesPort(rule, value) {
  if (rule.port === 'any') return Number.isInteger(value) && value > 0 && value <= 65535;
  return rule.port.split(',').some((item) => {
    const [low, high = low] = item.split(':').map(Number);
    return value >= low && value <= high;
  });
}
function list(ctx, query) {
  const { data, mode, write } = ctx;
  const term = searchKey(query.trim());
  const matches = (text) => !term || searchKey(text).includes(term);
  const items = [];
  if (mode === 'rules') {
    for (const r of data.rules) {
      const affected = data.listeners.filter((l) => l.rules.includes(r.id));
      const names = new Set(
        affected.flatMap((l) => [l.container, l.service, l.process]).filter(Boolean),
      );
      if (r.protocol !== 'udp' && r.direction.startsWith('in')) {
        for (const [p, apps] of Object.entries(data.apps))
          if (matchesPort(r, +p)) for (const app of apps) names.add(app);
      }
      if (r.protocol !== 'tcp' && r.direction.startsWith('in')) {
        for (const [p, apps] of Object.entries(data.udp_apps || {}))
          if (matchesPort(r, +p)) for (const app of apps) names.add(app);
      }
      if (
        !matches(
          [
            port(r),
            r.protocol,
            r.source,
            r.destination,
            r.profile,
            r.comment,
            r.owner,
            verdict[r.policy],
            ...names,
          ].join(' '),
        ) &&
        !matchesPort(r, Number(term))
      )
        continue;
      items.push(
        html`<article class="port-row">
          ${detail(r)}
          <div class="port-detail">
            <span>${r.owner}</span><small>${[...names].join(' · ')}</small>
            ${r.family && !data.ipv6 ? html`<small>IPv6 выключен в UFW</small>` : ''}
          </div>
          ${
            write && r.editable
              ? html`<div class="actions">
                  ${button('port-edit', 'Изменить', { id: r.id, title: 'Изменить правило ' + port(r) + ' ' + family(r) })}
                  ${button('port-delete', 'Удалить', { id: r.id, kind: 'danger', title: 'Удалить правило ' + port(r) + ' ' + family(r) })}
                </div>`
              : write
                ? html`<small>Только просмотр · составное или нестандартное правило</small>`
                : ''
          }
        </article>`,
      );
    }
    for (const raw of data.unknown)
      if (matches(raw))
        items.push(
          html`<div class="list-row break">${raw}<small>Неизвестный формат UFW</small></div>`,
        );
  } else {
    for (const [index, l] of data.listeners.entries()) {
      if (ctx.pin) {
        const [hash, protocol, address, host, port] = ctx.pin;
        if (
          l.container_id !== hash ||
          l.protocol !== protocol ||
          l.address !== address ||
          l.port !== Number(host) ||
          l.target !== Number(port)
        )
          continue;
      }
      const rules = l.rules.map((id) => ctx.rules.get(id)).filter(Boolean);
      const apps = (l.protocol === 'tcp' ? data.apps : data.udp_apps)?.[l.port] || [];
      const owner = l.container
        ? 'Docker · ' + l.container + ' → ' + l.target
        : l.process || l.service || 'Процесс не определён';
      if (
        !matches(
          [
            l.port,
            l.protocol,
            l.address,
            owner,
            l.service,
            ...apps,
            ...rules.map((r) => r.source),
          ].join(' '),
        )
      )
        continue;
      items.push(
        html`<article class="port-row">
          <div class="port-detail">
            <strong>${l.port} · ${l.protocol.toUpperCase()}</strong>
            <span>${owner}</span>
            <small>${[l.process && l.service, ...apps].filter(Boolean).join(' · ')}</small>
            <small
              >${family(l)} ·
              <code>${l.address}</code>${l.local ? ' · только на сервере' : ''}</small
            >
          </div>
          <div class="port-detail">
            ${l.container ? html`<small class="gold">Публикация Docker</small>` : ''}
            ${
              !data.active || data.reason
                ? html`<small>Нет данных об активных правилах UFW</small>`
                : l.family && !data.ipv6
                  ? html`<small>В UFW выключен IPv6</small>`
                  : rules.length
                    ? rules.map((r) => html`<div>${access(r)}<small>${r.owner}</small></div>`)
                    : html`<span>UFW · ${verdict[data.default].toLowerCase()} по умолчанию</span>`
            }
          </div>
          <div class="actions">
            ${l.protocol === 'tcp' && ctx.control ? button('incoming-port', 'Обращения', { id: l.port }) : ''}
            ${write && (!l.family || data.ipv6) ? button('port-bind', 'Настроить', { id: String(index), title: 'Настроить доступ к порту ' + l.port + ' ' + family(l) }) : ''}
          </div>
        </article>`,
      );
    }
  }
  return items.length
    ? html`<div>${items}</div>`
    : empty(
        term
          ? 'Ничего не найдено.'
          : mode === 'rules'
            ? 'Нет сохранённых правил UFW.'
            : 'Слушающие порты не найдены.',
      );
}
function changeTab() {
  const ctx = active();
  paint(
    '#port-tabs',
    html`${tabs(
      'Отображение портов',
      [
        ['listeners', 'Слушают · ' + ctx.data.listeners.length],
        ['rules', 'Правила UFW · ' + (ctx.data.rules.length + ctx.data.unknown.length)],
      ],
      ctx.mode,
      'ports-tab',
    )}`,
  );
  paint('#port-rows', list(ctx, $('#port-query').value));
}
on('ports-tab', (id) => {
  active().mode = id;
  changeTab();
});
on('ports-reload', refresh);

function awaiting(ctx) {
  const pending = ctx.data.pending;
  if (!pending) return '';
  if (pending.kind !== 'ports')
    return html`<p class="gold">Сначала подтвердите или отмените изменение прокси.</p>`;
  return html`<section class="card pad col port-pending">
    <h2>Проверка доступа</h2>
    <div class="break">${pending.summary}</div>
    <p>
      Сервер отвечает. Проверьте новое подключение по SSH, сайты и связь агентов. Без подтверждения
      прежние правила вернутся автоматически.
    </p>
    <b id="port-deadline"></b>
    ${ctx.control ? html`<div class="actions">${button('ports-cancel', 'Вернуть прежние правила')}${button('ports-confirm', 'Связь работает, сохранить', { kind: 'primary', symbol: 'check', disabled: !!ctx.limit })}</div>` : ''}
  </section>`;
}

export async function ports(signal) {
  const node = state.node,
    server = state.nodes.find((n) => n.id === node);
  const data = await call('ports', {}, signal, node);
  const control = !!(server?.local || server?.control);
  const limit = accessIssue('firewall', { node: server });
  const previous = current?.node === node ? current : null;
  const pin =
    state.id.startsWith('docker:') && /^[a-f0-9]{64}~/.test(state.tab)
      ? state.tab.split('~')
      : null;
  const ctx = {
    node,
    signal,
    data,
    control,
    limit,
    write: control && !limit && data.active && !data.reason && !data.pending,
    name: nodeName(server),
    rules: new Map(data.rules.map((r) => [r.id, r])),
    pin,
    mode: pin ? 'listeners' : previous?.mode || 'listeners',
    query: pin ? pin[3] : previous?.query || '',
  };
  const outcome = data.outcome;
  let timer;
  return {
    view: html`${awaiting(ctx)}
      ${
        pin
          ? html`<div class="spread wrap">
                <b class="break">${state.id} · ${pin[2]} · ${pin[3]}/${pin[1]}</b
                >${button('docker-return', 'Вернуться к контейнеру')}
              </div>
              <small
                >Показана точная привязка. При замене ID или адреса обновите карточку. Введите новый
                запрос для поиска по всему серверу.</small
              >`
          : ''
      }
      <section class="card pad col port-panel">
        <div class="spread wrap">
          <div class="port-detail">
            <div class="row">
              <h2>${data.active ? 'UFW включён' : 'Сетевой экран'}</h2>
              ${help('Здесь видны настройки сервера. Доступ извне зависит также от NAT и фильтров провайдера. Docker может обходить UFW.', 'Как проверить доступ извне')}
            </div>
            ${data.active && verdict[data.default] ? html`<small>Вход по умолчанию · ${verdict[data.default].toLowerCase()} · ${data.ipv6 ? 'IPv4 и IPv6' : 'IPv4'}</small>` : ''}
          </div>
          <div class="actions">
            ${iconButton('ports-reload', 'Обновить', 'rotate')}
            ${data.active && !data.reason ? button('port-check', 'Проверить IP') : ''}
            ${ctx.write ? html`${button('port-deny', 'Закрыть порт')}${primary('port-open', 'Открыть порт', 'plus')}` : ''}
          </div>
        </div>
        ${!control ? html`<b>Только наблюдение · управление на этом сервере запрещено.</b>` : ''}
        ${data.reason ? html`<p class="break">${ctx.name} · ${data.reason} Перед изменением правил проверьте доступ по SSH и доступность консоли сервера.</p>` : ''}
        ${data.pending || (data.active && !data.reason) ? accessNote(limit, { open: !!data.pending }) : ''}
        ${notes(data.warnings)} ${dnsRules(data.dns, control)}
        <div class="spread wrap">
          <div id="port-tabs"></div>
          <input
            type="search"
            aria-label="Поиск по портам"
            id="port-query"
            placeholder="Порт, IP или приложение"
            value="${ctx.query}"
          />
        </div>
        <div id="port-rows"></div>
      </section>
      ${outcome?.kind === 'ports' ? html`<small class="break">${stamp(outcome.time)} · ${outcome.summary}</small>` : ''}`,
    mount() {
      current = ctx;
      changeTab();
      $('#port-query').oninput = (e) => {
        ctx.pin = null;
        ctx.query = e.target.value;
        paint('#port-rows', list(ctx, ctx.query));
      };
      if (data.pending?.kind === 'ports') {
        const deadline = Date.now() + 1000 * (data.pending.deadline - data.time);
        const tick = () => {
          const seconds = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
          $('#port-deadline').textContent = seconds
            ? 'До возврата правил · ' + seconds + ' с'
            : 'Время истекло. Обновите список для проверки отката.';
          const confirm = $('[data-action="ports-confirm"]');
          if (confirm) confirm.disabled = !seconds || !!ctx.limit;
          if (!seconds) clearInterval(timer);
        };
        timer = setInterval(tick, 1000);
        tick();
      }
    },
    dispose() {
      clearInterval(timer);
      ctx.review = null;
      ctx.rules.clear();
      current = { node, mode: ctx.mode, query: ctx.query, signal };
    },
  };
}

function editor(rule, policy = 'allow', binding) {
  const ctx = active();
  if (!ctx.write) return;
  const any = !rule || rule.source.endsWith('/0');
  dialog(
    rule ? 'Изменить правило' : policy === 'allow' ? 'Открыть порт' : 'Закрыть порт',
    form(
      'port-editor',
      html`
        <strong>${ctx.name}${rule ? ' · ' + family(rule) : ''}</strong>
        <div class="grid2">
          ${field('port', 'Порт или диапазон', rule ? port(rule) : binding?.port || '', { required: true, maxLength: 96, placeholder: '443 или 8000-8010', hint: rule ? 'Редактируется только выбранное семейство IP. Положение правила в списке сохранится.' : 'Новое правило встанет первым для всех адресов сервера. Сервис продолжит работать.' })}
          ${select('protocol', 'Протокол', [...protocols, ['both', 'TCP и UDP']], rule?.protocol === 'any' ? 'both' : rule?.protocol || binding?.protocol || 'tcp')}
        </div>
        ${select('policy', 'Действие', policies, rule?.policy || policy)}
        ${select(
          'scope',
          'Для кого',
          [
            [
              'any',
              rule
                ? 'Все адреса ' + family(rule)
                : ctx.data.ipv6
                  ? 'Все адреса IPv4 и IPv6'
                  : 'Все адреса IPv4',
            ],
            ['network', 'Один IP или сеть'],
          ],
          any ? 'any' : 'network',
          'port-scope',
        )}
        <div id="port-network" ${any ? 'hidden' : ''}>
          ${field('source', 'IP или сеть', any ? '' : rule.source, { maxLength: 48, placeholder: '192.0.2.7 или 192.0.2.0/24' })}
        </div>
        ${rule ? html`<small class="break">Текущее правило</small>${detail(rule)}` : ''}
      `,
      'Проверить изменения',
      rule?.id || '',
    ),
  );
}
onChange('port-scope', (scope) => {
  $('#port-network').hidden = scope === 'any';
});
on('port-open', () => editor());
on('port-deny', () => editor(null, 'deny'));
on('port-bind', (id) => {
  const ctx = active();
  const binding = ctx.data.listeners[Number(id)];
  if (!binding.rules.length) return editor(null, 'allow', binding);
  const match = ctx.rules.get(binding.rules[0]);
  // Never prefill unrestricted access over a manually restricted listener.
  if (
    binding.rules.length === 1 &&
    match?.editable &&
    match.port === String(binding.port) &&
    match.protocol === binding.protocol
  )
    return editor(match);
  ctx.mode = 'rules';
  ctx.query = String(binding.port);
  $('#port-query').value = ctx.query;
  changeTab();
  $('#port-tabs').scrollIntoView({ block: 'nearest' });
});
on('port-edit', (id) => editor(active().rules.get(id)));
on('port-delete', (id) => preview({ action: 'delete', rule: id }));
onForm('port-editor', ({ policy, port, protocol, scope, source }, form, rule) => {
  if (scope === 'network' && (!source.trim() || source.trim() === 'any'))
    throw Error('Укажите один IP или сеть в формате CIDR');
  return preview(
    {
      action: rule ? 'edit' : 'add',
      rule,
      policy,
      port: port.trim(),
      protocol,
      source: scope === 'any' ? 'any' : source.trim(),
    },
    form,
  );
});

async function preview(change, formElement) {
  const ctx = active();
  if (!ctx.write) return;
  const plan = await mutate('ports-preview', { change }, ctx.node);
  if (ctx !== active() || (formElement && !formElement.isConnected)) return;
  ctx.review = { change, key: plan.key };
  dialog(
    'Проверьте изменения',
    form(
      'port-apply',
      html`
        <strong>${ctx.name}</strong>
        ${plan.before ? html`<div class="port-detail"><small>${plan.after.length ? 'Сейчас' : 'Удаляемое правило'}</small>${detail(plan.before)}</div>` : ''}
        ${
          plan.after.length
            ? html`<div class="port-detail">
                <small>${plan.before ? 'После изменения' : 'Добавится в начало списка'}</small
                >${plan.after.map(detail)}
              </div>`
            : html`<p>
                После удаления сработает следующее подходящее правило. По умолчанию ·
                ${verdict[plan.default].toLowerCase()}.
              </p>`
        }
        ${plan.affected.length ? html`<div class="port-detail"><b>Может затронуть</b>${plan.affected.map((item) => html`<small>${item}</small>`)}</div>` : ''}
        ${
          plan.overlap.length
            ? html`<details>
                <summary>Пересекающиеся правила · ${plan.overlap.length}</summary>
                ${plan.overlap.map((item) => html`<small class="break">${item}</small>`)}
              </details>`
            : ''
        }
        ${notes(plan.warnings)}
        <div class="port-warning">
          <b>Можно потерять доступ к серверу или открыть его посторонним.</b>
          <p>
            Проверьте SSH, адрес панели и доступ агентов. После применения у вас будет до 150
            секунд, чтобы проверить связь и сохранить правила. Иначе сервер вернёт прежние
            настройки.
          </p>
          <label class="row"
            ><input type="checkbox" name="acknowledged" required data-change="port-consent" />Я
            понимаю риск и хочу изменить правила UFW</label
          >
        </div>
        <div class="actions end">
          ${button('close', 'Отмена')}<button
            id="port-commit"
            type="submit"
            class="btn primary"
            disabled
          >
            Применить временно
          </button>
        </div>
      `,
      '',
    ),
  );
}
onChange('port-consent', (_, el) => {
  $('#port-commit').disabled = !el.checked;
});
onForm('port-apply', async (data) => {
  const ctx = active();
  if (!ctx.write || !ctx.review || !data.acknowledged) return;
  try {
    await mutate('ports-apply', { ...ctx.review, acknowledged: true }, ctx.node);
  } catch (e) {
    if (e instanceof TypeError)
      throw Error(
        'Связь потеряна. Без подтверждения сервер вернёт прежние правила. Проверьте подключение через 150 секунд.',
      );
    throw e;
  }
  if (ctx !== active()) return;
  close();
  refresh();
});
async function finish(op) {
  const ctx = active();
  const ticket = ctx.data.pending?.ticket;
  if (!ticket || !ctx.control || (op === 'ports-confirm' && ctx.limit)) return;
  const fresh = await call('ports', {}, ctx.signal, ctx.node);
  if (ctx !== active() || fresh.pending?.ticket !== ticket || fresh.pending.kind !== 'ports')
    return refresh();
  if (op === 'ports-confirm' && (!fresh.active || fresh.reason))
    throw Error('Не удалось проверить UFW. Верните прежние правила.');
  await mutate(op, { ticket }, ctx.node);
  if (ctx !== active()) return;
  toast(op === 'ports-confirm' ? 'Правила сохранены' : 'Прежние правила восстановлены');
  refresh();
}
on('ports-confirm', () => finish('ports-confirm'));
on('ports-cancel', () => finish('ports-cancel'));
on('port-check', () =>
  dialog(
    'Проверить доступ по IP',
    form(
      'port-check',
      html`
        ${field('source', 'IP клиента', '', { required: true, placeholder: '192.0.2.7', maxLength: 45, hint: 'Покажем первое подходящее входящее правило UFW. Сетевой запрос не отправляется.' })}
        <div class="grid2">
          ${field('port', 'Порт', '', { type: 'number', min: 1, max: 65535, required: true })}${select('protocol', 'Протокол', protocols, 'tcp')}
        </div>
        ${field('destination', 'IP сервера', '', { maxLength: 45, hint: 'Заполните, если правило привязано к конкретному адресу сервера.' })}
        <div class="port-detail" id="port-result" role="status"></div>
      `,
      'Проверить',
    ),
  ),
);
onForm('port-check', async ({ source, port, protocol, destination }, form) => {
  const ctx = active();
  $('#port-result').replaceChildren();
  const check = {
    source: source.trim(),
    port: Number(port),
    protocol,
    destination: destination.trim() || null,
  };
  const result = await call('ports', { check }, ctx.signal, ctx.node);
  if (ctx !== active() || !form.isConnected) return;
  const rule = ctx.rules.get(result.rule);
  paint(
    '#port-result',
    html`<b>${verdict[result.decision] || verdict.unknown}</b>
      ${rule ? detail(rule) : !result.rule && result.decision !== 'unknown' ? html`<small>Политика по умолчанию</small>` : ''}
      ${notes(result.warnings)}`,
  );
});
