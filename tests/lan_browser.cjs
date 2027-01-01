// Real HTTPS from Chromium to the disposable runner's private IPv4. Trust only
// the ephemeral certificate already verified by the local installation test.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const { X509Certificate, createHash } = require('node:crypto');
const fs = require('node:fs');

async function run() {
  if (process.env.RUNNER_ENVIRONMENT !== 'github-hosted' || process.env.GITHUB_ACTIONS !== 'true')
    throw Error('A disposable hosted runner is required');
  const input = JSON.parse(fs.readFileSync(0, 'utf8'));
  const cert = new X509Certificate(input.certificate);
  assert.ok(cert.checkIP(new URL(input.origin).hostname));
  const pin = createHash('sha256')
    .update(cert.publicKey.export({ type: 'spki', format: 'der' }))
    .digest('base64');
  const browser = await chromium.launch({
    headless: true,
    args: ['--ignore-certificate-errors-spki-list=' + pin, '--no-proxy-server'],
  });
  try {
    const page = await browser.newPage({ locale: 'ru-RU' });
    page.setDefaultTimeout(12000);
    const response = await page.goto(input.origin);
    assert.equal(response.status(), 200);
    assert.equal(
      await page.evaluate(() => performance.getEntriesByType('navigation')[0].nextHopProtocol),
      'h2',
    );
    const login = page.locator('[data-form=login]');
    await login.locator('[name=name]').fill('test-owner');
    await login.locator('[name=password]').fill(input.password);
    await login.locator('button[type=submit]').click();
    await page.locator('.hero').waitFor();
    await page.reload();
    await page.locator('.hero').waitFor();
    const cookies = await page.context().cookies();
    assert.ok(
      cookies.some(
        (c) => c.name.startsWith('arivo_') && c.secure && c.httpOnly && c.sameSite === 'Strict',
      ),
    );
    await page.locator('#side [data-rail][data-id=settings]').click();
    await page.locator('.section-links [data-id=addresses]').click();
    await page.locator('.section-links [data-id=addresses][aria-pressed=true]').waitFor();
    const url = await page.locator('.network-info a').first().getAttribute('href');
    assert.equal(url, input.origin);
    console.log('ok  browser_http2_private_https_login_and_refresh');
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(
    'Private HTTPS browser check failed',
    e.stack
      .split('\n')
      .filter((l) => l.includes('lan_browser.cjs'))
      .join('\n'),
  );
  process.exitCode = 1;
});
