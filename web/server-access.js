import { html, icon } from './components.js';
import { nodeName } from './targets.js';

const labels = {
  apps: 'Приложения',
  connections: 'Git и реестры',
  'git-write': 'Запись в Git',
  backups: 'Резервные копии',
  migration: 'Перенос между серверами',
  logs: 'Журналы служб',
  requests: 'Сбор обращений',
  packages: 'Пакеты ОС',
  services: 'Службы',
  network: 'Сеть и домены',
  firewall: 'UFW',
  ssh: 'SSH',
  'linux-users': 'Пользователи Linux',
  clients: 'Клиенты VPN и прокси',
  mount: 'Монтирование',
  cleanup: 'Очистка',
  reboot: 'Перезагрузка',
  updates: 'Установка обновлений Arivo',
  rollback: 'Откат Arivo',
  'auto-deploy': 'Автодеплой',
  'auto-cleanup': 'Автоочистка',
  'auto-restart': 'Автоперезапуск',
  'unlimited-writes': 'Бессрочные ключи с записью',
};

export function serverAccess(node) {
  const access = node?.snapshot?.privileges;
  if (!Array.isArray(access?.enabled) || !node.control) return '';
  const enabled = new Set(access.enabled);
  const titles = (allowed) =>
    Object.entries(labels)
      .filter(([id]) => enabled.has(id) === allowed)
      .map(([, label]) => label)
      .join(', ');
  const summary = access.error
    ? 'Не удалось прочитать разрешения'
    : access.review
      ? 'Проверьте разрешения после обновления'
      : !enabled.size
        ? 'Только наблюдение'
        : Object.keys(labels).every((key) => enabled.has(key))
          ? 'Разрешены все действия'
          : 'Разрешения сервера · ' + enabled.size;
  return html`<details class="server-rights">
    <summary class="break ${access.review ? 'warn' : ''}">${icon('lock', 15)} ${summary}</summary>
    <div class="col">
      ${access.review && access.previous ? html`<small>Сохранены разрешения версии ${access.previous}. Новые возможности выключены.</small>` : ''}
      ${titles(true) ? html`<small class="break"><b>Разрешено</b> · ${titles(true)}</small>` : ''}
      ${titles(false) ? html`<small class="break"><b>Отключено</b> · ${titles(false)}</small>` : ''}
      <small class="break"
        >Для изменения подключитесь к ${nodeName(node)} по SSH или откройте его терминал. Введите
        команду и сохраните выбор. Права участников и ключей задаются отдельно.</small
      >
      <code class="break">sudo arivo settings</code>
    </div>
  </details>`;
}
