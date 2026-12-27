import {
  $,
  html,
  on,
  onChange,
  onForm,
  field,
  select,
  toggle,
  form,
  button,
  primary,
  dialog,
  close,
  card,
  confirmAction,
  toast,
  empty,
  stamp,
  bytes,
  facts,
} from './components.js';
import { state, call, mutate, go, refresh, signedIn } from './client.js';
import { review } from './packages.js';
import { nodeName } from './targets.js';

const label = { local: 'На этом сервере', s3: 'S3', sftp: 'Другой сервер по SFTP' };
const copyDate = (time) => (time ? stamp(time) : 'Ещё нет');
const name = (id) => id.replace(':', ' / ');
const order = (a, b) => b.created - a.created;

function setup(info) {
  if (!info.executor)
    return card(
      'Нужен исполнитель Arivo',
      html`<p>
        Для резервного копирования выберите сервер с установленным исполнителем и разрешите
        управление.
      </p>`,
    );
  if (!info.installed)
    return card(
      'Установите restic на этом сервере',
      html`<div class="col">
        <p>
          Restic шифрует копии перед отправкой в хранилище. До установки вы увидите версию,
          зависимости и сервер. Хранилище можно будет выбрать после проверки.
        </p>
        <div class="actions">
          ${
            state.nodes.find((n) => n.id === state.node)?.control === false
              ? html`<small>Для установки разрешите управление сервером.</small>`
              : primary('backup-install', 'Установить restic', 'plus')
          }
          ${button('backup-rescan', 'Проверить снова', { symbol: 'rotate' })}
        </div>
      </div>`,
    );
  if (!info.settings)
    return card(
      'Где хранить копии',
      html`<div class="col">
        <p>
          Выберите локальный диск, S3 или другой сервер. Для восстановления понадобится пароль,
          который вы сохраните вне сервера.
        </p>
        <div>${primary('backup-setup', 'Подключить хранилище', 'disk')}</div>
      </div>`,
    );
  const s = info.settings;
  return card(
    label[s.kind],
    html`<div class="col">
      <span class="break">${s.location}</span>
      <small>Зашифровано · оставляем последние ${s.keep} копий каждого инстанса</small>
      <div class="actions">
        ${button('backup-read', 'Обновить список', { symbol: 'rotate' })}
        ${button('backup-setup', 'Настроить', { symbol: 'settings' })}
      </div>
    </div>`,
  );
}

function trialCards(info) {
  if (!info.trials?.length) return '';
  return card(
    'Тестовые инстансы',
    html`<div class="col">
      ${info.trials.map(
        (t) =>
          html`<div class="spread wrap">
            <div class="col">
              <b>${name(t.id)} · ${stamp(t.created)}</b><code class="break">${t.key}</code>
              <small
                >Внутренняя сеть Docker. После проверки удалите тестовый инстанс, чтобы освободить
                место.</small
              >
            </div>
            ${button('backup-discard', 'Удалить тестовый инстанс', { id: t.key, kind: 'danger' })}
          </div>`,
      )}
    </div>`,
  );
}

