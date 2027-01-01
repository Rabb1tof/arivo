import test from 'node:test';
import assert from 'node:assert/strict';
import { dockerState, mergeInventory, serviceMatches, portText } from '../web/docker-state.js';

import { usePanelLanguage } from './panel_locale.mjs';

usePanelLanguage('ru');
const row = {
  kind: 'docker',
  name: 'api',
  id: 'docker:api',
  description: 'demo/shop:1.4',
  state: 'running',
  running: true,
  docker: {
    id: 'abcd' + '0'.repeat(60),
    health: 'unhealthy',
    ports: [{ address: '::1', host: 8080, port: 80, protocol: 'tcp' }],
    domains: ['shop.test'],
  },
};

test('Docker process and readiness stay independent and ambiguous phases never grant start', () => {
  for (const [state, action] of Object.entries({
    created: 'start',
    exited: 'start',
    running: 'stop',
    restarting: undefined,
    dead: undefined,
    paused: undefined,
    removing: undefined,
    unexpected: undefined,
  })) {
    assert.equal(dockerState({ ...row, state, running: state === 'running' }).action, action);
  }
  assert.equal(dockerState({ ...row, docker: null }).action, undefined);
  assert.equal(dockerState({ ...row, stale: true }).action, undefined);
  assert.equal(dockerState(row).attention, true);
  for (const health of ['none', 'starting', 'healthy', null]) {
    const status = dockerState({ ...row, docker: { ...row.docker, health } });
    assert.equal(status.attention, false);
    assert.equal(String(status.label), 'Запущен');
  }
});
test('Docker actions, probe results and exit evidence keep their identities across viewers', () => {
  const snapshot = dockerState(row);
  const end = {
    ...row,
    state: 'exited',
    running: false,
    docker: { ...row.docker, completion: { code: 137, oom: false, at: '2026-01-01' } },
  };
  const message = exitReason(end);
  for (const [tag, running, failed, unknown] of [
    ['de', 'Läuft', 'fehlgeschlagen', 'Ursache nicht bestätigt'],
    ['en', 'Running', 'failed', 'Cause unconfirmed'],
    ['ru', 'Запущен', 'не прошла', 'Причина не подтверждена'],
  ]) {
    usePanelLanguage(tag);
    assert.equal(String(snapshot.label), running);
    assert.ok(String(snapshot.health).includes(failed));
    assert.equal(dockerState(row).action, 'stop');
    assert.equal(dockerState(end).action, 'start');
    assert.equal(String(message), unknown);
    assert.ok(String(problems(end)[0]).includes('137'));
    assert.equal(problems(end).length, 1);
  }
});
test('Docker ports match exact numbers, protocol and bracketed IPv6 without collapsing replicas', () => {
  const other = {
    ...row,
    docker: {
      ...row.docker,
      id: 'abcd' + '1'.repeat(60),
      ports: [{ port: 80, host: 18080, protocol: 'tcp' }],
    },
  };
  assert.deepEqual(
    [row, other].filter((s) => serviceMatches(s, '8080')),
    [row],
  );
  assert.equal(portText(row.docker.ports[0]), '[::1]:8080 → 80/tcp');
  for (const q of ['abcd', 'demo/SHOP:1.4', '80/tcp', 'shop.test'])
    assert.equal([row, other].filter((s) => serviceMatches(s, q)).length, 2);
  assert(serviceMatches(row, '8080/tcp'));
  assert(!serviceMatches(row, '8080/udp'));
  assert(!serviceMatches(other, '8080/tcp'));
});
test('search folds localized display text while Docker identifiers keep exact meaning', () => {
  const service = { ...row, name: 'Straße · ёлка', stack: 'Gebu\u0308hr' };
  for (const tag of ['en', 'de', 'ru']) {
    usePanelLanguage(tag);
    assert(serviceMatches(service, 'STRASSE'));
    assert(serviceMatches(service, 'ЁЛКА'));
    assert(serviceMatches(service, 'Gebühr'));
    assert(serviceMatches(service, '8080/TCP'));
    assert(!serviceMatches(service, '80/UDP'));
    assert(!serviceMatches(service, '808'));
    assert.equal(service.name, 'Straße · ёлка');
    assert.equal(service.docker.id, row.docker.id);
  }
});
test('partial Docker inventory preserves stale rows, replacement and successful empty reset them', () => {
  const snapshot = (items, complete) => ({
    items,
    sources: { docker: { complete, available: true, at: 1 } },
  });
  const old = snapshot([row], true);
  const gap = mergeInventory(snapshot([], false), old);
  assert.equal(gap.items[0].stale, true);
  assert.equal(mergeInventory(snapshot([], true), gap).items.length, 0);
  assert.equal(mergeInventory(snapshot([], false), null).items.length, 0);
  const replacement = { ...row, docker: { id: 'd'.repeat(64) } };
  assert.deepEqual(mergeInventory(snapshot([replacement], false), old).items, [
    { ...replacement, stale: true },
  ]);
  assert.equal(old.items[0].stale, undefined);
});

