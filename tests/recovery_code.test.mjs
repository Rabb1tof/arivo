import assert from 'node:assert/strict';
import test from 'node:test';
import { recoveryCode, reviewIncludesComposeLogs } from '../web/legacy.js';

test('a recovery hint takes precedence over any wording', () => {
  for (const error of ['Ziel geändert', 'Backup changed', 'Неизвестная операция']) {
    assert.equal(recoveryCode({ code: 'backup_reconfirm', error }), 'backup_reconfirm');
    assert.equal(recoveryCode({ code: 'future', error }), 'future');
    assert.equal(recoveryCode({ code: null, error }), '');
  }
});

test('legacy compatibility accepts only known errors', () => {
  for (const [error, code] of [
    ['DNS → 192.0.2.2. HTTPS пока недоступен', 'https_pending'],
    ['Неизвестная операция', 'unknown_operation'],
    ['Проверьте состояние уже отправленного задания', 'task_pending'],
    [
      'Изменились хранилище, релиз или состояние запуска. Заново проверьте назначение и допустимый простой',
      'backup_reconfirm',
    ],
    ['Имя Linux занято или уже использовалось. Выберите другое.', 'linux_name_taken'],
    ['Системная запись или доступ администратора. Изменение из панели запрещено.', 'linux_name'],
  ]) {
    assert.equal(recoveryCode({ error }), code);
    assert.equal(recoveryCode({ error: 'Other · ' + error }), '');
    assert.equal(recoveryCode({ error: error + ' again' }), '');
  }
  assert.equal(recoveryCode({ error: [] }), '');
  assert.equal(recoveryCode({ error: 'Заново проверьте назначение' }), '');
});

test('Compose log review uses explicit field IDs in every language', () => {
  for (const label of ['Compose logs · api', 'Логи Compose · api', 'Compose-Protokolle · api']) {
    const reply = { deployment_review: { [label]: 'local' } };
    assert.equal(
      reviewIncludesComposeLogs({ ...reply, deployment_fields: ['compose_logs'] }),
      true,
    );
    assert.equal(reviewIncludesComposeLogs({ ...reply, deployment_fields: ['image'] }), false);
    assert.throws(() => reviewIncludesComposeLogs({ ...reply, deployment_fields: 'compose_logs' }));
  }
  assert.equal(
    reviewIncludesComposeLogs({ deployment_review: { 'Логи Compose · api': 'local' } }),
    true,
  );
  assert.equal(
    reviewIncludesComposeLogs({ deployment_review: { 'Other · Логи Compose · api': 'local' } }),
    false,
  );
  assert.equal(reviewIncludesComposeLogs({}), false);
});
