// Older hubs returned a single Russian string. Keep this read-only adapter
// exact and separate from the catalogs. An explicit code always wins.
import { phrase, MessageError } from './language.js';

export function recoveryCode(reply) {
  if (Object.hasOwn(reply, 'code')) return typeof reply.code === 'string' ? reply.code : '';
  if (Object.hasOwn(reply, 'presentation')) return '';
  const message = reply.error;
  if (typeof message !== 'string') return '';
  if (message === 'Неизвестная операция') return 'unknown_operation';
  if (message === 'Проверьте состояние уже отправленного задания') return 'task_pending';
  if (
    message ===
    'Изменились хранилище, релиз или состояние запуска. Заново проверьте назначение и допустимый простой'
  )
    return 'backup_reconfirm';
  if (
    /^DNS → [:\da-fA-F.]+\. HTTPS пока недоступен(?:\. Проверьте A, AAAA, сертификат и TCP 443)?$/.test(
      message,
    )
  )
    return 'https_pending';
  if (
    message === 'Имя Linux занято или уже использовалось. Выберите другое.' ||
    message === 'Имя Linux занято записью, участником группы или каталогом. Выберите другое имя' ||
    message ===
      'Имя уже использовалось. Выберите другое имя, чтобы не передать доступ от прежней записи' ||
    message ===
      'Имя зарезервировано. Реестр не подтверждает удаление именно группы. Выберите новое имя. Это возможно после переименования, прерванной операции или обновления старой версии' ||
    message ===
      'Прежнее имя или GID связаны с записью, процессом или правами. Выберите другое имя группы'
  )
    return 'linux_name_taken';
  if (
    message === 'Системная запись или доступ администратора. Изменение из панели запрещено.' ||
    message === 'Имя или номер уже используется системой либо недоступна проверка NSS'
  )
    return 'linux_name';
  return '';
}

// Only for redacted deployment summaries produced by the executor.
// Never pass in raw command input or use the result to select an action.
export function commandSummary(summary) {
  if (summary === 'без команды') return phrase('command.none');
  if (summary === 'собственная команда, содержимое скрыто' || summary === 'параметры скрыты')
    return phrase('command.hidden');
  const end = ' (часть аргументов скрыта)';
  if (typeof summary === 'string' && summary.endsWith(end))
    return phrase('command.partial', { command: summary.slice(0, -end.length) });
  return summary;
}

// Preserve the extra review step with older executors. New replies list
// changed field IDs independently of the visible summary.
export function reviewIncludesComposeLogs(reply) {
  if (Object.hasOwn(reply, 'deployment_fields')) {
    if (
      !Array.isArray(reply.deployment_fields) ||
      !reply.deployment_fields.every((id) => typeof id === 'string')
    )
      throw new MessageError(phrase('deploy.fields_missing'));
    return reply.deployment_fields.includes('compose_logs');
  }
  return Object.keys(reply.deployment_review || {}).some((key) =>
    key.startsWith('Логи Compose · '),
  );
}

// UTC in an old SSH title can refer to an expiring key. Only the exact
// historical form qualifies. Never use these hints for routing or access.
export function legacySshLine(line) {
  if (typeof line !== 'string') return null;
  const part = line.match(
    /^(?:SSH · (?:[^·\n]+ · )?)?(\d{4}-\d\d-\d\d) (\d\d:\d\d(?::\d\d)?) UTC · (.+)$/,
  );
  if (!part) return null;
  const iso = part[1] + 'T' + part[2];
  const date = new Date(iso + 'Z');
  if (!Number.isFinite(date.getTime()) || date.toISOString().slice(0, iso.length) !== iso)
    return null;
  return {
    text: part[3],
    at: date.getTime() / 1000,
    expiry:
      /^Срок ключа пользователя (?!\.{1,2} )[a-zA-Z0-9._][a-zA-Z0-9._-]{0,63} (истёк|истекает)$/.test(
        part[3],
      ),
  };
}

