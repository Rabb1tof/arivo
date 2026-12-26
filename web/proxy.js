import {
  $,
  html,
  button,
  card,
  heading,
  help,
  on,
  onChange,
  onForm,
  field,
  select,
  form,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  icon,
  facts,
  stamp,
  toggle,
  primary,
} from './components.js';
import { state, call, mutate, refresh, go } from './client.js';
import { nodeName } from './targets.js';
import { parseNames } from './catalog.js';
import { reviewPorts } from './firewall.js';

const engines = {
  caddy: [
    'Caddy',
    'Сайты и API с автоматическим HTTPS. Подходит для большинства серверов.',
    'domains',
  ],
  traefik: [
    'Traefik',
    'Автоматический HTTPS для сайтов и передача TLS по SNI на том же порту 443.',
    'layers',
  ],
  none: [
    'Без прокси',
    'Боты и прямые порты приложений. По умолчанию доступ только с сервера.',
    'terminal',
  ],
};
const engineName = (id) => engines[id]?.[0] || '—';
const permission = (s) => s && (s.local || s.control);
const supported = (s) => s && (s.local || !/^0\.[012]\./.test(s.version));
const blocked = () => new DOMException('Сервер изменился', 'AbortError');
let session;
function current() {
  if (!session || session.node !== state.node || session.signal.aborted) throw blocked();
  return session;
}
function writable() {
  const ctx = current();
  if (!ctx.write) throw Error('Для этого действия нужен доступ к управлению сервером.');
  return ctx;
}