export async function backups(signal) {
  const [info, apps] = await Promise.all([
    call('backup-status', {}, signal),
    call('projects', {}, signal),
  ]);
  const compose = apps.filter((p) => p.method === 'compose');
  const ids = [...new Set([...compose.map((p) => p.id), ...info.items.map((r) => r.id)])];
  const id = ids.includes(state.id) ? state.id : ids[0];
  const current = compose.find((p) => p.id === id);
  const isolated = ['outline', 'headscale', 'adguard-home'].includes(current?.template);
  const rows = info.items.filter((r) => r.id === id).sort(order);
  const checked = Math.max(0, ...rows.map((r) => r.checked));
  const controls =
    current && info.settings && info.installed
      ? html`<div class="actions">
          ${primary('backup-start', 'Создать копию', 'plus', id)}${button('backup-schedule', 'По расписанию', { id })}
        </div>`
      : '';
  const row = (r) =>
    html`<div class="spread wrap" data-ephemeral="${isolated ? 'yes' : 'no'}">
      <div class="col">
        <b>${stamp(r.created)} · ${bytes(r.bytes)}</b>
        <small
          >Тома · ${r.volumes.length} · Дампы · ${r.exports.length} ·
          ${r.checked ? 'Проверено ' + stamp(r.checked) : 'Восстановление не проверено'}</small
        >
      </div>
      ${button('backup-restore', 'Восстановить для проверки', { id: r.snapshot, title: 'Восстановить для проверки от ' + stamp(r.created) })}
    </div>`;
  return {
    view: html`<div class="col">
      <div class="split setup">
        ${!info.settings ? setup(info) : ''}
        ${card(
          'Приложение',
          !ids.length
            ? empty('Доступно для приложений из шаблона и Compose. Разверните инстанс в «Проекты».')
            : html`<div class="col">
                ${select(
                  'instance',
                  'Проект и инстанс',
                  ids.map((k) => [k, name(k)]),
                  id,
                  'backup-select',
                )}
                ${facts([
                  ['Последняя копия', copyDate(rows[0]?.created)],
                  ['Успешное восстановление', copyDate(checked)],
                ])}
                ${controls}
                ${!current ? html`<small>Остались только копии. Для тестового запуска нужны исходные образы Docker на этом сервере.</small>` : ''}
              </div>`,
        )}
        ${info.settings ? setup(info) : ''}
      </div>
      ${trialCards(info)}
      ${
        info.settings && id
          ? card(
              'Копии · ' + name(id),
              rows.length
                ? html`<div class="col">
                    ${rows.slice(0, 6).map(row)}
                    ${
                      rows.length > 6
                        ? html`<details>
                            <summary>Предыдущие копии · ${rows.length - 6}</summary>
                            <div class="col">${rows.slice(6).map(row)}</div>
                          </details>`
                        : ''
                    }
                  </div>`
                : empty('Копий пока нет. Создайте первую вручную или настройте расписание.'),
            )
          : ''
      }
      <details>
        <summary>Что сохраняет Arivo</summary>
        <p>
          Настройки приложения с секретами, исходный Compose, идентификаторы образов, именованные
          тома и обнаруженные базы. Для работающих PostgreSQL и MariaDB создаются SQL-дампы, для
          SQLite — отдельные файлы.
        </p>
        <p>
          Для запуска копии понадобятся закреплённые образы Docker. Файлы образов, внешние базы,
          ключи подключения к Git и данные за пределами томов сюда не входят.
        </p>
        <p>
          Аварийная копия самой панели создаётся отдельно при обновлении Arivo. Она не включает
          данные приложений.
        </p>
      </details>
    </div>`,
  };
}
on('backup-select-page', (id) => go('backups', id));
onChange('backup-select', (id) => go('backups', id));
on('backup-rescan', refresh);
export function installRestic(node, valid, back) {
  const server = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
  return review(
    'install',
    { component: 'restic' },
    {
      node,
      valid,
      back,
      async apply(operation, payload) {
        dialog(
          'Установка restic',
          html`<div role="status" id="restic-progress">
            ${server} · Устанавливаем пакет и проверяем версию…
          </div>`,
        );
        const progress = $('#restic-progress');
        let note;
        try {
          const answer = await mutate(operation, payload, node);
          if (answer.state === 'pending') note = 'Установка ожидает одобрения владельца.';
          else {
            const result = await call('backup-status', {}, undefined, node);
            note = result.installed
              ? 'restic установлен.'
              : 'Пакет установлен, но исполнитель не нашёл /usr/bin/restic.';
          }
        } catch (e) {
          note = e.message;
        }
        if (!signedIn() || !valid()) return;
        if (progress.isConnected) back();
        toast(server + ' · ' + note);
      },
    },
  );
}
on('backup-install', (_, b) => {
  const node = state.node;
  return installRestic(
    node,
    () => b.isConnected && state.node === node,
    () => {
      close();
      refresh();
    },
  );
});
on('backup-read', async () => {
  await mutate('backup-refresh');
  toast('Список обновлён');
  refresh();
});

