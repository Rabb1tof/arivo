import test from 'node:test';
import assert from 'node:assert/strict';
import { appendSample, timeline, closestSample } from '../web/history.js';

test('a late sample cannot replace a newer reading or duplicate its timestamp', () => {
  const values = [];
  for (const ts of [10, 12, 14, 14, 11]) appendSample(values, { ts, cpu: ts }, 3600);
  appendSample(values, { ts: 14, cpu: 0, services: { large: true } }, 3600);
  assert.deepEqual(
    values.map((p) => p.ts),
    [10, 12, 14],
  );
  assert.equal(values.at(-1).cpu, 0);
  assert.ok(!('services' in values.at(-1)));
  appendSample(values, { ts: 3613 }, 3600);
  assert.deepEqual(
    values.map((p) => p.ts),
    [14, 3613],
  );
});

test('a full day and a week survive extended live viewing without dropping older history', () => {
  for (const [range, step] of [
    [86400, 60],
    [604800, 600],
  ]) {
    const values = [];
    for (let ts = step; ts <= range + 3600; ts += 2) appendSample(values, { ts }, range);
    assert.ok(values.length <= range / step + 1);
    assert.ok(values[0].ts >= 3600 && values[0].ts < 3600 + step);
    assert.equal(values.at(-1).ts, range + 3600);
  }
});

test('an outage breaks the curve while ordinary background readings stay connected', () => {
  const live = timeline([
    { ts: 2, cpu: 1 },
    { ts: 12, cpu: 0 },
    { ts: 52, cpu: 2 },
  ]);
  assert.deepEqual(live.positions, [0, 0.2, 0.6, 1]);
  assert.equal(live.points[1].cpu, 0);
  assert.equal(live.points[2].gap, true);
  assert.equal(live.points[2].cpu, undefined);
  const db = timeline([
    { ts: 60, step: 60 },
    { ts: 120, step: 60 },
    { ts: 240, step: 60 },
    { ts: 299, step: 10 },
  ]);
  assert.deepEqual(
    db.points.filter((p) => p.gap).map((p) => p.ts),
    [180],
  );
  assert.deepEqual(timeline([]), { points: [], positions: [] });
});

test('the chart probe follows elapsed time across mixed resolutions and clamps both edges', () => {
  const { positions } = timeline([
    { ts: 60, step: 60 },
    { ts: 120, step: 60 },
    { ts: 122 },
    { ts: 124 },
  ]);
  assert.deepEqual(positions, [0, 60 / 64, 62 / 64, 1]);
  assert.equal(closestSample(positions, -1), 0);
  assert.equal(closestSample(positions, 0.7), 1);
  assert.equal(closestSample(positions, 0.97), 2);
  assert.equal(closestSample(positions, 1.3), 3);
  assert.equal(closestSample([1], 0.2), 0);
});
