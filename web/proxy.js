import { dateTime } from './format.js';
import { phrase, joinText } from './language.js';
import {
  $,
  html,
  paint,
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
import {
  state,
  call,
  mutate,
  refresh,
  go,
  requestId,
  proxyTransition,
  rememberProxyTransition,
} from './client.js';
import { nodeName } from './targets.js';
import { accessIssue, accessNote } from './server-access.js';
import { domainPolicy } from './domain-policy.js';
import { confirmDetach, parseNames } from './catalog.js';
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
            ${!ctx.limit && canConfirm(ctx.info) ? primary('keep-switch', 'Всё работает, сохранить', 'check') : ''}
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
              <div class="row">
                <small>Отпечаток сертификата</small
                >${help('Перед добавлением в доверенные центры сверьте отпечаток с сервером.', 'Как проверить сертификат')}
              </div>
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
  const ctx = {
    node,
    signal,
    control: permission(server),
    limit: accessIssue('network', { node: server }),
    title: nodeName(server),
    local: node === 'local',
  };
  return {
    view: html`<div class="col proxy-screen"></div>`,
    mount() {
      session = ctx;
      ctx.root = $('.proxy-screen');
      document.addEventListener(
        'visibilitychange',
        () => {
          if (
            !document.hidden &&
            ctx.info?.pending?.kind === 'proxy' &&
            !ctx.job &&
            session === ctx
          )
            void inspect(ctx, start(ctx, {}));
        },
        { signal },
      );
      const marker = proxyTransition(node);
      const job = start(ctx, marker ? { ...marker, restored: true } : {});
      void inspect(ctx, job);
    },
    dispose() {
      stop(ctx);
      if (session === ctx) session = null;
    },
  };
}
function dashboard(ctx) {
  const { info, control } = ctx;
  const mode = info.trial || info.engine;
  const engine = engines[mode];
  const text = info.running
    ? 'Работает'
    : mode === 'none'
      ? 'Выключен'
      : info.warning
        ? 'Требует внимания'
        : 'Запустится при первой публикации';
  return html`${pending(ctx)}
    <section class="card pad col gateway-main">
      <div class="spread wrap">
        <div class="row">
          <span class="gateway-symbol">${icon(engine[2], 24)}</span>
          <div class="col tight">
            <small class="break">${ctx.title}</small>
            <h2>
              ${engine[0]}
              ${mode !== 'none' && info.version ? html`<small>на сервере · v${info.version}</small>` : ''}
            </h2>
          </div>
        </div>
        <div class="row">
          <span class="status ${info.running ? '' : 'off'}"><i class="dot"></i>${text}</span
          >${button('reload-proxy', 'Проверить', { symbol: 'rotate' })}
        </div>
      </div>
      ${info.warning ? html`<div class="error">${info.warning}</div>` : ''}
      ${
        mode !== 'none' && info.pinned_version && info.pinned_version !== info.version
          ? html`<div class="proxy-callout">
              <span
                >${info.version ? '' : 'Версия на сервере не определена. '}Версия для установки
                через Arivo · ${engine[0]} v${info.pinned_version}</span
              >
              ${help('Arivo сверяет архив этой версии с контрольной суммой. После обновления панели действующий прокси сохраняется. Перед заменой проверьте маршруты и сертификаты.', 'Версия прокси')}
            </div>`
          : ''
      }
      ${!control ? html`<small>Режим наблюдения. Изменять прокси может только владелец с правом управления сервером.</small>` : accessNote(ctx.limit, { open: !!info.pending })}
      ${
        info.conflicts.length
          ? html`<div class="proxy-callout">
              <div>
                <div class="row">
                  <b>Порты обслуживает другая программа</b>
                  ${help('Сохраните действующий прокси. В разделе «Домены» откройте настройки маршрута и направьте трафик на указанный адрес с исходным Host.', 'Как использовать внешний прокси')}
                </div>
                <p>${info.conflicts.join(' · ')}</p>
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
              html`<div class="row proxy-option">
                <button
                  type="button"
                  class="engine-option"
                  data-action="choose-proxy"
                  data-id="${id}"
                  aria-pressed="${mode === id}"
                  ${mode === id || !ctx.write ? 'disabled' : ''}
                >
                  ${icon(symbol, 20)}<span class="grow"><b>${label}</b></span
                  ><i>${mode === id ? icon('check', 16) : ''}</i></button
                >${help(hint, 'Подсказка · ' + label)}
              </div>`,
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
    </div>`;
}
function canConfirm(info) {
  const t = info.transition;
  return (
    info.pending?.kind === 'proxy' &&
    !!info.trial &&
    !info.warning &&
    t?.state !== 'running' &&
    !(
      t?.state === 'failed' &&
      t.action === 'proxy-apply' &&
      t.engine === info.trial &&
      (!info.pending.verified_request || info.pending.verified_request === t.request_id)
    )
  );
}
function active(ctx, job) {
  return session === ctx && state.node === ctx.node && !ctx.signal.aborted && ctx.job === job;
}
function stop(ctx) {
  clearTimeout(ctx.poll);
  clearInterval(ctx.tick);
  ctx.job = null;
}
function notice(job, phase, message = '') {
  const error = phase === 'failed' || phase === 'timeout';
  const title =
    phase === 'reconnecting'
      ? 'Восстанавливаем связь с панелью…'
      : phase === 'rollback'
        ? 'Проверяем автоматический возврат…'
        : phase === 'timeout'
          ? 'Сервер пока не подтвердил результат'
          : phase === 'failed'
            ? 'Не удалось завершить операцию'
            : job.action === 'proxy-cancel'
              ? 'Возвращаем прежний режим…'
              : job.action === 'proxy-confirm'
                ? 'Проверяем и сохраняем…'
                : job.action === 'proxy-apply'
                  ? 'Проверяем и переключаем прокси…'
                  : 'Проверяем состояние прокси…';
  return html`<section
    class="card pad col proxy-transition"
    data-state="${phase}"
    data-action-name="${job.action || ''}"
    role="${error ? 'alert' : 'status'}"
  >
    <div class="row">
      ${error ? icon('alerts') : html`<i class="task-ring" aria-hidden="true"></i>`}
      <h2>${title}</h2>
      ${error || !job.action ? '' : help('Переход выполняется на сервере. Панель проверяет состояние и не отправляет команду повторно.', 'Как проходит переключение')}
    </div>
    ${job.engine ? html`<strong>${job.title} · ${engineName(job.engine)}</strong>` : ''}
    ${message ? html`<p class="break">${message}</p>` : ''}
    ${phase === 'timeout' ? html`<div>${button('reload-proxy', 'Проверить ещё раз', { symbol: 'rotate' })}</div>` : ''}
  </section>`;
}
function progress(ctx, job, phase) {
  if (job.phase === phase) return;
  job.phase = phase;
  paint(ctx.root, notice(job, phase));
}
function start(ctx, draft) {
  stop(ctx);
  ctx.write = false;
  const job = (ctx.job = {
    started: Date.now(),
    ...draft,
    title: ctx.title,
    attempt: 0,
    since: performance.now(),
  });
  const pending = ctx.root.querySelector('.proxy-pending');
  if (pending && job.action === 'proxy-confirm') {
    pending.querySelectorAll('button').forEach((button) => (button.disabled = true));
    pending.querySelector('#proxy-deadline').textContent = 'Проверяем и сохраняем…';
  } else progress(ctx, job, job.expired ? 'rollback' : job.action ? 'running' : 'loading');
  return job;
}
function show(ctx, job, info, error = '') {
  stop(ctx);
  const trial = info?.pending?.kind === 'proxy';
  if (ctx.local && (!trial || error || job.action !== 'proxy-apply'))
    rememberProxyTransition(ctx.node, null);
  if (!info || info.managed === false) {
    paint(
      ctx.root,
      empty(
        error || 'Для работы с прокси нужен установленный исполнитель Arivo.',
        error ? button('reload-proxy', 'Проверить ещё раз') : '',
      ),
    );
    return;
  }
  ctx.info = {
    ...info,
    sites: info.sites || [],
    routes: info.routes || [],
    conflicts: info.conflicts || [],
  };
  ctx.write = ctx.control && !ctx.limit && !info.pending;
  paint(ctx.root, html`${error ? notice(job, 'failed', error) : ''}${dashboard(ctx)}`);
  if (!trial) return;
  // Use the server's clock even when the browser's clock differs. Recompute
  // from elapsed time so a suspended tab cannot extend the confirmation.
  const until = performance.now() + (info.pending.deadline - info.time) * 1000;
  const deadline = $('#proxy-deadline');
  const tick = () => {
    const seconds = Math.max(0, Math.ceil((until - performance.now()) / 1000));
    if (seconds) deadline.textContent = 'До возврата · ' + seconds + ' с';
    else {
      const rollback = start(ctx, {
        action: 'proxy-cancel',
        engine: info.engine,
        expired: info.pending.ticket,
      });
      void inspect(ctx, rollback);
    }
  };
  ctx.tick = setInterval(tick, 1000);
  tick();
}
async function probe(ctx) {
  const timeout = AbortSignal.timeout(ctx.local ? 5000 : 15000);
  const info = await serverProxy(
    AbortSignal.any ? AbortSignal.any([ctx.signal, timeout]) : timeout,
    ctx.node,
  );
  // An intermediate listener may answer with a success status and no useful
  // state. Do not lose the tab's operation id or stop polling on that response.
  if (info?.managed === false) return info;
  if (
    !Object.hasOwn(engines, info?.engine) ||
    (info.trial && !Object.hasOwn(engines, info.trial)) ||
    (info.pending?.kind === 'proxy' &&
      (!info.pending.ticket ||
        !Number.isFinite(info.time) ||
        !Number.isFinite(info.pending.deadline))) ||
    (info.transition && !['running', 'failed', 'done'].includes(info.transition.state)) ||
    ['sites', 'routes', 'conflicts'].some(
      (key) => info[key] != null && !Array.isArray(info[key]),
    ) ||
    info.sites?.some((site) => typeof site?.host !== 'string')
  )
    throw Error('Прокси пока не вернул состояние');
  return info;
}
// A temporary 404/502 from the front proxy is not an API refusal.
function rejected(e) {
  return e.apiError && e.status >= 400 && e.status < 500 && e.status !== 408 && e.status !== 429;
}
function retry(ctx, job, phase) {
  if (
    job.attempt >= 60 ||
    performance.now() - job.since >= (job.expired ? 60000 : job.action ? 240000 : 20000)
  ) {
    stop(ctx);
    if (ctx.local) rememberProxyTransition(ctx.node, null);
    paint(
      ctx.root,
      notice(
        job,
        'timeout',
        'Не удалось получить состояние прокси. Повторите проверку, когда связь восстановится.',
      ),
    );
    return;
  }
  progress(ctx, job, phase);
  const delay = Math.min(5000, 600 * 1.5 ** job.attempt++);
  ctx.poll = setTimeout(() => inspect(ctx, job), delay);
}
// Only this read is retried. A server may finish a switch after its HTTP
// response was lost, or after the tab initiating it has been reloaded.
async function inspect(ctx, job) {
  if (!active(ctx, job)) return;
  let info;
  try {
    info = await probe(ctx);
  } catch (e) {
    if (!active(ctx, job)) return;
    if (rejected(e)) return show(ctx, job, null, e.message);
    return retry(ctx, job, 'reconnecting');
  }
  if (!active(ctx, job)) return;
  if (!info || info.managed === false) return show(ctx, job, info);
  const t = info.transition;
  const trial = info.pending?.kind === 'proxy';
  if (trial && info.pending.deadline <= info.time) {
    if (!job.expired) {
      job.since = performance.now();
      job.attempt = 0;
      job.expired = info.pending.ticket;
    }
    return retry(ctx, job, 'rollback');
  }
  if (t?.state === 'running') {
    if (!job.action || (job.restored && t.request_id !== job.request_id)) {
      Object.assign(job, { action: t.action, request_id: t.request_id, engine: t.engine });
      if (ctx.local) rememberProxyTransition(ctx.node, job);
    }
    return retry(ctx, job, job.expired ? 'rollback' : 'running');
  }
  const matches = t && t.request_id === job.request_id && t.action === job.action;
  if (job.error || (matches && t.state === 'failed'))
    return show(ctx, job, info, job.error || t.error || 'Сервер отклонил изменение прокси.');
  if (job.sending && !matches) return retry(ctx, job, 'running');
  // The transition and the proxy inventory can be sampled on opposite
  // sides of a commit. Confirm that snapshot once before leaving progress.
  if (matches && t.state === 'done' && trial !== (job.action === 'proxy-apply') && !job.rechecked) {
    job.rechecked = true;
    return retry(ctx, job, 'running');
  }
  if (!job.expired && job.action && !job.sync && !matches) {
    // On F5 the first read can overtake the keepalive POST. Ignore the
    // previous transition (including its error) while awaiting our own id.
    const settled =
      job.action === 'proxy-apply'
        ? trial &&
          info.trial === job.engine &&
          (!t || info.pending.verified_request === job.request_id)
        : !trial;
    if (!settled) {
      if (performance.now() - job.since < 15000) return retry(ctx, job, 'reconnecting');
      return show(
        ctx,
        job,
        info,
        'Сервер не подтвердил получение команды. Проверьте текущий режим.',
      );
    }
  }
  show(ctx, job, info);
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
  const plan = await mutate('proxy-preview', { engine }, ctx.node, {
    signal: AbortSignal.timeout(25000),
  });
  if (current() !== ctx || !ctx.write) return;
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
              ${facts(plan.certificates.map((c) => [c.host, c.expires ? joinText(phrase(c.transfer ? 'certificate.transfer_end' : 'certificate.existing_end', { date: dateTime(c.expires, { day: 'numeric', month: 'numeric', year: 'numeric' }) }), c.renewal_due ? joinText(' · ', phrase('certificate.renew_soon')) : '') : 'Не готов']))}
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
  if (!f.isConnected || !data.ack || !plan || plan.blockers.length) return;
  ctx.plan = null;
  close();
  await change(
    ctx,
    'proxy-apply',
    { engine: plan.engine, key: plan.key, acknowledged: true },
    plan.engine,
  );
});
for (const [button, action] of [
  ['keep-switch', 'proxy-confirm'],
  ['undo-switch', 'proxy-cancel'],
]) {
  on(button, async () => {
    const ctx = current();
    if (
      ctx.job ||
      !ctx.control ||
      ctx.info.pending?.kind !== 'proxy' ||
      (ctx.limit && action === 'proxy-confirm')
    )
      return;
    await change(
      ctx,
      action,
      { ticket: ctx.info.pending.ticket },
      action === 'proxy-confirm' ? ctx.info.trial : ctx.info.engine,
    );
  });
}

async function change(ctx, action, data, engine) {
  const job = start(ctx, { action, engine, request_id: requestId() });
  const background = ctx.local && action !== 'proxy-confirm';
  if (action === 'proxy-confirm') {
    let fresh;
    try {
      fresh = await probe(ctx);
    } catch {
      if (active(ctx, job)) {
        job.error = 'Связь не проверена. Сохранение не отправлено.';
        progress(ctx, job, 'reconnecting');
        await inspect(ctx, job);
      }
      return;
    }
    if (!active(ctx, job)) return;
    if (
      fresh?.transition?.state === 'running' ||
      fresh?.pending?.ticket !== data.ticket ||
      fresh.trial !== engine ||
      !canConfirm(fresh) ||
      fresh.pending.deadline <= fresh.time
    ) {
      await inspect(ctx, start(ctx, {}));
      return;
    }
  }
  if (ctx.local) rememberProxyTransition(ctx.node, job);
  // The old proxy can hold the initiating response while draining. The
  // status read must be able to finish even if that response never arrives.
  if (background) {
    job.sending = true;
    ctx.poll = setTimeout(() => {
      job.polling = true;
      void inspect(ctx, job);
    }, 900);
  }
  try {
    const result = await mutate(
      action,
      background ? { ...data, background: true } : data,
      ctx.node,
      {
        requestId: job.request_id,
        keepalive: background,
        signal: AbortSignal.timeout(background ? 6000 : ctx.local ? 45000 : 120000),
      },
    );
    if (!active(ctx, job)) return;
    job.sync = !result.accepted;
    if (result.accepted && result.request_id !== job.request_id)
      job.error = 'Сервер подтвердил другую операцию. Проверьте текущий режим.';
    if (result.summary) toast(result.summary);
  } catch (e) {
    if (!active(ctx, job)) return;
    if (rejected(e)) job.error = e.message;
    else progress(ctx, job, 'reconnecting');
  }
  job.sending = false;
  if (!job.polling) {
    clearTimeout(ctx.poll);
    await inspect(ctx, job);
  }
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
  const limit = accessIssue('network', {
    node: server,
    busy:
      info.pending || info.transition?.state === 'running'
        ? 'Дождитесь завершения смены сетевых настроек или верните прежний режим.'
        : '',
  });
  const canEdit = permission(server) && !limit;
  routesSession = { info, node: state.node, projects, signal, free, canEdit };
  return html`<div class="col route-cards">
    ${accessNote(limit)}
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
                        ${button('delete-route', 'Отвязать', { id: route.host, title: 'Отвязать ' + route.host })}`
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
      if (/^(docker|systemd):/.test(p.id)) continue;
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
  if (!p || p.runtime.publication_pending) return [];
  const rules = domainPolicy(p);
  if (rules.local || rules.single) return [];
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
on('delete-route', (host, source) => {
  const { ctx, route } = routeDetail(host);
  const { kind, target, port, enabled } = route;
  const expected = { kind, target, port, enabled };
  confirmDetach({
    source,
    host,
    target: target + ' · ' + port,
    detail: html`<span
      >Будет удалён
      ${enabled ? '' : 'отключённый '}${kind === 'tcp' ? 'маршрут TCP по SNI' : 'HTTPS-маршрут'}.
      Сервис останется на сервере.</span
    >`,
    async check(node) {
      const current = await serverProxy(ctx.signal, node);
      if (current?.pending || current?.transition?.state === 'running')
        throw Error('Сначала завершите изменение настроек сети.');
      const rule = current?.routes?.find((r) => r.host === host);
      if (!rule || Object.keys(expected).some((key) => rule[key] !== expected[key]))
        throw Error('Маршрут изменился. Обновите список и проверьте назначение.');
    },
    detach: (node) => mutate('route-delete', { host, expected }, node),
  });
});