export async function serverProxy(signal, node = state.node) {
  const server = state.nodes.find((n) => n.id === node);
  if (!supported(server)) return null;
  return call('proxy', {}, signal, node);
}
export function disabledProxy() {
  return html`<div class="proxy-callout">
    ${icon('terminal', 22)}
    <div class="grow">
      <div class="row">
        <b>Сервер работает без прокси</b>
        ${help('Порт приложения доступен на localhost сервера. Прямой доступ по IP включается в проекте. Для доменов и автоматического HTTPS нужен Caddy или Traefik.', 'Домены и прямые порты')}
      </div>
    </div>
    ${button('go', 'Выбрать прокси', { id: 'proxy' })}
  </div>`;
}
function pending(ctx) {
  const p = ctx.info.pending;
  if (!p) return '';
  if (p.kind === 'ports')
    return card(
      'Подтвердите изменения сети',
      html`<p>Прежде чем сменить прокси, проверьте доступ к портам.</p>
        ${button('go', 'Проверить порты', { id: 'ports' })}`,
    );
  return html`<section class="card pad col proxy-pending">
    <div class="spread wrap">
      <h2>Проверьте доступ</h2>
      <strong id="proxy-deadline"></strong>
    </div>
    <strong>${engineName(ctx.info.engine)} → ${engineName(ctx.info.trial)}</strong>
    <p>
      Откройте панель и сайты в новой вкладке. Если не подтвердить переход вовремя, сервер сам
      вернёт прежние настройки.
    </p>
    ${
      ctx.control
        ? html`<div class="actions">
            ${button('undo-switch', 'Вернуть прежний режим')}
            ${primary('keep-switch', 'Всё работает, сохранить', 'check')}
          </div>`
        : ''
    }
  </section>`;
}
function routes(ctx) {
  const info = ctx.info;
  return card(
    'Маршруты',
    html`<div class="gateway-stats">
        ${[
          ['Домены', info.sites.filter((r) => !r.host.startsWith(':')).length],
          ['Порты приложений', info.sites.filter((r) => r.host.startsWith(':')).length],
          ['Внешние и TCP', info.routes.length],
        ].map(([label, n]) => html`<div><b>${n}</b><small>${label}</small></div>`)}
      </div>
      <div class="actions">
        ${button('go', 'Домены', { id: 'domains', symbol: 'domains' })}
        ${button('gateway-routes', 'Маршруты', { symbol: 'layers' })}
        ${button('go', 'Порты', { id: 'ports', symbol: 'net' })}
      </div>
      ${
        info.local_ca
          ? html`<div class="proxy-ca">
              ${button('download-proxy-ca', 'Скачать сертификат .test', { symbol: 'download' })}
              <small>Перед добавлением в доверенные центры сверьте отпечаток с сервером.</small>
              <code id="ca-digest" class="break"></code>
            </div>`
          : ''
      }`,
  );
}
export async function proxy(signal) {
  const node = state.node,
    server = state.nodes.find((n) => n.id === node);
  if (!supported(server))
    return {
      view: empty(
        'Обновите агент до версии 0.3.0 или новее.',
        button('go', 'Обновления', { id: 'updates' }),
      ),
    };
  const info = await serverProxy(signal);
  if (signal.aborted) throw blocked();
  if (!info || info.managed === false)
    return { view: empty('Для работы с прокси нужен установленный исполнитель Arivo.') };
  const mode = info.trial || info.engine;
  const control = permission(server);
  const ctx = (session = {
    node,
    info,
    control,
    write: control && !info.pending,
    signal,
    title: nodeName(server),
  });
  let timer;
  const engine = engines[mode];
  const text = info.running
    ? 'Работает'
    : mode === 'none'
      ? 'Выключен'
      : info.warning
        ? 'Требует внимания'
        : 'Запустится при первой публикации';
  return {
    view: html`<div class="col proxy-screen">
      ${pending(ctx)}
      <section class="card pad col gateway-main">
        <div class="spread wrap">
          <div class="row">
            <span class="gateway-symbol">${icon(engine[2], 24)}</span>
            <div class="col tight">
              <small class="break">${ctx.title}</small>
              <h2>${engine[0]} ${info.version ? html`<small>v${info.version}</small>` : ''}</h2>
            </div>
          </div>
          <div class="row">
            <span class="status ${info.running ? '' : 'off'}"><i class="dot"></i>${text}</span
            >${button('reload-proxy', 'Проверить', { symbol: 'rotate' })}
          </div>
        </div>
        ${info.warning ? html`<div class="error">${info.warning}</div>` : ''}
        ${
          info.pinned_version && info.version && info.pinned_version !== info.version
            ? html`<div class="proxy-callout">
                <span
                  >На сервере установлена другая версия. Для новых установок Arivo использует
                  ${engine[0]} v${info.pinned_version}. Обновление панели не заменяет прокси.</span
                >
              </div>`
            : ''
        }
        ${!control ? html`<small>Режим наблюдения. Изменять прокси может только владелец с правом управления сервером.</small>` : ''}
        ${
          info.conflicts.length
            ? html`<div class="proxy-callout">
                <div>
                  <b>Порты обслуживает другая программа</b>
                  <p>${info.conflicts.join(' · ')}</p>
                  <small
                    >Сохраните действующий прокси. В разделе «Домены» откройте настройки маршрута и
                    направьте трафик на указанный адрес с исходным Host.</small
                  >
                </div>
              </div>`
            : ''
        }
      </section>
      <div class="gateway-split">
        ${card(
          'Как принимать запросы',
          html`<div class="proxy-options">
            ${Object.entries(engines).map(
              ([id, [label, hint, symbol]]) =>
                html`<button
                  type="button"
                  class="engine-option"
                  data-action="choose-proxy"
                  data-id="${id}"
                  aria-pressed="${mode === id}"
                  ${mode === id || !ctx.write ? 'disabled' : ''}
                >
                  ${icon(symbol, 20)}<span class="grow"><b>${label}</b><small>${hint}</small></span
                  ><i>${mode === id ? icon('check', 16) : ''}</i>
                </button>`,
            )}
          </div>`,
          '',
          'Нажмите на режим, чтобы увидеть план перехода. После подтверждения веб-домены будут обслуживаться выбранным прокси. Traefik проверяет домен по TCP 443 и сам запрашивает сертификат, когда DNS указывает на этот сервер. В режиме без прокси прямые порты приложений не шифруются и не фильтруются.',
        )}
        <div class="col">
          ${routes(ctx)}
          ${
            info.outcome?.time
              ? card(
                  'Последнее изменение сети',
                  html`<p class="break">${info.outcome.summary}</p>
                    <small>${stamp(info.outcome.time)}</small>`,
                )
              : ''
          }
        </div>
      </div>
    </div>`,
    mount() {
      const el = $('#proxy-deadline');
      if (!el) return;
      const start = Date.now();
      const tick = () => {
        const seconds = Math.max(
          0,
          info.pending.deadline - info.time - Math.floor((Date.now() - start) / 1000),
        );
        el.textContent = seconds
          ? 'До возврата · ' + seconds + ' с'
          : 'Истекло время подтверждения';
        const keep = $('[data-action=keep-switch]');
        if (keep) keep.disabled = !seconds;
        if (!seconds) clearInterval(timer);
      };
      timer = setInterval(tick, 1000);
      tick();
    },
    dispose() {
      clearInterval(timer);
      if (session === ctx) session = null;
    },
  };
}
on('reload-proxy', refresh);
on('gateway-routes', () => go('domains', 'routes'));
on('download-proxy-ca', async () => {
  const ctx = current();
  const { pem, sha256 } = await call('proxy-ca', {}, ctx.signal, ctx.node);
  if (!pem.includes('BEGIN CERTIFICATE') || pem.includes('PRIVATE KEY'))
    throw Error('Некорректный сертификат');
  const link = document.createElement('a');
  link.download = 'arivo-test-ca.crt';
  link.href = URL.createObjectURL(new Blob([pem], { type: 'application/x-pem-file' }));
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 3000);
  $('#ca-digest').textContent = 'SHA-256 · ' + sha256;
});
on('choose-proxy', async (engine) => {
  const ctx = writable();
  const plan = await mutate('proxy-preview', { engine }, ctx.node);
  if (current() !== ctx) return;
  ctx.plan = plan;
  dialog(
    'Смена режима',
    form(
      'switch-proxy',
      html` ${facts([
        ['Сервер', ctx.title],
        ['Сейчас', engineName(plan.from)],
        ['После перехода', engineName(plan.engine)],
        ['Адресов', plan.routes.length],
        ['Локальный сертификат', plan.local_ca ? 'Доверие сохранится' : 'Не используется'],
      ])}
      ${
        plan.routes.length
          ? html`<details>
              <summary>Показать адреса</summary>
              <p class="break">${plan.routes.join(' · ')}</p>
            </details>`
          : ''
      }
      ${
        plan.certificates?.length
          ? html`<details data-certificate-review>
              <summary>Сертификаты сайтов · ${plan.certificates.length}</summary>
              ${facts(plan.certificates.map((c) => [c.host, c.expires ? (c.transfer ? 'Перенос' : 'Уже на месте') + ' · до ' + new Date(c.expires * 1000).toLocaleDateString('ru-RU') + (c.renewal_due ? ' · пора продлить' : '') : 'Не готов']))}
            </details>`
          : ''
      }
      ${plan.certificates?.some((c) => c.transfer) ? html`<div class="row"><small>Для продления перенесённых сертификатов нужен TCP 80.</small>${help('Во время продления сайт продолжает использовать действующий сертификат. Проверьте доступность TCP 80 в UFW и у провайдера.', 'Продление сертификатов')}</div>` : ''}
      ${
        plan.blockers.length
          ? html`<div role="status" class="proxy-callout col">
              <b>Переход пока недоступен</b
              >${plan.blockers.map((reason) => html`<span class="break">${reason}</span>`)}
              <div class="actions">
                ${button('gateway-routes', 'Проверить маршруты')}${button('close', 'Закрыть')}
              </div>
            </div>`
          : html`<p>
                ${plan.restart ? 'Перед переключением Arivo проверит новый прокси и сохранит копию настроек. Открытые соединения могут оборваться.' : 'Прокси запустится только когда понадобится сайту. Приложения не будут пересозданы.'}
              </p>
              <p>
                Проверьте доступ после перехода. Без подтверждения сервер вернёт прежний режим через
                150 секунд.
              </p>
              <label class="row"
                ><input type="checkbox" name="ack" required />Понимаю последствия
                переключения</label
              >`
      }`,
      plan.blockers.length ? '' : 'Переключить на «' + engineName(engine) + '»',
    ),
  );
});
onForm('switch-proxy', async (data, f) => {
  const ctx = writable();
  const plan = ctx.plan;
  if (!data.ack || !plan || plan.blockers.length) return;
  const btn = f.querySelector('button[type=submit]');
  btn.disabled = true;
  btn.textContent = 'Проверяем и переключаем…';
  try {
    await mutate(
      'proxy-apply',
      { engine: plan.engine, key: plan.key, acknowledged: true },
      ctx.node,
    );
    if (!ctx.signal.aborted) {
      close();
      refresh();
    }
  } catch (e) {
    if (e instanceof TypeError) {
      toast('Связь прервана. Откройте настройки прокси после восстановления соединения.');
      if (!ctx.signal.aborted) refresh();
    } else throw e;
  } finally {
    btn.disabled = false;
    btn.textContent = 'Переключить';
  }
});
for (const [action, commit] of [
  ['keep-switch', true],
  ['undo-switch', false],
]) {
  on(action, async () => {
    const ctx = current();
    if (!ctx.control || ctx.info.pending?.kind !== 'proxy') return;
    const ticket = ctx.info.pending.ticket;
    const fresh = await serverProxy(ctx.signal, ctx.node);
    if (fresh.pending?.ticket !== ticket) {
      refresh();
      throw Error('Состояние уже изменилось');
    }
    const r = await mutate(commit ? 'proxy-confirm' : 'proxy-cancel', { ticket }, ctx.node);
    if (ctx.signal.aborted) return;
    toast(r.summary);
    refresh();
  });
}