function updateDestination(value) {
  const f = $('[data-form=backup-storage]');
  if (!f) return;
  for (const section of f.querySelectorAll('[data-destination]')) {
    const hidden = section.dataset.destination !== value;
    section.hidden = hidden;
    for (const input of section.querySelectorAll('input')) input.disabled = hidden;
  }
}
on('backup-setup', async () => {
  const info = await call('backup-status');
  const current = info.settings || {};
  const type = current.kind || 'local';
  const required = { required: true };
  const pass = { required: true, type: 'password', maxLength: 256, autocomplete: 'new-password' };
  dialog(
    'Хранилище приложений',
    form(
      'backup-storage',
      html`
        ${current.kind ? html`<p>Для смены места хранения или срока укажите пароль заново. Предыдущие копии останутся в прежнем хранилище. Для доступа к ним подключите его повторно.</p>` : ''}
        ${select('kind', 'Где хранить', Object.entries(label), type, 'backup-destination')}
        <div data-destination="local">
          <small
            >Папка ${info.local}. Для защиты от потери сервера выберите удалённое хранилище.</small
          >
        </div>
        <div data-destination="s3" class="col">
          ${field('s3_endpoint', 'Адрес S3', type === 's3' ? current.endpoint : '', { ...required, placeholder: 'https://s3.eu-central-1.amazonaws.com', type: 'url' })}
          <div class="grid2">
            ${field('bucket', 'Бакет', current.bucket, required)}${field('region', 'Регион', current.region, { placeholder: 'eu-central-1' })}
          </div>
          ${field('access_key', 'Ключ доступа', '', pass)}
          ${field('secret_key', 'Секретный ключ', '', pass)}
          <small>Нужны чтение, запись и очистка выделенного префикса arivo в бакете.</small>
        </div>
        <div data-destination="sftp" class="col">
          ${field('sftp_host', 'Имя сервера', type === 'sftp' ? current.endpoint : '', { ...required, placeholder: 'backup.example.org' })}
          ${field('login', 'Пользователь SFTP', current.login, required)}
          <small
            >Для SFTP, в том числе на другом сервере Arivo, заранее сохраните на этом узле ключ
            /etc/arivo/backup_ed25519 и проверенный ключ сервера в /etc/arivo/backup_known_hosts.
            Используется порт 22 и папка arivo в домашней папке пользователя.</small
          >
        </div>
        <div class="grid2">
          ${field('namespace', 'Папка этого сервера', current.namespace || 'server-' + crypto.getRandomValues(new Uint16Array(1))[0], { ...required, maxLength: 40, placeholder: 'my-server' })}
          ${field('keep', 'Копий на инстанс', current.keep || 7, { ...required, type: 'number', min: 1, max: 90 })}
        </div>
        <small
          >У каждого сервера должна быть своя папка. После создания новой копии Arivo удалит лишние
          старые копии этого инстанса.</small
        >
        ${toggle('initialize', 'Создать новое пустое хранилище', !current.kind)}
        <small
          >Для доступа к прежним копиям отключите создание и укажите прежние папку и пароль.</small
        >
        ${field('password', 'Пароль шифрования · от 16 символов', '', pass)}
        ${field('repeat', 'Повторите пароль', '', pass)}
        ${toggle('stored', 'Пароль сохранён вне этого сервера', false)}
        <small>При потере сервера без пароля восстановить данные будет невозможно.</small>
      `,
      'Проверить и подключить',
    ),
  );
  updateDestination(type);
});
onChange('backup-destination', updateDestination);
onForm('backup-storage', async (d, f) => {
  if (d.password.length < 16 || d.password.trim() !== d.password)
    throw Error('Нужно не менее 16 символов без пробелов по краям.');
  if (d.password !== d.repeat) throw Error('Пароли не совпадают.');
  if (!d.stored) throw Error('Сохраните пароль в менеджере паролей вне этого сервера.');
  const settings = {
    kind: d.kind,
    namespace: d.namespace.trim(),
    keep: Number(d.keep),
    password: d.password,
  };
  if (d.kind === 's3')
    Object.assign(settings, {
      endpoint: d.s3_endpoint.trim(),
      region: d.region.trim(),
      bucket: d.bucket.trim(),
      access_key: d.access_key,
      secret_key: d.secret_key,
    });
  if (d.kind === 'sftp')
    Object.assign(settings, { endpoint: d.sftp_host.trim(), login: d.login.trim() });
  await mutate('backup-save', { settings, stored: true, initialize: !!d.initialize });
  if (f.isConnected) {
    close();
    refresh();
  }
  toast('Хранилище подключено');
});

