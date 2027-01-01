import test from 'node:test';
import assert from 'node:assert/strict';
import { LogSelection, parseLogLine, compareLogRows } from '../web/log-selection.js';

const replica = (service, n, id) => ({
  name: service + '-' + n,
  id: 'docker:' + service + '-' + n,
  docker: { id, service },
});
test('An empty explicit selection never means all, even after re-reading the group', () => {
  for (const size of [0, 1, 3, 4, 5, 6, 20]) {
    const all = Array.from({ length: size }, (_, i) => replica('worker', i, String(i)));
    const choice = new LogSelection(all);
    assert.deepEqual(choice.selected(), []);
    choice.all(true);
    assert.equal(choice.selected().length, size);
    choice.all(false);
    choice.replace(all);
    assert.deepEqual(choice.selected(), []);
  }
});
test('Role follows replicas, a pinned ID never follows a namesake', () => {
  const front = replica('front', 1, 'a'),
    one = replica('api', 1, 'b'),
    two = replica('api', 2, 'c');
  const scope = new LogSelection([front, one, two], [one.id], true);
  assert.deepEqual(scope.selected(), [one, two]);
  const next = replica('api', 2, 'd');
  scope.replace([one, next]);
  assert.deepEqual(scope.selected(), [one, next]);
  scope.toggle('service:api', 'b');
  assert.deepEqual(scope.selected(), [next]);
  scope.replace([one, two]);
  assert.deepEqual(scope.selected(), []);
});
test('Timestamps include timezone and fractions, identical messages across sources survive', () => {
  const a = replica('api', 1, 'a'),
    b = replica('api', 2, 'b');
  const lines = [
    parseLogLine(a, '2026-01-01T10:01:02.000000201Z same', 1),
    parseLogLine(b, '2026-01-01T13:01:02.000000200+03:00 same', 2),
    parseLogLine(a, '2026-01-01T10:01:02.000000201Z same', 3),
    parseLogLine(b, 'opaque text', 4),
  ].sort(compareLogRows);
  assert.deepEqual(
    lines.map((l) => l.seq),
    [2, 1, 3, 4],
  );
  assert(lines.every((l) => !l.level));
  assert.equal(lines.at(-1).ts, null);
});