let routesSession;
function routeContext() {
  const c = routesSession;
  if (
    !c ||
    state.route !== 'domains' ||
    state.id !== 'routes' ||
    state.node !== c.node ||
    c.signal.aborted
  )
    throw blocked();
  return c;
}
export function routeCards(info, projects, free, signal) {
  if (!info || info.managed === false)
    return empty(
      'Для управления маршрутами обновите исполнитель на выбранном сервере до 0.3.0 или новее.',
    );
  if (info.engine === 'none') return disabledProxy();
  const server = state.nodes.find((n) => n.id === state.node);
  const canEdit = permission(server) && !info.pending;
  routesSession = { info, node: state.node, projects, signal, free, canEdit };
  return html`<div class="col route-cards">
    ${heading(
      'Дополнительные маршруты',
      canEdit
        ? html`<div class="actions">
            ${button('new-route', 'Внешний сервис', { id: 'http', symbol: 'plus' })}
            ${button('new-route', 'TCP по SNI', { id: 'tcp', symbol: 'layers', kind: info.engine === 'traefik' ? 'primary' : '' })}
          </div>`
        : '',
      'Здесь можно подключить к домену внешний сервис с разрешённым управлением или передать TLS на приложение без расшифровки.',
    )}
    <div class="proxy-callout">
      ${icon('server', 20)}
      <div class="grow">
        <b class="break">${nodeName(server)} · ${engineName(info.engine)}</b>
        <small
          >${!permission(server) ? 'Только наблюдение.' : info.pending ? 'Сначала завершите изменение настроек сети.' : info.engine === 'caddy' ? 'Для передачи TCP по SNI нужен Traefik.' : 'Сайты и TLS-сервисы могут использовать общий порт 443 с разными именами.'}</small
        >
      </div>
      ${button('go', 'Прокси', { id: 'proxy', symbol: 'settings' })}
    </div>
    ${
      info.routes.length
        ? html`<section class="card pad">
            ${info.routes.map((route) => {
              const live = route.enabled && route.reachable;
              return html`<article class="extra-route" data-rule="${route.host}">
                <div class="grow break">
                  <strong>${route.host}</strong>
                  <small
                    >${route.kind === 'tcp' ? 'TCP · SNI' : 'HTTPS'} → ${route.target} ·
                    ${route.port}</small
                  >
                  <small role="status"></small>
                </div>
                <div class="actions">
                  <span class="status ${live ? '' : 'off'}"
                    ><i class="dot"></i
                    >${live ? 'Включён' : route.enabled ? 'Цель недоступна' : 'Отключён'}</span
                  >
                  ${
                    canEdit
                      ? html`${button('inspect-route', 'Проверить', { id: route.host })}
                        ${button('edit-route', 'Изменить', { id: route.host })}
                        ${button('toggle-route', route.enabled ? 'Отключить' : 'Включить', { id: route.host })}
                        ${button('delete-route', 'Удалить', { kind: 'danger', id: route.host })}`
                      : ''
                  }
                </div>
              </article>`;
            })}
          </section>`
        : empty('Дополнительных маршрутов пока нет. Для обычного сайта выберите «Приложения».')
    }
  </div>`;
}
function routeDetail(host) {
  const ctx = routeContext();
  if (!ctx.canEdit) throw Error('Для этого сервера доступен только просмотр.');
  const route = ctx.info.routes.find((r) => r.host === host);
  if (host && !route) throw Error('Маршрут изменился. Обновите список.');
  return { route, ctx };
}

