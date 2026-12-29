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
  'dpkg-recovery': 'Завершение настройки dpkg',
  services: 'Службы',
  network: 'Сеть и домены',
  firewall: 'UFW',
  ssh: 'Временные ключи SSH',
  'ssh-admin': 'Настройки SSH, ключи и сеансы',
  'ssh-password': 'Пароли Linux',
  'ssh-mfa': 'Второй фактор SSH',
  'ssh-protection': 'Защита SSH',
  'ssh-terminal': 'Терминал SSH',
  'linux-users': 'Пользователи Linux',
  clients: 'Клиенты VPN и прокси',
  mount: 'Монтирование',
  cleanup: 'Очистка',
  'host-cleanup': 'Журналы и файлы сервера',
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
          ? 'Все функции сервера разрешены'
          : 'Разрешения сервера · ' + enabled.size;
  return html`<details class="server-rights">
    <summary class="break ${access.review ? 'warn' : ''}">${icon('lock', 15)} ${summary}</summary>
    <div class="col">
      ${access.review && !access.error ? html`<small>Сохранены прежние разрешения${access.previous ? ' версии ' + access.previous : ''}. Новые функции выключены до решения администратора сервера.</small>` : ''}
      <small
        >Это предел возможностей панели на сервере. Доступ конкретного человека зависит также от его
        роли и правил Linux.</small
      >
      ${titles(true) ? html`<small class="break"><b>Разрешено</b> · ${titles(true)}</small>` : ''}
      ${titles(false) ? html`<small class="break"><b>Отключено</b> · ${titles(false)}</small>` : ''}
      <small class="break"
        >Изменить разрешения может локальный администратор на ${nodeName(node)}. Выполните в
        терминале и сохраните выбор.</small
      >
      <code class="break">sudo arivo settings</code>
    </div>
  </details>`;
}
