import test from 'node:test';
import assert from 'node:assert/strict';
import {
  appendSample,
  timeline,
  closestSample,
  restoreSamples,
  cpuShares,
  windowAt,
} from '../web/history.js';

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
test('reconnect fills only measured points, keeps newer pushes, and preserves a real outage', () => {
  const points = [
    { ts: 100, cpu: 1 },
    { ts: 150, cpu: 3 },
    { ts: 152, cpu: 4 },
  ];
  restoreSamples(
    points,
    100,
    150,
    [
      { ts: 1 },
      { ts: 100, cpu: 5 },
      { ts: 120, cpu: 2 },
      { ts: 110, cpu: 2 },
      { ts: 150, cpu: 9 },
      { ts: 151, cpu: 8 },
    ],
    3600,
  );
  assert.deepEqual(
    points.map((p) => p.ts),
    [100, 110, 120, 150, 152],
  );
  assert.equal(points.at(-2).cpu, 3);
  assert.equal(points.at(-1).cpu, 4);
  assert.deepEqual(
    timeline(points).points.filter((p) => p.gap),
    [{ ts: 135, from: 120, to: 150, gap: true }],
  );
  restoreSamples(points, 120, 150, [{ ts: 130 }, { ts: 140 }], 3600);
  assert.ok(!timeline(points).points.some((p) => p.gap));
});
test('backfill never mixes readings from the same minute or interpolates missing minutes', () => {
  const points = [
    { ts: 70, step: 60 },
    { ts: 255, step: 60 },
  ];
  restoreSamples(
    points,
    70,
    255,
    [60, 120, 240].map((ts) => ({ ts, step: 60 })),
    21600,
  );
  assert.deepEqual(
    points.map((p) => p.ts),
    [70, 120, 255],
  );
  assert.equal(timeline(points).points.filter((p) => p.gap).length, 1);
});

test('one core and whole machine shares use the same measured seconds and preserve zero', () => {
  assert.equal(cpuShares(2, 60, 4).one.toFixed(2), '3.33');
  assert.equal(cpuShares(2, 60, 4).host.toFixed(2), '0.83');
  assert.equal(cpuShares(60, 60, 4).host, 25);
  assert.deepEqual(cpuShares(0, 60, 4), { one: 0, host: 0 });
  assert.equal(cpuShares(60, 30, 4).host, 50);
  for (const input of [
    [2, 0, 4],
    [2, 60, 0],
    [null, 60, 4],
    [-1, 60, 4],
    [Infinity, 60, 4],
  ])
    assert.equal(cpuShares(...input), null);
});
test('a pinned instant follows its recorded interval across zoom without filling gaps', () => {
  const seconds = [
    { ts: 620, step: 10, cpu: 12.5 },
    { ts: 630, step: 10, cpu: 0 },
    { ts: 800, step: 10, cpu: 0 },
  ];
  const minutes = [
    { ts: 600, step: 60, cpu: 1.4 },
    { ts: 780, step: 60, cpu: 0 },
  ];
  assert.equal(windowAt(seconds, 620).cpu, 12.5);
  assert.equal(windowAt(minutes, 620).cpu, 1.4);
  assert.equal(windowAt(minutes, 660).gap, true);
  assert.equal(windowAt(seconds, 700).gap, true);
  assert.equal(windowAt(seconds, 797).cpu, 0);
  assert.equal(windowAt(minutes, 840), undefined);
  assert.equal(windowAt(seconds, 600), undefined);
});

test('the open minute keeps the selected reading and older agents cannot imply a duration', () => {
  const latest = { ts: 639, step: 2, cpu: 1.2, sample: true };
  const held = { ts: 620, step: 10, cpu: 12.5 };
  assert.equal(windowAt([latest], 620, held, 21600), held);
  assert.equal(
    windowAt(
      [
        { ts: 600, step: 60, cpu: 1.4 },
        { ...latest, ts: 660 },
      ],
      620,
      held,
      21600,
    ).cpu,
    1.4,
  );
  assert.equal(windowAt([{ ...latest, ts: 660 }], 620, held, 21600), undefined);
  const old = [];
  appendSample(old, { host: {}, ts: 620, cpu: 3 }, 21600);
  assert.equal(old[0].unknownDuration, true);
  assert.equal(windowAt(old, 630), undefined);
});
