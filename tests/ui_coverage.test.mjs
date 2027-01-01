// An intercepted response on a loopback URL is not a real API round-trip.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { startCoverage } from './ui_coverage.cjs';

test('live-only coverage excludes mocked intervals and keeps the full denominator', async () => {
  const dir = fs.mkdtempSync(path.join(tmpdir(), 'arivo-coverage-'));
  const original = process.env.ARIVO_UI_COVERAGE;
  const cli = fileURLToPath(new URL('./ui_coverage.cjs', import.meta.url));
  const modules = fs
    .readdirSync(path.join(path.dirname(cli), '../web'))
    .filter((p) => p.endsWith('.js'));
  try {
    process.env.ARIVO_UI_COVERAGE = dir;
    let entered = 0;
    const page = new EventEmitter();
    page.coverage = {
      startJSCoverage: async () => {},
      stopJSCoverage: async () =>
        modules.map((file) => ({
          url: 'http://127.0.0.1:5000/' + file,
          functions: [0, 1, 2, 3].map((id) => ({
            functionName: 'entry' + id,
            ranges: [
              { startOffset: 2 * id + 1, endOffset: 2 * id + 2, count: Number(entered === id) },
            ],
          })),
        })),
    };
    const save = await startCoverage(page, 'browser');
    const api = (address) =>
      page.emit('response', {
        url: () => 'http://127.0.0.1:5000/api/v1/nodes/local/client-list?never-store-this',
        serverAddr: async () => address,
      });
    const real = { ipAddress: '127.0.0.1', port: 5000 };
    api(real);
    await save(true, 'controlled');
    entered = 1;
    api(real);
    await save(true);
    entered = 2;
    await save(true, 'live');
    entered = 3;
    api(null);
    await save();
    assert.equal(page.listenerCount('response'), 0);
    const raw = fs.readFileSync(path.join(dir, 'browser.json'), 'utf8');
    assert.doesNotMatch(raw, /never-store-this|127\.0\.0\.1/);
    const { intervals } = JSON.parse(raw);
    assert.deepEqual(intervals, { live: 1, controlled: 2, unverified: 1 });
    const report = (...options) =>
      execFileSync(process.execPath, [cli, dir, ...options], { encoding: 'utf8' });
    assert.throws(
      () => execFileSync(process.execPath, [cli, dir, '--require-all'], { stdio: 'pipe' }),
      /Missing UI coverage suite: installed/,
    );
    assert.match(report('--live-only'), /\| client-access\.js \| 1 \| 4 \|/);
    assert.match(report(), /\| client-access\.js \| 4 \| 4 \|/);
  } finally {
    if (original === undefined) delete process.env.ARIVO_UI_COVERAGE;
    else process.env.ARIVO_UI_COVERAGE = original;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
