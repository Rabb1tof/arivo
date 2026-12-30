import { html, button, on, dialog, field, toast, $ } from './components.js';
import { state, call } from './client.js';
import { instanceState } from './instance-state.js';
import { clientButton } from './client-access.js';
import { openDns } from './dns-check.js';
import { readCatalog } from './catalog.js';
import { serverTitle } from './sources.js';
import { unavailable } from './targets.js';

const instructions = {
  gitea: 'Завершите установку с SQLite и создайте администратора. Встроенный SSH отключён.',
  wordpress:
    'Завершите мастер WordPress и создайте администратора. Если адрес менялся, проверьте URL сайта.',
  n8n: 'Создайте владельца при первом входе. Храните ключ шифрования вместе с копией базы.',
  immich:
    'Создайте владельца до подключения домена. Проверьте свободное место для оригиналов и превью.',
  'open-webui':
    'Зарегистрируйте владельца до публикации и настройте провайдера модели в приложении.',
  'uptime-kuma':
    'При первом локальном входе создайте владельца. Затем добавьте первую проверку доступности.',
  'it-tools': 'Откройте список инструментов и выберите нужную утилиту.',
  postgres:
    'Используйте базу app, имя app и сохранённый POSTGRES_PASSWORD. С другого компьютера подключайтесь через SSH-туннель.',
  mariadb:
    'Используйте базу app, имя app и сохранённый DB_PASSWORD. Пароль root нужен для обслуживания.',
  redis: 'Используйте имя default и сохранённый REDIS_PASSWORD. Порт доступен только на сервере.',
  'wg-easy':
    'Войдите как admin с сохранённым INIT_PASSWORD. В панели WireGuard создайте профиль устройства.',
  amneziawg: 'Войдите с сохранённым ADMIN_PASSWORD и добавьте устройство в AWG Easy.',
  '3x-ui':
    'Используйте admin и сохранённый ADMIN_PASSWORD. Настройте входящее подключение в панели 3x-ui.',
  'adguard-home':
    'Войдите как admin с паролем первого запуска. Проверьте DNS только с разрешённого устройства.',
  nextcloud:
    'Для входа admin используйте пароль первого запуска. Для существующей базы действует установленный в ней пароль.',
  filebrowser: 'Войдите как admin с сохранённым паролем. Откроется выделенный том файлов.',
  outline:
    'Новые ключи выдаются в разделе клиентов. Конфигурация показывается только в момент выдачи.',
  headscale:
    'Проверьте HTTPS перед подключением устройства. В списке клиентов выберите пользователя и выдайте новое приглашение.',
  telemt:
    'Ссылка формируется из сохранённого секрета. При его утрате нужен отдельный перевыпуск и обновление клиентов.',
  gost: 'Используйте имя arivo и сохранённый пароль через защищённую сеть.',
  vaultwarden:
    'Для входа нужен HTTPS. Для первого аккаунта временно разрешите регистрацию в SIGNUPS_ALLOWED. После создания аккаунта отключите её и обновите инстанс.',
  umami: 'После первого входа смените стандартный пароль администратора.',
  plainstats: 'Для входа admin используйте пароль, сохранённый при установке.',
  adminer: 'Для входа нужны данные самой базы. Интерфейс администрирования оставьте локальным.',
};
const databases = new Set(['postgres', 'mariadb', 'redis']);
const browsers = new Set([
  'wordpress',
  'n8n',
  'nextcloud',
  'vaultwarden',
  'uptime-kuma',
  'umami',
  'gitea',
  'it-tools',
  'immich',
  'filebrowser',
  'open-webui',
  'plainstats',
  'adminer',
  '3x-ui',
  'wg-easy',
  'amneziawg',
  'adguard-home',
]);
export async function installedDetails(p, signal) {
  if (state.accessVersion < 7 || !p.template || (state.member && state.access?.role !== 'owner'))
    return null;
  const view = await call('installed-recipe', { id: p.id }, signal, state.node).catch(() => null);
  return view?.id === p.template &&
    p.template_hash &&
    view.hash === p.template_hash &&
    view.release === p.runtime.release
    ? view
    : null;
}

