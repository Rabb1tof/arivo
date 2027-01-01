import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { labels, hasGrant, restriction, explanation } from '../web/access-rules.js';

import { usePanelLanguage } from './panel_locale.mjs';
usePanelLanguage('ru');
const basic = ['app-logs', 'app-backups', 'app-deploy', 'connections', 'monitoring'];
const server = (enabled = basic) => ({
  name: 'Atlas',
  version: '0.20.0-rc.1',
  control: true,
  online: true,
  snapshot: { privileges: { enabled } },
});

test('each server permission has a title and an actionable, narrowly scoped reason', () => {
  const source = readFileSync(new URL('../src/local_policy.rs', import.meta.url), 'utf8');
  const keys = [...source.matchAll(/^    [A-Za-z]+, "([a-z-]+)", "/gm)].map((m) => m[1]).sort();
  assert.ok(keys.length >= 35);
  assert.deepEqual(Object.keys(labels).sort(), keys);
  for (const key of keys) {
    const issue = restriction(server([]), key);
    assert.equal(issue.kind, 'policy');
    assert.match(issue.command, /^sudo arivo settings --enable [a-z-]+(,[a-z-]+)?$/);
    assert.equal(issue.command.split(' ').pop().split(',')[0], key);
    assert.equal(restriction(server(keys), key), null);
    assert.ok(String(explanation(issue)).includes('Atlas'));
    const asMember = restriction(server([]), key, { member: true, denied: true });
    assert.equal(asMember.kind, 'member');
    assert.doesNotMatch(String(explanation(asMember)), /sudo|--enable/);
  }
  assert.equal(restriction(server([]), 'unknown'), null);
  const previous = restriction({ ...server(['network']), version: '0.19.0-rc.1' }, 'route-targets');
  assert.equal(previous.kind, 'version');
  assert.equal(previous.command, '');
  assert.equal(
    restriction(server(['network']), 'route-targets').command,
    'sudo arivo settings --enable route-targets',
  );
  assert.equal(
    restriction(server(['route-targets']), 'route-targets').command,
    'sudo arivo settings --enable network',
  );
  assert.equal(
    restriction(server([]), 'ssh-mfa').command,
    'sudo arivo settings --enable ssh-mfa,ssh-admin',
  );
  assert.equal(
    restriction(server(['packages']), 'dpkg-recovery').command,
    'sudo arivo settings --enable dpkg-recovery',
  );
  assert.equal(
    restriction(server(), 'auto-deploy').command,
    'sudo arivo settings --enable auto-deploy',
  );
  assert.equal(
    restriction(server(['auto-deploy']), 'auto-deploy').command,
    'sudo arivo settings --enable app-deploy',
  );
});

test('one decision per server has three explanations without widening authority', () => {
  const refusals = Object.keys(labels).map((key) => [
    key,
    restriction(server([]), key),
    restriction(server([]), key, { member: true }),
  ]);
  const version = restriction({ ...server([]), version: '0.18.0' }, 'dpkg-recovery');
  const hidden = restriction(server([]), 'ssh-admin', { member: true, denied: true });
  for (const [tag, disabled, role] of [
    ['de', 'Deaktiviert', 'Konto'],
    ['en', 'Disabled', 'account'],
    ['ru', 'Отключено', 'учётной записи'],
  ]) {
    usePanelLanguage(tag);
    for (const [key, owner, member] of refusals) {
      const reason = String(explanation(owner));
      assert.ok(reason.includes(disabled + ' · ' + String(labels[key])), reason);
      assert.ok(reason.endsWith(owner.command));
      assert.equal(owner.command, restriction(server([]), key).command);
      assert.equal(owner.kind, 'policy');
      assert.equal(member.kind, 'member');
      assert.doesNotMatch(String(explanation(member)), /sudo|--enable/);
    }
    assert.ok(String(explanation(hidden)).includes(role));
    assert.doesNotMatch(String(explanation(hidden)), /sudo|--enable/);
    assert.equal(version.kind, 'version');
    assert.ok(String(version.step).includes('0.18.1'));
  }
});
test('basic is distinct from full grants, observer, missing tools and unsupported versions', () => {
  for (const [subset, whole] of [
    ['app-deploy', 'apps'],
    ['app-logs', 'logs'],
    ['app-backups', 'backups'],
    ['monitoring', 'services'],
  ]) {
    assert(hasGrant(server(), subset));
    assert(!hasGrant(server(), whole));
    assert(hasGrant(server([whole]), subset));
    assert.equal(restriction(server(), subset), null);
    assert.equal(restriction({ ...server([]), version: '0.18.1-rc.2' }, subset).kind, 'version');
    assert.equal(restriction({ ...server([whole]), version: '0.18.1-rc.2' }, subset), null);
  }
  const denied = server([]);
  assert.equal(restriction({ ...denied, version: '0.18.0' }, 'dpkg-recovery').kind, 'version');
  for (const [kind, node, extra] of [
    ['offline', { ...denied, control: false, online: false }, {}],
    ['observer', { ...denied, control: false }, {}],
    ['executor', { ...denied, broker: false }, {}],
    ['member', denied, { member: true }],
    ['busy', denied, { busy: 'Завершите операцию.' }],
    ['component', denied, { missing: 'Установите Docker на сервере.' }],
    ['version', denied, { unsupported: 'Нужен новый агент для проверки контейнера.' }],
    ['unavailable', { ...denied, snapshot: { privileges: { readFailed: true, error: true } } }, {}],
  ]) {
    const issue = restriction(node, 'services', extra);
    assert.equal(issue.kind, kind);
    assert.equal(issue.command, '');
    assert.doesNotMatch(String(explanation(issue)), /--enable|--profile all/);
  }
  assert.equal(restriction({ ...server(), control: false }, 'app-logs', { control: false }), null);
  const standalone = { local: true, online: true, control: true, broker: false };
  assert.equal(restriction(standalone, 'requests'), null);
  assert.equal(restriction(standalone, 'network').kind, 'executor');
  assert.equal(restriction({ ...server([]), local: true }, 'requests').kind, 'policy');
  const invalid = { ...denied, snapshot: { privileges: { error: true, enabled: ['services'] } } };
  assert(!hasGrant(invalid, 'services'));
  assert.equal(restriction(invalid, 'services').command, 'sudo arivo settings --show');
  assert.equal(restriction(invalid, 'services', { member: true }).command, '');
});
