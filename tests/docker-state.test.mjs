import test from 'node:test';
import assert from 'node:assert/strict';
import { dockerState, mergeInventory, serviceMatches, portText } from '../web/docker-state.js';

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
    assert.equal(status.label, 'Запущен');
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