export function firstStep(p, meta, busy) {
  if (
    state.accessVersion < 7 ||
    (state.member && state.access?.role !== 'owner') ||
    (!p.template &&
      p.port &&
      !p.variables?.some((k) => k === 'BOT_TOKEN' || k === 'TELEGRAM_BOT_TOKEN'))
  )
    return '';
  const status = instanceState(p),
    kind = p.template;
  const local = p.bind || p.local_port;
  const active = state.nodes.find((n) => n.id === state.node);
  const canEdit = !unavailable(active) && p.ports?.[0]?.host;
  let step = button('diagnose', p.port ? 'Проверить приложение' : 'Проверить процесс', {
    id: p.id,
    symbol: 'monitor',
  });
  let note =
    instructions[kind] ||
    (!kind
      ? 'Проверьте работу процесса и свежий журнал. Для фоновой задачи публичный адрес может не требоваться.'
      : 'Если приложение предлагает создать первого владельца, завершите настройку до открытия общего доступа.');
  if (busy || status !== 'running' || !active?.online) {
    note = busy
      ? 'Дождитесь завершения операции.'
      : status === 'stopped'
        ? 'Инстанс остановлен. Проверьте состояние перед входом.'
        : 'Готовность пока не подтверждена. Проверьте состояние публикации.';
    step = button('reload-project', 'Обновить состояние', { symbol: 'rotate' });
  } else if (['outline', 'headscale'].includes(kind)) {
    step = clientButton(p, 'Открыть клиентов') || step;
  } else if (kind === 'telemt' || databases.has(kind)) {
    if (canEdit && (kind !== 'telemt' || p.ports?.[0]?.public))
      step = button('first-export', 'Подключиться с сохранённым секретом', { id: kind });
    else note += ' Управление подключением сейчас недоступно.';
  } else if (browsers.has(kind) && kind !== 'adguard-home' && p.domains?.length) {
    step = button('first-publication', 'Проверить публикацию и открыть сайт', { id: p.id });
  } else if (browsers.has(kind) && Number.isSafeInteger(local) && local > 0 && local <= 65535) {
    step = button('first-local', 'Показать локальный вход', { id: String(local) });
    note += ' Интерфейс доступен на самом сервере.';
  } else if (kind && (browsers.has(kind) || !instructions[kind])) {
    note =
      'Подтверждённого адреса для входа нет. Начните с диагностики приложения.' +
      (instructions[kind] ? ' ' + instructions[kind] : '');
  }
  const volumes = meta?.data_volumes;
  return html`<section
    class="card pad col first-step"
    data-first-step
    data-release="${p.runtime.release}"
    data-domain="${p.domains?.[0] || ''}"
  >
    <div class="spread wrap">
      <h2>Первый шаг · ${meta?.name || p.id}</h2>
      <small>${serverTitle(state.node)}</small>
    </div>
    <div class="actions">${step}</div>
    <div>${note}</div>
    <details>
      <summary>Данные и обновление</summary>
      <div class="col tight break">
        <small
          >${volumes?.length ? 'Именованные тома · ' + volumes.join(', ') : Array.isArray(volumes) ? 'У установленного шаблона нет именованных томов.' : kind ? 'Состав хранилища не подтверждён. Сверьте его в сервисах.' : 'Проверьте хранилище процесса до обновления.'}</small
        >
        <small
          >${meta?.version ? 'Установленная редакция · ' + meta.version + '. ' : ''}${kind && kind !== 'plainstats' ? 'Откройте «Обновить», чтобы сравнить редакцию шаблона и образы.' : 'Сравните ревизию и параметры запуска перед обновлением.'}
          Просмотр плана не перезапускает инстанс.</small
        >
        <small
          >Проверки и журнал остаются в карточке этого инстанса. Повторный вход не выдаёт прежние
          пароли и одноразовые ссылки.</small
        >
      </div>
    </details>
  </section>`;
}
on('first-local', (port) => {
  const cmd = 'ssh -N -L 127.0.0.1:' + port + ':127.0.0.1:' + port + ' user@server';
  dialog(
    'Локальная консоль · ' + serverTitle(state.node),
    html`<div class="col">
      <p>
        Откройте SSH-туннель к выбранному серверу. Подставьте имя пользователя и адрес VPS. Порт
        остаётся локальным.
      </p>
      <code class="break">${cmd}</code>
      ${field('first_address', 'Локальный адрес после создания туннеля', 'http://127.0.0.1:' + port, { readonly: true })}
      ${button('copy-local-login', 'Скопировать локальный адрес')}
    </div>`,
  );
});
on('copy-local-login', async () => {
  const input = $('#modal [name=first_address]');
  input.select();
  if (!navigator.clipboard) throw Error('Скопируйте выделенный локальный адрес.');
  await navigator.clipboard.writeText(input.value);
  toast('Скопирован адрес локального туннеля');
});
on('first-export', (kind) => {
  const box = $('#view details[data-access="' + CSS.escape(kind) + '"]');
  if (!box) throw Error('Доступ к подключению изменился. Обновите карточку.');
  box.open = true;
  box.querySelector('[name=secret]').focus();
});
on('first-publication', async (id, b) => {
  const node = state.node;
  const [apps, book] = await Promise.all([
    call('projects', {}, undefined, node),
    readCatalog(undefined, node).catch(() => null),
  ]);
  if (!b.isConnected || state.node !== node) return;
  const app = apps.find((p) => p.id === id);
  const source = b.closest('[data-first-step]').dataset;
  if (
    !app?.domains?.[0] ||
    app.runtime.release !== source.release ||
    app.domains[0] !== source.domain ||
    instanceState(app) !== 'running'
  )
    throw Error('Публикация изменилась. Обновите карточку приложения.');
  return openDns(app, app.domains[0], book?.zones || []);
});
