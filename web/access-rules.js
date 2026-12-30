// The executor is authoritative. These hints describe one selected server
// without turning unseen projects, users or credential names into UI text.
import { nodeName } from './targets.js';

export const labels = {
  'app-deploy': 'Запуск и обновление приложений',
  'app-logs': 'Журналы приложений',
  'app-backups': 'Ручные копии приложений',
  monitoring: 'История нагрузки служб',
  apps: 'Приложения с правом удаления',
  'compose-link': 'Привязка внешнего Compose',
  connections: 'Git и реестры',
  'git-write': 'Запись в Git',
  backups: 'Расписание копий и сохранение тестовых инстансов',
  migration: 'Перенос между серверами',
  logs: 'Журналы сервера и служб',
  requests: 'Сбор обращений',
  packages: 'Пакеты ОС',
  'dpkg-recovery': 'Завершение настройки dpkg',
  services: 'Управление службами',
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

const broader = {
  'app-deploy': 'apps',
  'app-logs': 'logs',
  'app-backups': 'backups',
  monitoring: 'services',
};
const also = {
  'git-write': 'connections',
  'dpkg-recovery': 'packages',
  'ssh-password': 'linux-users',
  'ssh-mfa': 'ssh-admin',
  'auto-deploy': 'app-deploy',
  'auto-cleanup': 'cleanup',
  'auto-restart': 'services',
};
export function hasGrant(node, key) {
  const limits = node?.snapshot?.privileges;
  if (limits?.error) return false;
  // Older agents do not publish a capability list. Keep their existing
  // checks, never offer them a newer settings command based on absent data.
  if (!Array.isArray(limits?.enabled)) return true;
  return limits.enabled.includes(key) || (!!broader[key] && limits.enabled.includes(broader[key]));
}
function minimum(key) {
  if (Object.hasOwn(broader, key) || key === 'compose-link') return 19;
  if (key.startsWith('ssh-') || key === 'host-cleanup' || key === 'dpkg-recovery') return 18;
  return 17;
}

export function restriction(
  node,
  key,
  {
    member = false,
    denied = false,
    control = true,
    busy = '',
    missing = '',
    unsupported = '',
    unavailable = false,
  } = {},
) {
  const label = labels[key];
  const reason = (kind, title, step, command = '') => ({
    kind,
    server: nodeName(node),
    key,
    title,
    step,
    command,
  });
  if (denied)
    return reason(
      'member',
      'Недостаточно прав у вашей учётной записи',
      'Попросите владельца панели проверить вашу роль и доступ к этому действию на выбранном сервере.',
    );
  if (!node || node.online === false || unavailable)
    return reason(
      'offline',
      'Нет связи с сервером',
      'Проверьте подключение и повторите проверку. До получения свежих данных действия недоступны.',
    );
  if (control && node.control === false)
    return reason(
      'observer',
      'Агент подключён только для наблюдения',
      'Управление требует согласия владельца панели и администратора этого сервера при подключении агента.',
    );
  if (unsupported) return reason('version', 'Версия агента не поддерживает действие', unsupported);
  // A standalone panel can record its own requests without a host executor.
  if (node.broker === false && !(key === 'requests' && node.local))
    return reason(
      'executor',
      'Нужен исполнитель Arivo',
      'Попросите администратора проверить установку Arivo и службу arivo-broker.socket на этом сервере.',
    );
  if (busy) return reason('busy', 'Действие временно недоступно', busy);
  if (missing) return reason('component', 'Нет необходимого компонента', missing);
  if (node.snapshot?.privileges?.readFailed)
    return reason(
      'unavailable',
      'Сервер не подтвердил разрешения',
      'Проверьте связь с исполнителем и повторите запрос.',
    );
  if (node.snapshot?.privileges?.error)
    return reason(
      'error',
      'Не удалось прочитать разрешения',
      'Попросите локального администратора проверить файл разрешений.',
      member ? '' : 'sudo arivo settings --show',
    );
  if (!Object.hasOwn(labels, key)) return null;
  const needs = [key, also[key]].filter((k) => k && !hasGrant(node, k));
  if (!needs.length) return null;
  if (member)
    return reason(
      'member',
      'Действие ограничено на этом сервере',
      'Обратитесь к владельцу панели. Он может проверить локальные разрешения и вашу роль.',
    );
  const version = /^v?0\.(\d+)\.(\d+)/.exec(node.version || '');
  const required = Math.max(...needs.map(minimum));
  const patch = key === 'dpkg-recovery' ? 1 : 0;
  if (
    !node.local &&
    version &&
    (Number(version[1]) < required ||
      (Number(version[1]) === required && Number(version[2]) < patch))
  )
    return reason(
      'version',
      'Обновите агент',
      `Для отдельного разрешения «${label}» нужны агент и исполнитель версии 0.${required}${patch ? '.' + patch : ''} или новее.`,
    );
  return reason(
    'policy',
    `Отключено · ${needs.map((k) => labels[k]).join(', ')}`,
    key === 'backups' && hasGrant(node, 'app-backups')
      ? 'Ручные копии и временное восстановление доступны. Для расписания, сохранения тестового инстанса и его удаления нужно отдельное разрешение администратора.'
      : key === 'services'
        ? 'Для перезапуска локальный администратор разрешает управление на сервере. Затем выберите режим для конкретной службы. Для записи истории управление не нужно.'
        : key === 'logs'
          ? 'Для чтения журналов внешних служб и сервера нужно отдельное разрешение локального администратора. Оно откроет системный журнал.'
          : key === 'apps'
            ? 'Чтобы разрешить удаление приложений, локальный администратор может выполнить команду на этом сервере. Выбор данных нужно подтвердить отдельно.'
            : 'Локальный администратор может разрешить это действие в терминале выбранного сервера.',
    'sudo arivo settings --enable ' + needs.join(','),
  );
}

export function explanation(issue) {
  return issue
    ? [issue.server + ' · ' + issue.title + '.', issue.step, issue.command]
        .filter(Boolean)
        .join(' ')
    : '';
}
