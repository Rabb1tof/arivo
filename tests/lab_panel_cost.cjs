// Compare the same native panel on a single offline guest. Do not start
// services here. The harness installs a fresh binary before each observation.
const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
const os = require('node:os');
const { installedOtp } = require('./otp.cjs');
const assert = require('node:assert/strict');
const env = { PATH: '/usr/bin:/bin', LC_ALL: 'C' };
const command = (file, ...args) => execFileSync(file, args, { env, encoding: 'utf8' }).trim();
const property = (unit, key) => Number(command('systemctl', 'show', unit, '--value', '-p', key));
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function run() {
  assert(
    process.env.ARIVO_LAB_VM === 'yes' &&
      os.hostname().startsWith('arivo-lab-') &&
      process.getuid() !== 0,
  );
  assert(['qemu', 'kvm'].includes(command('systemd-detect-virt', '--vm')));
  assert.equal(command('/usr/sbin/ip', 'route', 'show', 'default'), '');
  const pid = property('arivo.service', 'MainPID');
  const ticks = Number(command('getconf', 'CLK_TCK'));
  const read = (path) => fs.readFileSync('/proc/' + pid + '/' + path, 'utf8');
  function sample() {
    const accepted = property('arivo-broker.socket', 'NAccepted');
    const docker = fs.readFileSync('/run/arivo-qa-docker', 'ascii');
    assert.match(docker, /^[ICEPVX]*$/);
    const stat = read('stat').split(') ')[1].split(' ');
    const rss = Number(read('status').match(/^VmRSS:\s*(\d+)/m)[1]);
    return {
      t: performance.now(),
      cpu: (Number(stat[11]) + Number(stat[12])) / ticks,
      rss,
      accepted,
      docker,
    };
  }
  async function measure(mode) {
    const first = sample();
    // Cover a full 120 s inventory cycle, including time spent collecting.
    await pause(134000);
    const last = sample();
    assert.equal(pid, property('arivo.service', 'MainPID'));
    const seconds = (last.t - first.t) / 1000;
    console.log(
      'MEASURE',
      JSON.stringify({
        mode,
        seconds,
        cpuSeconds: last.cpu - first.cpu,
        oneCore: (100 * (last.cpu - first.cpu)) / seconds,
        rssKiB: [first.rss, last.rss],
        calls: last.accepted - first.accepted,
        docker: last.docker.length - first.docker.length,
        commands: last.docker.slice(first.docker.length),
      }),
    );
  }
  await measure('idle');
  const browser = await require('playwright').chromium.launch({
    ...(process.env.ARIVO_SHELL ? { executablePath: process.env.ARIVO_SHELL } : {}),
    timeout: 180000,
    headless: true,
  });
  try {
    const page = await browser.newPage({
      viewport: { width: 1440, height: 940 },
      locale: 'ru-RU',
      timezoneId: 'Europe/Moscow',
    });
    const errors = [];
    page.on('pageerror', () => errors.push(true));
    page.setDefaultTimeout(120000);
    const base = 'http://127.0.0.1:8731';
    const creds = JSON.parse(fs.readFileSync(process.env.RUNNER_TEMP + '/.owner-fixture', 'utf8'));
    await page.goto(base);
    await page.locator('[data-form=login] [name=name]').fill('owner');
    await page.locator('[name=password]').fill(creds.password);
    await page.locator('[name=otp]').fill(await installedOtp(creds));
    await page.locator('[data-form=login] [type=submit]').click();
    await page.locator('.hero').waitFor();
    await measure('overview');
    await page.goto(base + '/#monitor');
    await page.locator('#detail svg[data-detail=cpu]').waitFor();
    await measure('monitor');
    assert.equal(errors.length, 0);
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(
    'Panel measurement failed',
    e.name,
    e.stack
      ?.split('\n')
      .filter((l) => l.includes('lab_panel_cost.cjs:'))
      .join(' '),
  );
  process.exitCode = 1;
});