async function editor(host, kind) {
  const { ctx, route } = routeDetail(host);
  const tcp = (route?.kind || kind) === 'tcp';
  if (tcp && ctx.info.engine !== 'traefik') {
    dialog(
      'Для TCP по SNI нужен Traefik',
      html`<div class="col">
        <p>
          Для сайтов на Caddy доступен HTTPS. Чтобы делить TCP 443 с отдельной службой, выберите
          Traefik на этом сервере.
        </p>
        <div class="actions">
          ${button('close', 'Закрыть')}${primary('go', 'Настроить прокси', 'settings', 'proxy')}
        </div>
      </div>`,
    );
    return;
  }
  const services = await call('services', {}, ctx.signal, ctx.node);
  if (routeContext() !== ctx) return;
  const targets = (services.items || [])
    .filter((s) => s.manage && !s.managed_by && s.running)
    .map((s) => [s.id, s.name + ' · ' + s.kind]);
  if (tcp)
    for (const p of ctx.projects) {
      const ports = routePorts(p);
      if (ports.length && p.runtime.running) targets.push([p.id, p.id + ' · ' + ports.join(', ')]);
    }
  if (!targets.length) {
    dialog(
      'Выберите доступный сервис',
      html`<div class="col">
        <p>
          Разрешите управление в меню работающей службы или контейнера.
          ${tcp ? 'Подойдёт также инстанс с указанным внутренним портом.' : ''}
        </p>
        <div class="actions">${primary('go', 'Открыть сервисы', 'layers', 'services')}</div>
      </div>`,
    );
    return;
  }
  const target = route?.target || targets[0][0];
  const port = route?.port || routePorts(ctx.projects.find((p) => p.id === target))[0] || '';
  dialog(
    tcp ? 'TCP с передачей TLS по SNI' : 'Домен для внешнего сервиса',
    form(
      'save-route',
      html`
        ${ctx.free.length ? select('saved_domain', 'Свободные домены', [['', 'Ввести имя вручную'], ...ctx.free.map((value) => [value, value])], '', 'route-domain') : ''}
        ${field('host', tcp ? 'Имя SNI' : 'Домен', host, { required: true, maxLength: 253, hint: tcp ? 'Клиент может подключаться к IP, но в начале соединения должен указать именно это имя SNI. Для двух целей нужны разные имена. Прокси передаст TLS без расшифровки. Сертификат предоставляет сам сервис.' : 'Запросы с HTTPS-домена пойдут на внутренний HTTP-порт сервиса. Выпуск сертификата начнётся автоматически после привязки.', placeholder: tcp ? 'stream.example.org' : 'app.example.org' })}
        ${select('target', 'Сервис', targets, target, 'route-target')}
        ${field('port', 'Внутренний порт', port, { type: 'number', min: 1, max: 65535, required: true, placeholder: '8080', hint: 'Открывать порт наружу не нужно. ' + (tcp ? 'Журнал сервиса увидит соединение от прокси. Для этого имени Arivo не выпускает сертификат.' : 'В Docker укажите EXPOSE или expose. Служба systemd должна слушать 127.0.0.1.') })}
        ${toggle('enabled', 'Включить маршрут', route?.enabled ?? true)}
      `,
      'Сохранить маршрут',
      host,
    ),
  );
  ctx.edit = { kind: tcp ? 'tcp' : 'http', previous: host };
}
on('new-route', (kind) => editor('', kind));
function routePorts(p) {
  if (!p || p.template === 'adminer') return [];
  return [
    ...(p.template !== '3x-ui' && p.port ? [p.port] : []),
    ...Object.keys(p.runtime.tcp_targets || {}),
  ];
}
on('edit-route', (host) => editor(host));
onChange('route-domain', (v, el) => {
  if (v) el.form.elements.host.value = v;
});
onChange('route-target', (id, el) => {
  const p = routeContext().projects.find((p) => p.id === id);
  el.form.elements.port.value = routePorts(p)[0] || '';
});
async function saveBinding(ctx, v) {
  const result = await mutate('route-save', v, ctx.node);
  if (ctx.signal.aborted) return;
  if (v.enabled && (v.kind === 'tcp' || !v.host.endsWith('.test')))
    await reviewPorts('@' + v.kind + ':' + v.target, ctx.node);
  if (!ctx.signal.aborted) {
    toast(result.summary);
    close();
    refresh();
  }
}
onForm('save-route', async (data, f) => {
  const { ctx } = routeDetail(f.dataset.id);
  const names = parseNames(data.host);
  if (names.length !== 1) throw Error('Укажите одно полное имя.');
  await saveBinding(ctx, {
    ...ctx.edit,
    host: names[0],
    target: data.target,
    port: Number(data.port),
    enabled: !!data.enabled,
  });
});
on('inspect-route', async (host, el) => {
  const { ctx } = routeDetail(host);
  const info = await mutate('route-check', { host }, ctx.node);
  if (!el.isConnected) return;
  const line = el.closest('article').querySelector('[role=status]');
  line.textContent = info.reachable
    ? 'Сервис принимает соединения на этом порту'
    : info.reason || 'Не удалось подключиться к сервису';
  line.className = info.reachable ? 'good' : 'bad';
});
on('toggle-route', (host) => {
  const { ctx, route } = routeDetail(host);
  const { kind, target, port, enabled } = route;
  if (!enabled && kind === 'tcp' && ctx.info.engine !== 'traefik') return editor(host);
  confirmAction(
    enabled ? 'Отключить маршрут?' : 'Включить маршрут?',
    host + ' → ' + target + ' · ' + port,
    enabled ? 'Отключить' : 'Включить',
    () => saveBinding(ctx, { kind, target, port, host, previous: host, enabled: !enabled }),
    enabled ? 'danger' : 'primary',
  );
});
on('delete-route', (host) => {
  const { ctx } = routeDetail(host);
  confirmAction(
    'Удалить маршрут?',
    host + ' · Сервис и его данные сохранятся.',
    'Удалить',
    async () => {
      const r = await mutate('route-delete', { host }, ctx.node);
      if (!ctx.signal.aborted) {
        toast(r.summary);
        refresh();
      }
    },
  );
});
