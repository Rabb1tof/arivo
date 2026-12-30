import { $, html, paint, button, on, select, field, dialog, facts, bytes } from './components.js';
import { state, call, go } from './client.js';
import { hasGrant, explanation } from './access-rules.js';
import { accessIssue } from './server-access.js';

const upgrade = 'Обновите агент до версии 0.18.0-rc.2 или новее для работы с ротацией Docker.';
function supports(id) {
  if (id === 'local') return true;
  const version = state.nodes.find((n) => n.id === id)?.version || '';
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+[\w.-]+)?$/.exec(version);
  if (!match) return false;
  const [, major, minor, patch, pre] = match;
  return (
    +major > 0 ||
    +minor > 18 ||
    (+minor === 18 && (+patch > 0 || !pre || (/^rc\.\d+$/.test(pre) && +pre.slice(3) >= 2)))
  );
}

export function dockerStorage(targets) {
  const sources = targets.filter((t) => t.startsWith('docker:'));
  if (!sources.length) return '';
  return button('docker-storage', 'Хранение логов', { id: sources.join('|'), symbol: 'disk' });
}

function panel(data, node) {
  const { driver, source, instance } = data;
  const here = state.nodes.find((n) => n.id === node);
  const rotating = ['json-file', 'local'].includes(driver);
  const controlled = ['arivo', 'compose'].includes(source) && !!instance;
  const owner = {
    arivo: 'Настройки запуска в Arivo',
    compose: 'Файл Compose',
    'external-compose': 'Внешний проект Compose',
    external: 'Внешний контейнер',
    unverified: 'Принадлежность не подтверждена',
  }[source];
  const known = +data.size_bytes > 0 && +data.files > 0;
  return html`
    ${facts([
      ...(controlled ? [['Инстанс', instance]] : []),
      ['Управление', owner || 'Нет данных'],
      ['Драйвер Docker', driver === 'other' ? 'Другой драйвер' : driver],
      ...(rotating
        ? [
            ['Размер файла', data.size_bytes ? bytes(data.size_bytes) : 'Лимит не указан'],
            ['Число файлов', data.files || 'Не указано'],
            ...(known ? [['Ориентир на контейнер', bytes(data.size_bytes * data.files)]] : []),
          ]
        : []),
    ])}
    ${
      driver === 'none'
        ? html`<p>Запись логов Docker отключена для этого контейнера.</p>`
        : driver === 'journald'
          ? html`<p>
                Логи попадают в системный журнал. Его очистка затрагивает все службы сервера.
              </p>
              ${here?.control === false ? '' : html`<div>${button('go', 'Диски и очистка', { id: 'cleanup', symbol: 'disk' })}</div>`}`
          : !rotating
            ? html`<p>
                Хранением управляет драйвер или внешний сборщик. Срок и размер проверьте у
                владельца.
              </p>`
            : known
              ? html`<small
                  >Docker переключает файлы по размеру и удаляет самые старые при достижении лимита.
                  Это пределы ротации, не текущее место на диске.</small
                >`
              : html`<small
                  >Docker не сообщил все лимиты. Проверьте конфигурацию драйвера на сервере.</small
                >`
    }
    ${
      source === 'compose'
        ? html`<p>
            Явные параметры <code>logging</code> этого сервиса берутся из Compose. Меняйте их в
            исходном файле. Для недостающих лимитов действуют настройки Arivo.
          </p>`
        : source === 'external-compose'
          ? html`<p>
              Измените <code>logging</code> в исходном Compose. Новый лимит применится при
              пересоздании контейнера владельцем проекта.
            </p>`
          : source === 'external'
            ? html`<p>
                Лимиты задаёт владелец при создании контейнера, например через
                <code>--log-opt</code>. Arivo не заменяет внешние контейнеры для изменения логов.
              </p>`
            : source === 'unverified'
              ? html`<p>Сверьте контейнер с инстансом перед изменением настроек.</p>`
              : ''
    }
    <small
      >Вручную очищать файлы Docker небезопасно. Перед пересозданием скачайте нужные логи и
      убедитесь, что данные приложения хранятся в томах.</small
    >
    ${here?.control === false ? html`<small>Только наблюдение. Изменять настройки на этом сервере нельзя.</small>` : controlled ? html`<div>${button('edit-log-rotation', source === 'compose' ? 'К настройкам запуска' : 'Настроить ротацию', { id: instance, symbol: 'settings' })}</div>` : ''}
  `;
}

