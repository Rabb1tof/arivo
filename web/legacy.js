// Older hubs returned a single Russian string. Keep this read-only adapter
// exact and separate from the catalogs. An explicit code always wins.
export function recoveryCode(reply) {
  if (Object.hasOwn(reply, 'code')) return typeof reply.code === 'string' ? reply.code : '';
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

// Preserve the extra review step with older executors. New replies list
// changed field IDs independently of the visible summary.
export function reviewIncludesComposeLogs(reply) {
  if (Object.hasOwn(reply, 'deployment_fields')) {
    if (
      !Array.isArray(reply.deployment_fields) ||
      !reply.deployment_fields.every((id) => typeof id === 'string')
    )
      throw Error('Сервер не подтвердил состав изменений. Проверьте запуск заново.');
    return reply.deployment_fields.includes('compose_logs');
  }
  return Object.keys(reply.deployment_review || {}).some((key) =>
    key.startsWith('Логи Compose · '),
  );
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
