import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  icon,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  stamp,
  status,
  facts,
  help,
} from './components.js';
import { state, panel, mutate, refresh, go } from './client.js';

let data;
function newer(a, b) {
  const A = (a || '').split('.').map(Number),
    B = (b || '').split('.').map(Number);
  for (let i = 0; i < 3; i++) {
    if (A[i] !== B[i]) return A[i] > B[i];
  }
  return false;
}
const name = (n) => (n.local ? 'Панель и локальный агент' : n.name);
const labels = {
  done: 'Готово',
  applying: 'Обновление',
  waiting: 'В очереди',
  failed: 'Ошибка',
  unknown: 'Нет подтверждения',
  reverted: 'Возврат к прежней версии',
  switching: 'Перезапуск',
  queued: 'Задание принято',
};
export async function updates(signal) {
  const r = (data = await panel('release', {}, signal)),
    release = r.release;
  const needsHub = newer(release.available, release.current);
  const steps = r.plan?.steps || [];
  const pending = steps.some((s) => s.state === 'applying') || steps[0]?.state === 'waiting';
  const failed = steps.find((s) => ['failed', 'unknown', 'reverted'].includes(s.state));
  const parts = r.nodes.map((n) => {
    const allowed = n.online && n.updates && newer(release.available, n.version);
    const reason = !n.online
      ? 'Нет связи'
      : !n.control
        ? 'Только наблюдение'
        : !n.updates
          ? 'Обновления запрещены'
          : allowed
            ? 'Доступна ' + release.available
            : release.configured
              ? 'Текущая версия'
              : 'Локальная сборка';
    return html`<label class="list-row"
      ><input
        type="checkbox"
        class="switch"
        name="target"
        value="${n.id}"
        ${allowed ? 'checked' : ''}
        ${!allowed || pending || (n.local && needsHub) ? 'disabled' : ''}
      />
      <div class="grow">
        <b>${n.name || n.snapshot?.host?.name || 'Arivo'}</b>
        <div class="subtle">${name(n)}</div>
      </div>
      <code>${n.version || '—'}</code
      ><span class="${allowed ? 'good' : 'muted'}">${reason}</span></label
    >`;
  });
  const result = html`${heading('Arivo ' + release.current, button('check-release', 'Проверить сейчас', { symbol: 'rotate', disabled: !release.configured || pending }))}
    <section class="card pad col">
      <div class="spread wrap">
        <div class="row">
          <img alt="" src="/panel.svg" width="46" />
          <div class="grow">
            <h2>
              ${release.available ? 'Доступный выпуск · ' + release.available : 'Канал релизов'}
            </h2>
            <small
              >${release.checked ? 'Проверено ' + stamp(release.checked) : release.configured ? 'Подключён' : 'Для обновления установите подписанный пакет'}</small
            >
          </div>
        </div>
        ${toggle('daily', 'Проверять раз в сутки', r.checks, 'update-checks')}
      </div>
      ${release.last?.message ? html`<p>${release.last.message}</p>` : ''}
      ${release.rollback ? html`<div>${button('rollback-panel', 'Вернуть предыдущую версию', { symbol: 'events', disabled: pending })}</div>` : ''}
    </section>
    ${card(
      'Компоненты',
      html`<div>${parts}</div>
        <div class="spread wrap">
          <small>Сначала панель, затем агенты по одному</small>
          ${button('plan-release', 'Просмотреть план', { kind: 'primary', disabled: pending || !release.configured || !r.nodes.some((n) => n.online && n.updates && newer(release.available, n.version)) })}
        </div>`,
    )}
    ${
      steps.length
        ? card(
            'Обновление до ' + r.plan.version,
            html`<div>
                ${steps.map(
                  (s) =>
                    html`<div class="list-row">
                      <div class="grow">
                        <b>${s.name}</b>
                        <div class="subtle">${s.message}</div>
                      </div>
                      <span class="${s.state === 'done' ? 'good' : 'gold'}"
                        >${labels[s.state]}</span
                      >
                    </div>`,
                )}
              </div>
              ${failed ? html`<div class="actions end">${primary('retry-upgrade', 'Продолжить с этого узла', 'rotate')}</div>` : ''}`,
          )
        : ''
    }`;
  let timer;
  return {
    view: result,
    mount() {
      if (pending)
        timer = setTimeout(() => {
          if (!$('#modal').open) refresh();
        }, 5500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
onChange('update-checks', (_, el) => panel('update-checks', { enabled: el.checked }));
on('check-release', async () => {
  await panel('check-release');
  refresh();
});
on('plan-release', () => {
  const ids = [...document.querySelectorAll('input[name=target]:checked')].map((el) => el.value);
  const names = data.nodes.filter((v) => ids.includes(v.id)).map(name);
  if (!ids.length) throw Error('Выберите узлы для обновления');
  const version = data.release.available;
  confirmAction(
    'Обновить до ' + version + '?',
    names.join(' → ') +
      '. После проверки подписи служба временно перезапустится. Проекты продолжат работать. При сбое очередь остановится.',
    'Установить',
    async () => {
      await panel('start-release', { ids, version });
      refresh();
    },
  );
});
on('retry-upgrade', async () => {
  await panel('retry-release');
  refresh();
});
on('rollback-panel', () =>
  confirmAction(
    'Вернуть предыдущую версию?',
    'Будет восстановлена и соответствующая копия настроек. Изменения после обновления могут быть потеряны.',
    'Восстановить',
    async () => {
      await panel('rollback-panel');
      toast('Дождитесь перезапуска и войдите снова');
    },
  ),
);