on('edit-log-rotation', (id) => go('edit-project', id, 'logs'));
on('docker-storage', (value) => {
  const node = state.node;
  const targets = value.split('|');
  dialog(
    'Хранение логов Docker',
    html`<div class="col">
      ${
        targets.length > 1
          ? select(
              'log-container',
              'Контейнер',
              targets.map((t) => [t, t.slice(7)]),
              targets[0],
            )
          : html`<b class="break">${targets[0].slice(7)}</b>`
      }
      <div data-log-limits class="col" role="status"></div>
    </div>`,
  );
  const slot = $('#modal [data-log-limits]');
  const container = $('#modal [name=log-container]');
  let query;
  const load = async () => {
    query?.abort();
    query = new AbortController();
    const { signal } = query;
    const id = container?.value || targets[0];
    const current = () =>
      !signal.aborted && node === state.node && slot.isConnected && slot.closest('dialog[open]');
    slot.textContent = 'Читаем параметры контейнера…';
    try {
      if (!supports(node)) throw Error(upgrade);
      const here = state.nodes.find((n) => n.id === node);
      if (!hasGrant(here, 'app-logs'))
        throw Error(explanation(accessIssue('app-logs', { node: here, control: false })));
      const result = await call('docker-logs', { id }, signal, node);
      if (!current()) return;
      if (result.id !== id) throw Error('Контейнер изменился. Обновите список сервисов.');
      paint(slot, panel(result, node));
    } catch (error) {
      if (current()) slot.textContent = error.message;
    }
  };
  container?.addEventListener('change', load);
  void load();
});

export function rotationFields(p, open) {
  const limits = p.log_rotation || { size_mib: 10, files: 3 };
  return html`<details data-methods="docker compose" data-rotation ${open ? 'open' : ''}>
    <summary>Хранение логов Docker</summary>
    <div class="col mt">
      <div class="grid2">
        ${field('log_size_mib', 'Размер файла, МиБ', limits.size_mib, { type: 'number', min: 1, max: 1024, step: 1, required: true })}
        ${field('log_files', 'Файлов на контейнер', limits.files, { type: 'number', min: 1, max: 100, step: 1, required: true })}
      </div>
      <small data-rotation-hint></small>
      <small data-methods="compose"
        >Для каждого сервиса настройки <code>logging</code> в Compose имеют приоритет. Arivo добавит
        только недостающие лимиты.</small
      >
      <small
        >Лимиты применятся после подтверждения деплоя. Для действующего приложения контейнеры будут
        созданы заново. Скачайте нужные логи и проверьте тома с данными до запуска.</small
      >
    </div>
  </details>`;
}

export function syncRotation(form, method) {
  for (const input of form.querySelectorAll('[data-rotation] input'))
    input.disabled = method === 'systemd';
  const size = +form.elements.log_size_mib.value;
  const files = +form.elements.log_files.value;
  const target = form.elements.destination?.value || state.node;
  const hint = form.querySelector('[data-rotation-hint]');
  hint.textContent = !supports(target)
    ? upgrade
    : size && files
      ? 'Ориентир на контейнер · ' + bytes(size * files * 1024 ** 2)
      : 'Укажите размер и число файлов.';
}

export function rotation(form, method, data) {
  if (method === 'systemd') return {};
  const size_mib = Number(data.log_size_mib),
    files = Number(data.log_files);
  if (!form.originalBinding?.log_rotation && size_mib === 10 && files === 3) return {};
  const targets = [
    form.elements.destination?.value || state.node,
    ...new FormData(form).getAll('additional'),
  ];
  if (targets.some((id) => !supports(id))) throw Error(upgrade);
  return { log_rotation: { size_mib, files } };
}
