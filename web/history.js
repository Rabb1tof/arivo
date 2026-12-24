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
  points.push({ ts, cpu, ram, disk, rx, tx, rd, wr, step: step || 10 });
  while (points.length > 2160 || points[0]?.ts < ts - range) points.shift();
}

export function timeline(samples) {
  if (!samples.length) return { points: [], positions: [] };
  const points = [];
  let previous;
  for (const sample of samples) {
    if (previous) {
      const dt = sample.ts - previous.ts;
      const step = Math.max(previous.step || 10, sample.step || 10);
      const lost =
        step >= 60 ? Math.floor(sample.ts / step) - Math.floor(previous.ts / step) > 1 : dt > 15;
      if (lost) points.push({ ts: previous.ts + dt / 2, gap: true });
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
