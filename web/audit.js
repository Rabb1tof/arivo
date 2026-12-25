import { html, icon, stamp, empty, button } from './components.js';

const labels = {
  security: 'Arivo',
  ssh: 'SSH',
  firewall: 'Межсетевой экран',
  service: 'Службы',
  cleanup: 'Очистка',
  project: 'Инстансы',
  deploy: 'Деплой',
  integration: 'Оповещения',
  agent: 'Агенты',
  update: 'Обновление',
  error: 'Ошибка',
  alert: 'Оповещения',
};
const verdicts = {
  done: 'Выполнено',
  failed: 'Ошибка',
  accepted: 'Вход разрешён',
  denied: 'Отказ',
  blocked: 'Блокировка',
  packet: 'Пакет',
};
export function eventList(items) {
  if (!items.length) return empty('Событий пока нет');
  return html`<div class="audit-events">
    ${items.map((row) => {
      const security = row.kind === 'security';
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
      const local = ['127.0.0.1', '::1'].includes(row.ip);
      const peer = row.ip ? row.ip + (local ? ' (локально, туннель или прокси)' : '') : '';
      const values = [
        login,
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
      const headline = external ? labels[row.kind] + ' · ' + label : row.message;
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
          <b>${headline}</b>
          ${why ? html`<div class="audit-reason">${why}</div>` : ''}
          ${row.kind === 'error' && row.target?.includes(':') && /сборк|собрать Docker|OverlayFS|базовый образ/i.test(why) ? button('download-source', 'Скачать лог последней сборки', { id: 'build:' + row.target, symbol: 'download' }) : ''}
          ${values.length ? html`<small class="audit-meta">${values.join(' · ')}</small>` : security ? html`<small>Данные об источнике не записаны</small>` : ''}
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
            >${stamp(row.ts)}</small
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