// Only historical notices lack a destination. These hints may open a
// read-only page. They can never authorize or confirm an operation.
export function updateDestination(row) {
  if (row.destination) return row.destination;
  const title = row.title || '';
  if (title.startsWith('Проверено записей поддержки')) return 'security';
  if (title.startsWith('Доступен каталог шаблонов')) return 'templates';
  if (/^(Обновление Arivo|Предрелиз Arivo|Канал обновлений Arivo)/.test(title)) return 'panel';
  if (/(обновление ОС|обновление пакетов|Проверены установленные версии)/i.test(title))
    return 'system';
  return 'updates';
}

// An old build failure can expose a link to the latest retained build
// log. Never infer a permission, an instance ID or a command from prose.
const legacyBuildFailures = new Set([
  'Docker не может создать слой OverlayFS. Проверьте раздел /var/lib/containerd. Для вложенного Docker вынесите /var/lib/containerd и /var/lib/docker на отдельные тома.',
  'Не удалось собрать Docker-образ. Скачайте журнал сборки.',
  'Для сборки Docker не хватает места или свободных inode. Проверьте диск.',
  'Docker не смог загрузить базовый образ. Проверьте имя, тег, сеть и доступ к реестру.',
]);

export function hasBuildLog(row) {
  if (row.kind !== 'error' || row.outcome !== 'failed' || typeof row.target !== 'string')
    return false;
  const fields = row.target.split(':');
  if (
    fields.length !== 2 ||
    !fields.every((v) => /^[a-z][a-z0-9-]{0,39}$/.test(v) && !v.endsWith('-'))
  )
    return false;
  if (Object.hasOwn(row, 'build_log')) return row.build_log === true;
  return row.presentation == null && legacyBuildFailures.has(row.reason);
}

// Suppress the repeated Moscow clock in the original Russian record.
// Never derive cleanup mode, file selection or approval from this wording.
export function legacyCleanup(message, label) {
  return message.replace(/^(Автоочистка|Отчёт) · \d\d:\d\d МСК · /, label ? '$1 · ' : '');
}

// Only old support summaries use these two generated lines. A new
// warning or a longer sentence with the same prefix remains visible.
export function legacyReportWarning(text) {
  if (
    text ===
    'Срок относится к стандартной поддержке выпуска. Расширенные подписки и исключения отдельных пакетов требуют сверки.'
  )
    return phrase('advisory.legacy_period');
  const missing = typeof text === 'string' && /^Инстансов без ответа · ([0-9]{1,9})$/.exec(text);
  if (missing) return phrase('advisory.partial', { count: Number(missing[1]) });
  return text;
}

export function isLoginEntry(row) {
  return (
    row.kind === 'security' &&
    (row.target === 'login' ||
      (!row.target &&
        !row.outcome &&
        /^(Вход владельца|Неудачная попытка входа)/.test(row.message)))
  );
}

// The compatibility summary is a presentation map, separate from the
// operation ID. New receipts include facts from the validated proposal.
export function reviewContext(row) {
  if (row.review_context != null) return row.review_context;
  if (row.operation === 'node.save-cleanup') {
    return {
      kind: 'cleanup',
      automatic: row.summary?.['После сохранения']?.startsWith('Автоочистка · ') === true,
    };
  }
  if (row.operation === 'panel.placement-start' || row.operation === 'panel.placement-stop') {
    return {
      kind: 'placement',
      instance: row.summary?.['Инстанс'],
      parallel_required:
        row.operation === 'panel.placement-start' && !!row.summary?.['Параллельный запуск'],
    };
  }
  return null;
}

export function placementHead(summary, parallel) {
  const head = [];
  for (const key of [
    'Инстанс',
    'Сценарий',
    'Исходный сервер',
    'Источник при проверке',
    'Серверы назначения',
    'Последствия',
  ]) {
    if (summary[key]) head.push([key, summary[key]]);
    delete summary[key];
  }
  if (parallel) delete summary['Параллельный запуск'];
  return head;
}
