import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { installedOtp, totp } from './otp.cjs';
import { captureScreen, failureEvidence, runGroups } from './ui_runner.cjs';

test('evidence skips unused captures and hides a toast only in the image', async () => {
  const saved = process.env.ARIVO_SCREENSHOTS;
  const shots = [];
  const page = { screenshot: async (options) => shots.push(options) };
  try {
    delete process.env.ARIVO_SCREENSHOTS;
    await captureScreen(page, 'unused');
    assert.equal(shots.length, 0);
    process.env.ARIVO_SCREENSHOTS = 'screens';
    await captureScreen(page, 'live-logs');
    assert.equal(shots.length, 1);
    assert.equal(shots[0].path, path.join('screens', 'live-logs.png'));
    assert.match(shots[0].style, /^#toast\s*\{\s*visibility: hidden/);
  } finally {
    if (saved === undefined) delete process.env.ARIVO_SCREENSHOTS;
    else process.env.ARIVO_SCREENSHOTS = saved;
  }
});

test('all five suites run once, live and controlled overlap, a failure is reported after cleanup', async () => {
  const started = [];
  let release;
  const ready = new Promise((resolve) => (release = resolve));
  let finished = false;
  const result = runGroups(async (name) => {
    started.push(name);
    if (name === 'browser') {
      await ready;
      finished = true;
    } else if (name === 'tooltips') {
      release();
      throw Error('failed check');
    }
  });
  assert.deepEqual(started, ['browser', 'controls']);
  await assert.rejects(result, /failed check/);
  assert.ok(finished);
  assert.deepEqual(started, ['browser', 'controls', 'ports', 'proxy', 'tooltips']);
});

test('a browser login waits only for a used step and records the next step for Python', async (t) => {
  const saved = {
    RUNNER_TEMP: process.env.RUNNER_TEMP,
    RUNNER_ENVIRONMENT: process.env.RUNNER_ENVIRONMENT,
  };
  const dir = fs.mkdtempSync(path.join(tmpdir(), 'arivo-otp-'));
  const file = path.join(dir, '.owner-fixture');
  const owner = { secret: 'AAAAAAAAAAAAAAAA', otp_step: 9 };
  let now = 280000;
  t.mock.method(Date, 'now', () => now);
  t.mock.method(globalThis, 'setTimeout', (resolve, ms) => {
    now += ms;
    resolve();
  });
  try {
    process.env.RUNNER_TEMP = dir;
    process.env.RUNNER_ENVIRONMENT = 'github-hosted';
    fs.writeFileSync(file, JSON.stringify(owner, null, 2), { mode: 0o600 });
    const code = await installedOtp(owner);
    assert.equal(now, 300100);
    assert.equal(code, totp(owner.secret));
    assert.deepEqual(JSON.parse(fs.readFileSync(file, 'utf8')), {
      secret: owner.secret,
      otp_step: 10,
    });
    now = 337000;
    await installedOtp(owner);
    assert.equal(now, 337000);
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('diagnostics do not screenshot the other suite or log page contents', async (t) => {
  const saved = process.env.ARIVO_FAILURE_SCREENSHOTS;
  const captured = [];
  t.mock.method(console, 'error', () => {});
  const page = (url) => ({
    url: () => url,
    isClosed: () => false,
    evaluate: async () => ({ pending: 1 }),
    screenshot: async (options) => captured.push({ url, options }),
  });
  const live = page('http://127.0.0.1:1234/?test-private');
  const mock = page('https://panel.arivo.test/');
  try {
    process.env.ARIVO_FAILURE_SCREENSHOTS = 'screens';
    await failureEvidence({ contexts: () => [{ pages: () => [mock, live] }] }, 'browser');
    assert.equal(captured.length, 1);
    assert.equal(captured[0].url, live.url());
    assert.match(captured[0].options.style, /visibility: hidden/);
    assert.doesNotMatch(captured[0].options.path, /test-private/);
    assert.doesNotMatch(JSON.stringify(console.error.mock.calls[0].arguments), /test-private/);
  } finally {
    if (saved === undefined) delete process.env.ARIVO_FAILURE_SCREENSHOTS;
    else process.env.ARIVO_FAILURE_SCREENSHOTS = saved;
  }
});
