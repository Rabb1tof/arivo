import {
  $,
  html,
  paint,
  on,
  onChange,
  onForm,
  form,
  field,
  select,
  dialog,
  close,
  button,
  primary,
  heading,
  card,
  empty,
  facts,
  stamp,
  duration,
  toast,
  confirmAction,
} from './components.js';
import { state, panel, go, refresh } from './client.js';
import { instanceState } from './instance-state.js';
import { nodeName } from './targets.js';

const labels = {
  up: 'Доступно',
  down: 'Недоступно',
  unknown: 'Нет измерения',
  waiting: 'Ожидает проверки',
  warning: 'Есть сбой',
  paused: 'Пауза',
};
const name = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const route = (c) =>
  (c.former_observer || name(c.observer)) + ' → ' + (c.former_target || name(c.node));
const url = (s) => s.kind.toUpperCase() + ' · ' + s.host + ':' + s.port;
export const probeStatus = (c) =>
  html`<span
    class="${c.state === 'down' ? 'bad' : ['warning', 'unknown'].includes(c.state) ? 'warn' : c.state === 'up' ? 'good' : 'muted'}"
    >${labels[c.state]}</span
  >`;
const views = new WeakMap();
const request = (c) => ({ node: c.node, id: c.id, observer: c.observer });
const interval = (c) => 'Каждые ' + c.interval + ' мин · порог ' + c.threshold;
function summary(c) {
  const v = c.last;
  return html`<div class="col">
    <b class="break">${url(c.site)}</b>
    <small class="break">${route(c)} · ${c.site.instance}</small>
    <div class="row wrap">
      ${probeStatus(c)}${v ? html`<small>${stamp(v.at)}${v.ok == null ? '' : ' · ' + v.elapsed_ms + ' мс'} · ${v.detail}</small>` : ''}
    </div>
    ${c.interrupted ? html`<small>Есть пропуски измерений. Точная длительность простоя неизвестна.</small>` : c.down_since ? html`<small>Начало инцидента · ${stamp(c.down_since)}</small>` : ''}
  </div>`;
}
export function attention(projects, checks) {
  const trouble = checks.filter((c) => ['down', 'warning', 'unknown'].includes(c.state));
  const affected = projects.filter(
    (p) => instanceState(p) !== 'running' && !trouble.some((c) => c.site.instance === p.id),
  );
  if (!trouble.length && !affected.length) return '';
  return card(
    'Требует внимания',
    html`<div class="col">
      ${trouble
        .slice(0, 4)
        .map(
          (c) =>
            html`<div class="spread wrap">
              ${summary(c)} ${button('diagnose', 'Проверить', { id: c.site.instance })}
            </div>`,
        )}
      ${affected.slice(0, 4).map((p) => html`<div class="spread wrap"><span class="break">${p.id} · ${{ stopped: 'Остановлен', unknown: 'Нет данных', recovery: 'Нужна сверка состояния' }[instanceState(p)]}</span>${button('diagnose', 'Проверить', { id: p.id })}</div>`)}
      ${trouble.length > 4 ? button('go', 'Все проверки', { id: 'availability' }) : ''}
    </div>`,
  );
}
export async function availability(signal, tabs) {
  const node = state.node;
  const { items } = await panel('probe-list', { node }, signal);
  const peers = state.nodes.filter((n) => n.id !== node && n.control);
  let timer;
  return {
    view: html`${tabs}
      <div class="col" id="availability-list">
        ${heading('Доступность · ' + name(node), peers.length ? primary('probe-new', 'Добавить проверку', 'plus') : button('go', 'Подключить сервер', { id: 'nodes', symbol: 'server' }))}
        <p>
          Проверки выполняет другой подключённый сервер. Если он не отвечает, вы увидите пропуск
          измерения. При недоступности самой панели её каналы могут не сработать.
        </p>
        ${
          items.length
            ? items.map((c) =>
                card(
                  c.site.instance,
                  html`<div class="col">
                    ${summary(c)}<small
                      >${interval(c)} · ${c.paused ? 'На паузе' : 'Дальше ' + stamp(c.next)}</small
                    >
                    <div class="actions">
                      ${button('probe-details', 'История', { id: c.id })}
                      ${
                        c.detached
                          ? html`<small class="warn"
                              >Один из серверов отключён. Откройте историю, чтобы удалить
                              проверку.</small
                            >`
                          : html` ${button('probe-check', 'Запустить сейчас', { id: c.id, symbol: 'rotate' })}
                            ${button('probe-toggle', c.paused ? 'Продолжить' : 'Пауза', { id: c.id })}`
                      }
                      ${button('diagnose', 'Почему не работает?', { id: c.site.instance })}
                    </div>
                  </div>`,
                ),
              )
            : empty(
                peers.length
                  ? 'Выберите опубликованный адрес вашего приложения.'
                  : 'Для проверки понадобятся два сервера с управлением. Подключите наблюдателя и выберите узел с приложением.',
              )
        }
      </div>`,
    mount() {
      views.set($('#availability-list'), items);
      if (items.length)
        timer = setInterval(() => {
          if (!document.hidden && !$('#modal').open) refresh();
        }, 60000);
    },
    dispose() {
      clearInterval(timer);
    },
  };
}
const find = (id) => views.get($('#availability-list'))?.find((c) => c.id === id);
on('probe-details', (id, b) => probeHistory(state.node, id, b));
export async function probeHistory(node, id, b, observer) {
  const selected = state.node;
  const { items } = await panel('probe-list', { node, id });
  if (!b.isConnected || state.node !== selected) return;
  const c = items[0];
  if (!c || c.id !== id || c.node !== node || (observer && c.observer !== observer))
    throw Error('Проверка изменилась или уже удалена. Обновите список.');
  dialog(
    'История проверки',
    html`<div class="col" data-probe-history>
      ${summary(c)}
      ${c.detached ? html`<p class="warn">Проверка остановлена. Сервер отключён. История сохранится до удаления проверки. Для другого сервера создайте новую проверку.</p>` : ''}
      ${facts([
        ['Интервал', interval(c)],
        ['Ошибок подряд', c.failures],
        ['Последнее восстановление', c.last_restored ? stamp(c.last_restored) : 'Нет записей'],
        [
          'Последний простой',
          c.last_restored
            ? c.last_interrupted
              ? 'Неизвестен из-за пропусков измерений'
              : duration(c.last_duration)
            : 'Нет записей',
        ],
      ])}
      <div class="actions">
        ${button('probe-remove', 'Удалить проверку', { id, kind: 'danger' })}
      </div>
      ${c.history.map(
        (v) =>
          html`<div class="grant-row">
            <small>${stamp(v.at)} · ${v.ok == null ? 'Нет измерения' : v.elapsed_ms + ' мс'}</small>
            <span class="${v.ok === false ? 'bad' : ''}">${v.detail}</span>
          </div>`,
      )}
    </div>`,
  );
  views.set($('[data-probe-history]'), { c, selected });
}
on('probe-remove', (id) => {
  const { c, selected } = views.get($('[data-probe-history]')) || {};
  if (!c || id !== c.id) return;
  confirmAction(
    'Удалить проверку?',
    url(c.site) +
      ' · ' +
      route(c) +
      ' · история измерений этой проверки удалится. Приложение продолжит работать.',
    'Удалить',
    async () => {
      if (selected !== state.node) throw Error('Сервер изменился. Откройте историю заново.');
      await panel('probe-delete', { ...request(c), confirm: true });
      refresh();
    },
  );
});
on('probe-check', async (id) => {
  const c = find(id);
  const result = await panel('probe-run', request(c));
  toast(result.last?.detail || 'Состояние обновлено');
  refresh();
});
on('probe-toggle', async (id) => {
  const c = find(id);
  await panel('probe-pause', { ...request(c), paused: !c.paused });
  refresh();
});
function extra(f) {
  const site = views.get(f)?.sites[Number(f.elements.site.value)];
  if (!site) return;
  f.elements.code.closest('label').hidden = !['https', 'http'].includes(site.kind);
  f.elements.expected.closest('label').hidden = site.kind !== 'dns';
}
onChange('change-site', (_, el) => extra(el.form));
on('probe-new', async (instance, b) => {
  const node = state.node;
  const peers = state.nodes.filter((n) => n.id !== node && n.control && n.online);
  if (!peers.length) {
    dialog(
      'Нужен наблюдатель',
      html`<div class="col">
        <p>
          Подключите другой сервер с разрешённым управлением или дождитесь его возвращения в сеть.
        </p>
        <div>${button('go', 'Серверы', { id: 'nodes' })}</div>
      </div>`,
    );
    return;
  }
  const list = await panel('probe-options', { node });
  if (!b.isConnected) return;
  const sites = list.sites.filter((s) => !instance || s.instance === instance);
  if (!sites.length)
    throw Error(
      'Нет опубликованных адресов. Укажите домен или публичный порт инстанса. Фоновым процессам без входящих соединений такая проверка не нужна.',
    );
  dialog(
    'Новая проверка · ' + name(node),
    form(
      'add-probe',
      html` ${select(
          'observer',
          'Откуда проверять',
          peers.map((n) => [n.id, nodeName(n)]),
          peers[0].id,
        )}
        ${select(
          'site',
          'Адрес и способ проверки',
          sites.map((s, i) => [i, s.instance + ' · ' + url(s)]),
          0,
          'change-site',
        )}
        ${field('code', 'Ожидаемый код HTTP', '', { placeholder: 'Любой от 200 до 399', type: 'number', min: 100, max: 599 })}
        ${field('expected', 'Ожидаемый публичный IP', '', { placeholder: 'Любой публичный адрес' })}
        <div class="grid2">
          ${select(
            'interval',
            'Интервал',
            [1, 5, 10, 15, 30, 60].map((n) => [n, n + ' мин']),
            5,
          )}
          ${select(
            'threshold',
            'Ошибок подряд',
            [1, 2, 3, 5, 10].map((n) => [n, String(n)]),
            2,
          )}
        </div>
        <small
          >Одно сообщение при сбое и ещё одно после восстановления. Получатели настраиваются в
          «Интеграции → Оповещения → Срочные» на целевом сервере.</small
        >`,
      'Создать проверку',
    ),
  );
  const f = $('[data-form=add-probe]');
  views.set(f, { sites, node });
  extra(f);
});
onForm('add-probe', async (d, f) => {
  const { sites, node } = views.get(f);
  const site = { ...sites[Number(d.site)] };
  if (site.kind === 'dns') site.expected = d.expected.trim() || null;
  if (['https', 'http'].includes(site.kind)) site.code = Number(d.code) || 0;
  await panel('probe-save', {
    node,
    observer: d.observer,
    site,
    interval: Number(d.interval),
    threshold: Number(d.threshold),
  });
  close();
  go('availability');
});
on('diagnose', async (id) => {
  const node = state.node;
  dialog(
    'Диагностика · ' + id,
    html`<p id="diagnosing" role="status">Проверяем состояние приложения, нагрузку и доступ…</p>`,
  );
  const marker = $('#diagnosing');
  let result;
  try {
    result = await panel('diagnose', { node, id });
  } catch (e) {
    if (marker.isConnected)
      dialog(
        'Нет результата',
        html`<div class="col">
          <p>${e.message}</p>
          <small>Проверьте связь с выбранным сервером и версию агента.</small>
          ${button('go', 'Внешние проверки', { id: 'availability' })}
        </div>`,
      );
    return;
  }
  if (!marker.isConnected || state.node !== node) return;
  const badges = { ok: 'Проверено', warning: 'Проверьте', failed: 'Ошибка', unknown: 'Нет данных' };
  const problem =
    result.items.find((r) => r.status === 'failed') ||
    result.items.find((r) => r.status === 'warning');
  const outside = result.probes.some((c) => c.state === 'down');
  const title = problem
    ? problem.area + ' · ' + problem.detail
    : outside
      ? 'Внешняя проверка сообщает о недоступности'
      : 'В выполненных проверках явных сбоев нет';
  dialog(
    'Диагностика · ' + id,
    html`<div class="col">
      <small
        >${name(node)} · ${stamp(result.checked)} ·
        ${result.type === 'worker' ? 'Фоновая служба' : 'Приложение с портом'}</small
      >
      <b>${title}</b>
      ${problem ? html`<p>${problem.next}</p>` : ''}
      ${result.items.map(
        (r) =>
          html`<div class="grant-row">
            <div class="spread wrap">
              <b>${r.area}</b
              ><small
                class="${r.status === 'failed' ? 'bad' : r.status === 'warning' ? 'warn' : r.status === 'ok' ? 'good' : ''}"
                >${badges[r.status]}</small
              >
            </div>
            <small class="break">${r.detail}</small>
            ${r.next && r !== problem ? html`<span>${r.next}</span>` : ''}
          </div>`,
      )}
      ${result.probes.map((c) => html`<div class="grant-row">${summary(c)}</div>`)}
      ${!result.probes.length && result.type !== 'worker' ? html`<small>Измерений с другого сервера нет.</small>` : ''}
      <div class="actions">
        ${button('project-logs', 'Логи приложения', { id })}
        ${button('event-target', 'История инстанса', { id })}
        ${result.access_log ? button('diagnosis-requests', 'Обращения за час', { id: id + '@' + result.checked }) : ''}
        ${result.probes.length ? button('go', 'Доступность', { id: 'availability' }) : result.type !== 'worker' ? button('probe-new', 'Добавить проверку', { id }) : ''}
      </div>
    </div>`,
  );
});
on('diagnosis-requests', (args) => go('requests', 'diagnosis', args));
