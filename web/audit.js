import { shortReference, reference } from './components.js';
import { phrase, eventCaption } from './language.js';
import { html, icon, shownStamp, empty, button, bytes, on } from './components.js';
import { state, go } from './client.js';
import { allowed } from './member-access.js';
import { hasBuildLog } from './legacy.js';
on('audit-logs', (value) => {
  const [target, hash, ts] = value.split('~');
  go('logs', target, hash + '~' + ts + '~events');
});

const labels = {
  security: 'Arivo',
  ssh: 'SSH',
  firewall: 'Межсетевой экран',
  service: 'Службы',
  migration: 'Перенос с данными',
  infrastructure: 'Карта инфраструктуры',
  'ssh-access': 'Временный доступ SSH',
  'linux-accounts': 'Пользователи и группы Linux',
  cleanup: 'Очистка',
  'disk-mount': 'Подключение диска',
  project: 'Инстансы',
  deploy: 'Деплой',
  integration: 'Оповещения',
  agent: 'Агенты',
  update: phrase('inbox.update'),
  error: 'Ошибка',
  alert: 'Оповещения',
  backup: 'Резервная копия',
  schedule: 'Задание',
  observation: 'Наблюдение',
  dependencies: 'Состав сборки',
};
const verdicts = {
  done: phrase('inbox.done'),
  observed: 'Обнаружено',
  failed: 'Ошибка',
  accepted: 'Вход разрешён',
  denied: 'Отказ',
  blocked: 'Блокировка',
  packet: 'Пакет',
};
const names = {
  running: 'Запущено',
  container: 'ID контейнера',
  docker_event: 'Время Docker, нс',
  operation: 'Квитанция',
  state: 'Состояние',
  release: 'Релиз',
  commit: 'Коммит',
  version: 'Версия',
  template: 'Шаблон',
  port: 'Порт',
  bind: 'Локальный порт',
  publish: 'Публикация',
  public: 'Публичный доступ',
  ports: 'Порты',
  domains: 'Домены',
  redirect: 'Перенаправление',
  cpu: 'CPU',
  memory: 'Память, МиБ',
  monitor: 'Сбор метрик',
  manage: 'Управление',
  restart: 'Перезапуск',
  enabled: 'Включено',
  autostart: 'Автозапуск',
  sub: 'Подробное состояние',
  cpu_percent: 'Процессор, %',
  tasks_max: 'Лимит задач',
  memory_high: 'Порог памяти',
  memory_max: 'Предел памяти',
  kernel: 'Ядро',
  packages: 'Пакеты',
  available: 'Доступно',
};
function show(value, key) {
  if (value == null || value === '') return '—';
  if (typeof value === 'boolean') return value ? 'Да' : 'Нет';
  if (key === 'autostart')
    return (
      { enabled: 'Включён', disabled: 'Отключён', 'enabled-runtime': 'До перезагрузки' }[value] ||
      value
    );
  if (['memory_high', 'memory_max'].includes(key)) return bytes(value);
  if (Array.isArray(value))
    return (
      value
        .map((v) =>
          typeof v === 'string'
            ? v
            : v.host
              ? v.protocol + ' ' + v.host + ' → ' + v.target + (v.public ? ' снаружи' : ' локально')
              : v.id + ' ' + v.version,
        )
        .join(', ') || '—'
    );
  if (['release', 'commit', 'version'].includes(key)) return reference(value);
  return String(value);
}
export function eventList(items) {
  if (!items.length) return empty('Событий пока нет');
  return html`<div class="audit-events">
    ${items.map((row) => {
      const security = row.kind === 'security';
      const container =
        row.target?.startsWith('docker:') &&
        row.changes?.find?.((c) => c.field === 'container')?.after;
      const link =
        container &&
        /^[a-f0-9]{64}$/.test(container) &&
        (!state.member ||
          state.access?.role === 'owner' ||
          allowed('node.service-log-read', '', true));
      const external = ['firewall', 'ssh'].includes(row.kind);
      const denied = ['failed', 'denied', 'blocked'].includes(row.outcome);
      const login = row.login
        ? (row.actor === 'attempt' || row.outcome === 'denied' ? 'Введённый логин ' : '') +
          row.login
        : row.actor === 'git'
          ? 'Git'
          : row.actor === 'owner'
            ? 'Владелец'
            : '';
      const origin = {
        observed: 'Обнаружено на сервере · автор неизвестен',
        scheduler: 'Планировщик',
        batch: 'Очередь обновлений',
        backup: 'Исполнитель',
        check: phrase('inbox.check_event'),
        agent: 'Агент',
        observer: 'Наблюдатель',
      };
      const local = ['127.0.0.1', '::1'].includes(row.ip);
      const peer = row.ip ? row.ip + (local ? ' (локально, туннель или прокси)' : '') : '';
      const values = [
        login || origin[row.actor],
        peer,
        row.port ? 'порт ' + row.port : '',
        row.client,
        row.method,
      ].filter(Boolean);
      const label =
        security && row.target === 'login'
          ? denied
            ? 'Вход отклонён'
            : 'Успешный вход'
          : verdicts[row.outcome] || labels[row.kind] || 'Событие';
      const source = eventCaption(row);
      const [headline, ...details] = (
        external ? labels[row.kind] + ' · ' + label : row.message
      ).split('\n');
      const why =
        row.reason ||
        (row.actor === 'owner' && row.outcome === 'done'
          ? 'Разрешено действующей сессией владельца'
          : row.actor === 'git'
            ? 'Сработало правило автодеплоя'
            : row.kind === 'error' || row.outcome === 'failed'
              ? 'Источник не указал причину. Подробности могут быть в журнале сервера.'
              : '');
      return html`<article class="list-row audit-row">
        <span class="audit-icon ${denied ? 'bad' : row.outcome ? 'good' : 'muted'}"
          >${icon(security || external ? 'lock' : denied ? 'alerts' : 'events', 17)}</span
        >
        <div class="grow break">
          <b>${source || shortReference(headline)}</b>
          ${!source && row.kind === 'update' ? html`<small>${phrase('language.original')}</small>` : ''}
          ${
            source
              ? html`<details class="audit-raw">
                  <summary>${phrase('language.original')}</summary>
                  <div lang="en" dir="auto">${row.message}</div>
                </details>`
              : details.length || shortReference(headline) !== headline
                ? html`<details class="audit-raw">
                    <summary>${phrase('action.details')}</summary>
                    ${shortReference(headline) !== headline ? html`<div>${headline}</div>` : ''}
                    ${details.map((s) => html`<div>${s}</div>`)}
                  </details>`
                : ''
          }
          ${
            row.changes?.length
              ? html`<details class="audit-raw">
                  <summary>Что изменилось · ${row.changes.length}</summary>
                  ${row.changes.map((c) => html`<div class="break"><b>${names[c.field] || c.field}</b> · ${show(c.before, c.field)} → ${show(c.after, c.field)}</div>`)}
                </details>`
              : ''
          }
          ${container ? html`<small>ID ${container.slice(0, 12)} · ${row.actor === 'observed' ? 'Инициатор неизвестен' : 'Действие Arivo'}</small>` : ''}
          ${link ? button('audit-logs', 'Логи рядом', { id: [row.target, container, row.ts].join('~'), symbol: 'list' }) : ''}
          ${why ? html`<div class="audit-reason">${why}</div>` : ''}
          ${hasBuildLog(row) && (!state.member || state.access?.role === 'owner' || allowed('node.log-export', row.target)) ? button('download-source', 'Скачать лог последней сборки', { id: 'build:' + row.target, symbol: 'download' }) : ''}
          ${values.length ? html`<small class="audit-meta">${values.map((item, i) => html`${i ? ' · ' : ''}${item}`)}</small>` : security ? html`<small>Данные об источнике не записаны</small>` : ''}
          ${
            external
              ? html`<details class="audit-raw">
                  <summary>Строка журнала</summary>
                  <code>${row.message}</code>
                </details>`
              : ''
          }
        </div>
        <div class="audit-time">
          ${row.outcome && !external ? html`<span class="${denied ? 'bad' : 'good'}">${label}</span>` : ''}<small
            >${shownStamp(row.ts)}</small
          >
        </div>
      </article>`;
    })}
  </div>`;
}

export function securityStrip(info) {
  if (!info) return '';
  return html`<div class="card security-strip">
    <strong>${icon('lock', 17)} Входы в панель <small>24 ч</small></strong>
    <div>Успешно <span class="good">${info.accepted}</span></div>
    <div>Отклонено <span class="${info.denied ? 'bad' : 'muted'}">${info.denied}</span></div>
    <div class="actions">
      ${button('go', 'Безопасность', { id: 'security' })}
      ${button('go', 'Логи сервера', { id: 'journal', symbol: 'list' })}
    </div>
  </div>`;
}