on('backup-start', async (id) => {
  const [info, apps] = await Promise.all([call('backup-status'), call('projects')]);
  const app = apps.find((p) => p.id === id);
  if (!app) throw Error('Инстанс не найден. Обновите список.');
  if (!info.settings || !info.installed) {
    go('backups', id);
    toast('Сначала подключите хранилище для этого сервера.');
    return;
  }
  dialog(
    'Копия · ' + name(id),
    form(
      'backup-create',
      html` <p class="break">${info.settings.location}</p>
        <p>
          ${app.runtime.running ? 'На время создания дампов и снимка томов приложение будет недоступно. После копирования файлов Arivo возобновит работу и отправит данные в хранилище.' : 'Инстанс останется остановленным. Сохраним тома и настройки без запуска серверов баз данных.'}
        </p>
        ${toggle('verify', 'Сразу проверить восстановление', true)}
        <small
          >Для проверки понадобится место под временную копию. После теста Arivo удалит её.</small
        >
        <input type="hidden" name="release" value="${app.runtime.release}" />
        <span role="status"></span>`,
      'Создать копию',
      id,
    ),
  );
});
onForm('backup-create', async (d, f, id) => {
  const progress = f.querySelector('[role=status]');
  progress.textContent = 'Создаём копию. Дождитесь завершения…';
  const node = state.node;
  let saved;
  try {
    saved = await mutate('backup-create', { id, release: d.release, confirm: true }, node);
    if (d.verify) {
      progress.textContent = 'Копия сохранена. Проверяем восстановление…';
      await mutate('backup-verify', { id, snapshot: saved.snapshot, confirm: true }, node);
    }
  } catch (e) {
    progress.textContent = '';
    if (saved) throw Error('Копия сохранена, но восстановление не подтверждено. ' + e.message);
    throw e;
  }
  if (f.isConnected) {
    close();
    go('backups', id);
  }
  toast(d.verify ? 'Копия создана и проверена' : 'Копия создана');
});

on('backup-restore', async (snapshot, action) => {
  const node = state.node;
  const isolated = action.closest('[data-ephemeral]')?.dataset.ephemeral === 'yes';
  const info = await call('backup-status');
  if (state.node !== node || !action.isConnected) return;
  const r = info.items.find((row) => row.snapshot === snapshot);
  if (!r) throw Error('Копия уже удалена. Обновите список.');
  dialog(
    'Проверить восстановление',
    form(
      'backup-recover',
      html` ${facts([
          ['Инстанс', name(r.id)],
          ['Дата', stamp(r.created)],
          ['Размер', bytes(r.bytes)],
          ['Тома', r.volumes.join(', ') || 'Нет'],
          ['Дампы', r.exports.join(', ') || 'Нет'],
        ])}
        <p>
          Запустим отдельный тестовый инстанс без открытых портов и доступа в интернет. Проверим
          содержимое, запуск и доступность. Работающий инстанс не изменится.
        </p>
        ${
          isolated
            ? html`<small
                >Для сетевого шаблона временный инстанс будет удалён сразу после проверки. Копия в
                хранилище сохранится.</small
              >`
            : html`${toggle('keep', 'Оставить тестовый инстанс для ручной проверки', false)}
                <small
                  >Пока он работает, ему нужны память и место на диске. Удалить его можно здесь
                  же.</small
                >`
        }
        <input type="hidden" name="instance" value="${r.id}" />
        <span role="status"></span>`,
      'Восстановить для проверки',
      snapshot,
    ),
  );
});
onForm('backup-recover', async (d, f, snapshot) => {
  const progress = f.querySelector('[role=status]');
  progress.textContent = 'Восстанавливаем в отдельной сети. Дождитесь результата…';
  let result;
  try {
    ({ result } = await mutate('backup-verify', {
      snapshot,
      id: d.instance,
      confirm: true,
      keep: !!d.keep,
    }));
  } finally {
    progress.textContent = '';
  }
  if (!f.isConnected) return;
  dialog(
    'Восстановление проверено',
    html`<div class="col">
      ${facts([
        ['Запущено служб', result.services],
        ['Восстановлено томов', result.volumes],
        ['Базы ответили на запрос', result.databases],
        ['Порт приложения', result.port || 'Не требуется'],
      ])}
      ${
        result.trial
          ? html`<p>
                Тестовый проект Docker Compose оставлен для проверки на сервере. Его можно найти в
                «Сервисы» по имени проекта.
              </p>
              <code class="break">${result.trial.key}</code>`
          : html`<p>Временный инстанс удалён. Рабочие данные не менялись.</p>`
      }
      ${button('backup-finish', 'К списку копий', { id: d.instance, kind: 'primary' })}
    </div>`,
  );
});
on('backup-finish', (id) => {
  close();
  go('backups', id);
});
on('backup-discard', async (key) => {
  const info = await call('backup-status');
  const t = info.trials.find((v) => v.key === key);
  if (!t) throw Error('Тестовый инстанс не найден.');
  confirmAction(
    'Удалить тестовый инстанс?',
    'Будут удалены временные контейнеры и тома ' +
      key +
      '. Копия в хранилище и рабочий инстанс сохранятся.',
    'Удалить',
    async () => {
      await mutate('backup-discard', { key, id: t.id, confirm: true });
      toast('Тестовый инстанс удалён');
      refresh();
    },
  );
});
