// One Chromium, separate contexts. Only the live suite touches the temporary panel.
const fs = require('node:fs');
const path = require('node:path');

async function runGroups(run, only) {
  const groups = only ? [[only]] : [['browser'], ['controls', 'ports', 'proxy', 'tooltips']];
  const results = await Promise.allSettled(
    groups.map(async (group) => {
      for (const name of group) await run(name);
    }),
  );
  const failed = results.find((result) => result.status === 'rejected');
  if (failed) throw failed.reason;
}

async function withPage(browser, width, height, check) {
  const page = await browser.newPage({ viewport: { width, height }, locale: 'ru-RU' });
  await check(page);
  await page.close();
}

// A transient toast is not part of the screenshot. Keep the actual page
// and its timers intact so assertions can still observe notifications.
async function captureScreen(page, name) {
  const dir = process.env.ARIVO_SCREENSHOTS;
  if (!dir) return;
  await page.screenshot({
    path: path.join(dir, name + '.png'),
    style: '#toast { visibility: hidden !important; }',
    animations: 'disabled',
  });
}

async function failureEvidence(browser, name) {
  const dir = process.env.ARIVO_FAILURE_SCREENSHOTS || process.env.ARIVO_SCREENSHOTS;
  if (!dir) return;
  // Redact fields, codes, URLs and keys on diagnostic screenshots.
  const style = `
    *, *::before, *::after {
      color: transparent !important; -webkit-text-fill-color: transparent !important;
      text-shadow: none !important; background-image: none !important;
    }
    img, canvas, svg, video, iframe, input, textarea, select { visibility: hidden !important }
  `;
  for (const [index, page] of browser
    .contexts()
    .flatMap((c) => c.pages())
    .entries()) {
    if (page.isClosed()) continue;
    const live = name === 'browser' || name === 'installed';
    const hostname = new URL(page.url()).hostname;
    // Do not touch a parallel test's tabs, including while it takes screenshots.
    if (live ? !['127.0.0.1', 'localhost'].includes(hostname) : hostname !== 'panel.arivo.test')
      continue;
    const state = await page
      .evaluate(() => ({
        pending: document.querySelectorAll('#deploy-dock [data-state=running]').length,
        failed: document.querySelectorAll('#deploy-dock [data-state=failed]').length,
        busy: Boolean(document.querySelector('#view[aria-busy]')),
        dialog: Boolean(document.querySelector('dialog[open]')),
      }))
      .catch(() => null);
    if (state) console.error('UI state', name, state);
    await page
      .screenshot({
        path: path.join(dir, 'failure-' + name + '-' + index + '.png'),
        style,
        timeout: 3000,
      })
      .catch(() => {});
  }
}

async function runBrowser(only) {
  const browser = await require('playwright').chromium.launch({ headless: true });
  try {
    await runGroups(async (name) => {
      const start = performance.now();
      try {
        await require('./' + name + '.cjs')(browser);
      } catch (error) {
        await failureEvidence(browser, name);
        console.error(
          name,
          error.stack
            ?.split('\n')
            .filter((s) => s.includes('.cjs:'))
            .join('\n'),
        );
        throw error;
      } finally {
        const wall = (performance.now() - start) / 1000;
        const dir = process.env.ARIVO_TIMING_DIR;
        if (dir) {
          fs.mkdirSync(dir, { recursive: true });
          fs.writeFileSync(
            path.join(dir, 'ui-' + name + '.json'),
            JSON.stringify({ suite: 'ui-' + name, wall: Number(wall.toFixed(3)) }),
          );
        }
      }
    }, only);
  } finally {
    await browser.close();
  }
}

function main(only) {
  runBrowser(only).catch((error) => {
    console.error(error.message.slice(0, 480));
    process.exitCode = 1;
  });
}

module.exports = { main, runGroups, withPage, captureScreen, failureEvidence };
if (require.main === module) main();
