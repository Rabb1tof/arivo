// The same timeline drives the line and its pointer/keyboard probe. Raw
// readings arrive every 2–10s, persisted history in 1 or 10 minute buckets.
const resolution = (range) => (range > 86400 ? 600 : range > 3600 ? 60 : 0);

export function appendSample(points, sample, range) {
  if (!sample?.ts || sample.ts < (points.at(-1)?.ts || 0)) return;
  const { ts, cpu, ram, disk, rx, tx, rd, wr } = sample;
  const step = resolution(range);
  const last = points.at(-1);
  if (last && (last.ts === ts || (step && Math.floor(last.ts / step) === Math.floor(ts / step)))) {
    points.pop();
  }
  // Keep the measurements, not an entire server inventory for every chart tick.
  const interval = Number.isFinite(sample.interval) && sample.interval > 0 ? sample.interval : null;
  points.push({
    ts,
    cpu,
    ram,
    disk,
    rx,
    tx,
    rd,
    wr,
    step: interval ? Math.max(1, Math.round(interval)) : step || 10,
    ...(interval ? { interval, sample: true } : sample.host ? { unknownDuration: true } : {}),
  });
  while (points.length > 2160 || points[0]?.ts < ts - range) points.shift();
}

export function missingInterval(left, right) {
  if (!left || !right || right.ts <= left.ts) return false;
  const step = Math.max(left.step || 10, right.step || 10);
  return step >= 60
    ? Math.floor(right.ts / step) - Math.floor(left.ts / step) > 1
    : right.ts - left.ts > 15;
}

// A reconnect may skip pushes while the agent continues recording. Only
// insert server samples inside the interrupted interval. Later pushes win.
export function restoreSamples(points, from, to, history, range) {
  const end = points.at(-1)?.ts;
  if (!end || end < to || from >= to) return;
  const readings = new Map(points.map((p) => [p.ts, p]));
  for (const p of history) {
    if (p.ts <= from || p.ts >= to || p.ts < end - range || readings.has(p.ts)) continue;
    if (
      p.step >= 60 &&
      (Math.floor(p.ts / p.step) === Math.floor(from / p.step) ||
        Math.floor(p.ts / p.step) === Math.floor(to / p.step))
    )
      continue;
    readings.set(p.ts, p);
  }
  points.splice(
    0,
    points.length,
    ...[...readings.values()].sort((a, b) => a.ts - b.ts).slice(-2160),
  );
}

export function timeline(samples) {
  if (!samples.length) return { points: [], positions: [] };
  const points = [];
  let previous;
  for (const sample of samples) {
    if (missingInterval(previous, sample)) {
      points.push({
        ts: (previous.ts + sample.ts) / 2,
        gap: true,
        from: previous.ts,
        to: sample.ts,
      });
    }
    points.push(sample);
    previous = sample;
  }
  const start = points[0].ts,
    width = points.at(-1).ts - start;
  const positions = points.map((point) => (width ? (point.ts - start) / width : 1));
  return { points, positions };
}

export function closestSample(positions, fraction) {
  let left = 0,
    right = positions.length - 1;
  while (left < right) {
    const mid = Math.floor((left + right) / 2);
    if (positions[mid] < fraction) left = mid + 1;
    else right = mid;
  }
  return left > 0 && fraction - positions[left - 1] < positions[left] - fraction ? left - 1 : left;
}

export function cpuShares(cpuSeconds, seconds, cores) {
  if (
    ![cpuSeconds, seconds, cores].every(Number.isFinite) ||
    cpuSeconds < 0 ||
    seconds <= 0 ||
    cores <= 0
  )
    return null;
  return { one: (cpuSeconds / seconds) * 100, host: (cpuSeconds / (seconds * cores)) * 100 };
}

export function windowAt(samples, at, original, range) {
  const { points } = timeline(samples);
  const exact = points.find((p) => p.ts === at && !p.gap);
  if (exact) return exact;
  // At the right edge the current minute has not closed yet. Retain the
  // measurement the user actually picked until the bucket is available.
  const last = samples.at(-1),
    bucket = resolution(range);
  if (
    bucket &&
    original &&
    !original.gap &&
    original.ts === at &&
    original.step < 60 &&
    last?.sample &&
    at <= last.ts &&
    Math.floor(at / bucket) === Math.floor(last.ts / bucket)
  )
    return original;
  return (
    points.find(
      (p) =>
        !p.gap &&
        !p.unknownDuration &&
        !p.sample &&
        p.step >= 60 &&
        p.ts <= at &&
        at < p.ts + p.step,
    ) ||
    points.find((p) => !p.gap && p.step < 60 && p.ts - p.step < at && at <= p.ts) ||
    points.find((p) => p.gap && p.from < at && at < p.to)
  );
}
