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
