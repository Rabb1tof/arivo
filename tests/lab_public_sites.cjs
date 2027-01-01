// Real browser requests through the published names in an offline lab.
// The parent creates an isolated NSS trust store for the two guest CAs.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const { chromium } = require('playwright');

let stage = 'preflight';
async function run() {
  assert.equal(process.env.ARIVO_LAB_VM, 'yes');
  assert.match(os.hostname(), /^arivo-lab-.+/);
  assert(process.getuid() > 0 && process.geteuid() > 0);
  const { host, marker } = JSON.parse(fs.readFileSync(0, 'utf8'));
  assert.match(host, /^site-[a-f0-9]+\.acme\.example$/);
  const panel = 'panel.proxy.test';
  const site = 'app.proxy.test';
  const address = '192.0.2.7';
  const resolver = [panel, site, host].map((h) => 'MAP ' + h + ' ' + address).join(',');
  stage = 'start';
  const browser = await chromium.launch({
    headless: true,
    args: ['--disable-quic', '--no-proxy-server', '--host-resolver-rules=' + resolver],
  });
  try {
    const page = await browser.newPage({ locale: 'en' });
    for (const [label, domain, path] of [
      ['panel', panel, '/'],
      ['other site', site, '/ready'],
      ['website', host, '/'],
    ]) {
      stage = label;
      const response = await page.goto('https://' + domain + path, { timeout: 16000 });
      assert.equal(response.status(), 200);
      const endpoint = await response.serverAddr();
      assert.equal(endpoint.ipAddress, address);
      assert.equal(endpoint.port, 443);
      assert((await response.securityDetails()).protocol.startsWith('TLS'));
      if (domain === panel) await page.locator('[data-form=login]').waitFor({ timeout: 15000 });
      else if (domain === site) assert.equal((await response.json()).version, 'other');
      else assert.equal((await page.locator('body').innerText()).trim(), marker);
    }
    console.log(
      'ok  Chromium trusted and loaded the public panel, second site and selected website on TCP 443',
    );
  } finally {
    await browser.close();
  }
}
run().catch((err) => {
  const category = /net::ERR_[A-Z0-9_]+/.exec(err.message)?.[0] || err.name;
  console.error('Published site check failed', stage, category);
  process.exitCode = 1;
});
