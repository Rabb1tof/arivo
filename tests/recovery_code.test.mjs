import assert from 'node:assert/strict';
import test from 'node:test';
import {
  hasBuildLog,
  commandSummary,
  legacyReportWarning,
  legacySshLine,
  recoveryCode,
  reviewIncludesComposeLogs,
  updateDestination,
  isLoginEntry,
  reviewContext,
} from '../web/legacy.js';

import { usePanelLanguage } from './panel_locale.mjs';

test('legacy command descriptions keep reviewed tokens separate from presentation', () => {
  const summary = commandSummary('node … (часть аргументов скрыта)');
  const hidden = commandSummary('собственная команда, содержимое скрыто');
  const omitted = commandSummary('без команды');
  for (const [tag, partial, privateText, none] of [
    [
      'de',
      'node … (einige Argumente ausgeblendet)',
      'Eigener Befehl, Inhalt ausgeblendet',
      'Kein Befehl',
    ],
    ['en', 'node … (some arguments hidden)', 'Custom command, contents hidden', 'No command'],
    [
      'ru',
      'node … (часть аргументов скрыта)',
      'собственная команда, содержимое скрыто',
      'без команды',
    ],
  ]) {
    usePanelLanguage(tag);
    assert.equal(String(summary), partial);
    assert.equal(String(hidden), privateText);
    assert.equal(String(omitted), none);
    assert.equal(commandSummary('node app.js'), 'node app.js');
    assert.equal(commandSummary(undefined), undefined);
  }
});

test('legacy SSH timestamps distinguish sign-ins and exact expiration notices', () => {
  const line = '2027-01-03 14:32:19 UTC · ';
  const at = Date.UTC(2027, 0, 3, 14, 32, 19) / 1000;
  const login = 'Вход root · 192.0.2.3';
  for (const prefix of ['', 'SSH · ', 'SSH · qa-2 · ']) {
    assert.deepEqual(legacySshLine(prefix + line + login), { at, text: login, expiry: false });
    for (const name of ['user-a', '.svc', 'AM001', 'test.2']) {
      const text = 'Срок ключа пользователя ' + name + ' истекает';
      assert.deepEqual(legacySshLine(prefix + line + text), { at, text, expiry: true });
      assert.equal(legacySshLine(prefix + line + text + ' · arbitrary note').expiry, false);
    }
  }
  assert.equal(legacySshLine('2027-01-03 14:32 UTC · ' + login).at, at - 19);
  assert.equal(legacySshLine('2027-02-29 19:45 UTC · ' + login), null);
  assert.equal(legacySshLine('2027-01-01 32:04 UTC · ' + login), null);
  assert.equal(legacySshLine('other · ' + line + login), null);
  assert.equal(legacySshLine(null), null);
});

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
    assert.equal(recoveryCode({ error, presentation: { key: 'server.api.denied', args: {} } }), '');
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

test('only an explicit marker or a known old build reason offers log evidence', () => {
  const row = {
    kind: 'error',
    target: 'api:prod',
    outcome: 'failed',
    reason: 'Не удалось собрать Docker-образ. Скачайте журнал сборки.',
  };
  assert.equal(hasBuildLog(row), true);
  assert.equal(hasBuildLog({ ...row, reason: row.reason + ' again' }), false);
  assert.equal(hasBuildLog({ ...row, presentation: { key: 'deploy.failed' } }), false);
  for (const build_log of [false, null, 1, 'true'])
    assert.equal(hasBuildLog({ ...row, build_log }), false);
  for (const reason of ['OverlayFS', 'Сборка', 'Failed', 'Fehler']) {
    assert.equal(hasBuildLog({ ...row, reason }), false);
    assert.equal(hasBuildLog({ ...row, reason, build_log: true }), true);
  }
  for (const change of [
    { target: 'other/host:prod' },
    { target: 'api:prod:bad' },
    { target: 'api:-' },
    { target: 'A:prod' },
    { kind: 'deploy' },
    { outcome: 'done' },
    { outcome: 'unknown' },
  ]) {
    assert.equal(hasBuildLog({ ...row, ...change, build_log: true }), false);
  }
});
test('only known old support notices are replaced, without hiding unrelated warnings', () => {
  const original = 'Инстансов без ответа · 11';
  const line = legacyReportWarning(original);
  const support =
    'Срок относится к стандартной поддержке выпуска. Расширенные подписки и исключения отдельных пакетов требуют сверки.';
  for (const [tag, period] of [
    ['de', 'Support'],
    ['en', 'support'],
    ['ru', 'поддержке'],
  ]) {
    usePanelLanguage(tag);
    assert.match(String(line), /11/);
    assert.ok(String(legacyReportWarning(support)).includes(period));
    for (const different of [
      'Срок относится к другой записи',
      original + ' errors',
      'Инстансов без ответа · 7 <b>',
      support + ' Note',
    ]) {
      assert.equal(legacyReportWarning(different), different);
    }
  }
});
test('typed destinations and login outcomes win over legacy titles', () => {
  for (const [title, page] of [
    ['Проверено записей поддержки · 2', 'security'],
    ['Доступен каталог шаблонов · 5', 'templates'],
    ['Предрелиз Arivo · 0.18', 'panel'],
    ['Запланировано обновление ОС', 'system'],
    ['Something else', 'updates'],
  ]) {
    assert.equal(updateDestination({ title }), page);
    assert.equal(updateDestination({ title, destination: 'updates' }), 'updates');
    assert.equal(updateDestination({ title: 'Different wording', destination: page }), page);
  }
  const record = { kind: 'security', message: 'Неудачная попытка входа' };
  assert.equal(isLoginEntry(record), true);
  assert.equal(isLoginEntry({ ...record, target: 'account' }), false);
  assert.equal(isLoginEntry({ ...record, target: 'login', message: 'Login attempt' }), true);
  assert.equal(isLoginEntry({ ...record, kind: 'service' }), false);
});

test('receipt warnings come from the validated context and support historical summaries', () => {
  const cleanup = {
    operation: 'node.save-cleanup',
    summary: { 'После сохранения': 'Автоочистка · Ежедневно' },
  };
  assert.equal(reviewContext(cleanup).automatic, true);
  assert.equal(
    reviewContext({ ...cleanup, review_context: { kind: 'cleanup', automatic: false } }).automatic,
    false,
  );
  const placement = {
    operation: 'panel.placement-start',
    summary: { Инстанс: 'site:prod', 'Параллельный запуск': 'warning' },
  };
  assert.deepEqual(reviewContext(placement), {
    kind: 'placement',
    instance: 'site:prod',
    parallel_required: true,
  });
  assert.equal(
    reviewContext({ ...placement, operation: 'panel.placement-stop' }).parallel_required,
    false,
  );
  assert.equal(reviewContext({ ...placement, operation: 'other' }), null);
  const latest = { kind: 'placement', instance: 'site:next', parallel_required: false };
  assert.deepEqual(reviewContext({ ...placement, review_context: latest }), latest);
});