import {
  composeGroups,
  problems,
  exitReason,
  mountConsumers,
  portScope,
} from '../web/docker-state.js';

const composeItem = (name, service, props = {}) => ({
  ...row,
  id: 'docker:' + name,
  name,
  stack: 'shop',
  docker: {
    ...row.docker,
    id: name.padEnd(64, 'a'),
    service,
    engine: 'one',
    origin: 'first',
    health: 'healthy',
    ...props,
  },
});
test('Compose membership uses engine, node and labels, preserving replica and one-off semantics', () => {
  const front = composeItem('custom', 'api', { health: 'unhealthy' });
  const api = composeItem('api-2', 'api');
  const db = composeItem('db', 'db');
  const worker = {
    ...composeItem('worker', 'worker', { health: 'unhealthy' }),
    running: false,
    state: 'restarting',
  };
  const job = {
    ...composeItem('job', 'run', { oneoff: true, completion: { code: 0, at: '2026-01-01' } }),
    state: 'exited',
    running: false,
  };
  const items = [front, api, db, worker, job];
  assert.equal(problems(worker).length, 2);
  assert.deepEqual(problems(job), []);
  assert.equal(String(exitReason(job)), 'Штатное завершение');
  const { groups, single } = composeGroups('local', [
    ...items,
    { ...row, name: 'shop-fake-1' },
    composeItem('other', 'db', { engine: 'two' }),
  ]);
  assert.equal(single.length, 1);
  assert.equal(groups.length, 2);
  const g = groups[0];
  assert.equal(g.items.length, 5);
  assert.equal(g.total, 3);
  assert.equal(g.affected, 2);
  assert.equal(g.running, 3);
  assert.notEqual(g.key, composeGroups('remote', items).groups[0].key);
  assert.equal([...g.roles.values()][0].items.length, 2);
  front.docker.health = 'healthy';
  assert.equal(composeGroups('local', items).groups[0].affected, 1);
  db.docker.origin = 'other';
  assert(composeGroups('local', items).groups[0].incomplete);
  const partial = composeGroups(
    'local',
    items.map((s) => ({ ...s, stale: true })),
  ).groups[0];
  assert.equal(partial.affected, 0);
  assert(partial.incomplete);
});
test('Exit code is not an OOM verdict and volumes match by identity across stopped consumers', () => {
  const mount = { source: 'store', kind: 'volume', key: 'physical' };
  const api = composeItem('api', 'api', { mounts: [mount] });
  const done = {
    ...composeItem('done', 'job', { completion: { code: 137, at: '2026-01-01' }, mounts: [mount] }),
    state: 'exited',
    running: false,
  };
  assert.match(String(exitReason(done)), /не подтверждена/);
  done.docker.completion.oom = true;
  assert.match(String(exitReason(done)), /OOM/);
  assert.equal(exitReason({ ...done, state: 'created' }), '');
  const another = composeItem('new', 'other', { mounts: [{ ...mount, key: 'another' }] });
  const hidden = composeItem('hidden', 'hidden', { engine: 'two', mounts: [mount] });
  assert.deepEqual(mountConsumers([api, done, another, hidden], api, mount), [api, done]);
  assert.equal(mountConsumers([api], api, { kind: 'bind', source: null }).length, 0);
  assert.match(String(portScope({ port: 80 })), /без публикации/);
  for (const address of ['127.0.0.1', '::1'])
    assert.match(String(portScope({ address, host: 8080 })), /Только/);
  for (const address of ['0.0.0.0', '::'])
    assert.match(String(portScope({ address, host: 8080 })), /не проверен/);
});
