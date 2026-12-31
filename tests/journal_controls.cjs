// Only fixture streams. Errors, similar service names and firewall events
// must survive the display filter, and the download must not use it.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { gzipSync } = require('node:zlib');
const { origin } = require('./control_fixture.cjs');

module.exports = async function journalControls(page, nav) {
  const live = origin + '/api/v1/nodes/local/logs/**';
  const exported = origin + '/api/v1/nodes/local/log-export';
  const unit = 'arivo-broker@32432-787246-999.service';
  const label = unit + ' - Arivo single operation (PID 787246/UID 999)';
  const daemon = 'systemd[1]: ';
  const ordinary = [
    daemon + 'Starting ' + label + '...',
    daemon + 'Started ' + label + '.',
    daemon + unit + ': Deactivated successfully.',
  ];
  const keep = [
    daemon + unit + ': Main process exited, code=exited, status=1/FAILURE',
    daemon + 'Failed to start ' + label + '.',
    daemon + unit + ': Deactivated successfully. ERROR unexpected trailer',
    daemon + 'Starting ' + label + '... warning: retries',
    'kernel: [UFW BLOCK] IN=eth0',
    'systemd[10]: Starting ' + label + '...',
    daemon + 'Started ' + unit + ' - A separate action.',
    daemon + 'Started other.service - Arivo single operation.',
    'sample: ' + daemon + 'Started ' + label + '.',
  ];
  const lines =
    [...ordinary, ...keep].map((msg) => '2026-12-28T15:40:00+0000 lab-node ' + msg).join('\n') +
    '\n';
  const frames = [{ text: lines.slice(0, 61) }, { text: lines.slice(61) }, { end: true }];
  let streams = 0;
  const stream = (route) => {
    streams++;
    return route.fulfill({
      contentType: 'text/event-stream',
      body: frames.map((frame) => 'data: ' + JSON.stringify(frame) + '\n\n').join(''),
    });
  };
  const locale = origin + '/api/v1/auth/language';
  const setLanguage = (r) => r.fulfill({ json: r.request().postDataJSON() });
  let downloads = 0;
  const download = (route) => {
    downloads++;
    assert.deepEqual(route.request().postDataJSON(), { target: 'server:journal', lines: 500 });
    return route.fulfill({ json: { gzip: gzipSync(lines).toString('base64') } });
  };
  const by = (selector) => page.locator(selector);
  const toggle = by('#log-routine');
  const search = by('#log-search');
  const count = () => by('#log-window .line').count();
  const viewport = page.viewportSize();
  await page.route(locale, setLanguage);
  await page.route(live, stream);
  await page.route(exported, download);
  try {
    await nav('journal');
    await by('#live').filter({ hasText: 'Поток остановлен' }).waitFor();
    assert.equal(await count(), keep.length);
    for (const msg of keep) assert.ok((await by('#log-window').innerText()).includes(msg), msg);
    assert(!(await toggle.isChecked()));
    assert.equal(await by('#log-routine-count').innerText(), '3');
    await toggle.focus();
    await page.keyboard.press('Space');
    assert.equal(await count(), keep.length + ordinary.length);
    await toggle.uncheck();
    await search.fill('PID 787246');
    assert(await toggle.isDisabled());
    assert.equal(await by('#log-routine-count').innerText(), '2');
    assert((await by('#log-window').innerText()).includes(ordinary[0]));
    await by('#log-level').selectOption('WARN');
    assert.equal(await count(), 1);
    assert.equal(await by('#log-routine-count').innerText(), '0');
    await search.clear();
    await by('#log-level').selectOption('');
    assert(!(await toggle.isChecked()));
    assert.equal(await count(), keep.length);
    await page.setViewportSize({ width: 320, height: 710 });
    await toggle.check();
    await search.fill('UFW');
    assert.equal(await count(), 1);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    await search.clear();
    assert(await toggle.isChecked());
    await toggle.uncheck();
    await search.fill('unexpected trailer');
    await by('#save-logs').click();
    await by('dialog [name=lines]').selectOption('500');
    const exports = await by('dialog [name=lines]').elementHandle();
    const before = streams;
    await by('dialog [data-action=dialog-language]').click();
    for (const [tag, label] of [
      ['de', 'Systemjournal'],
      ['en', 'System journal'],
      ['ru', 'Системный журнал'],
    ]) {
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      assert.equal(await exports.inputValue(), '500');
      assert.equal(await by('dialog form strong').innerText(), label);
      assert.equal(await search.inputValue(), 'unexpected trailer');
      assert.equal(await count(), 1);
      assert.equal(streams, before);
      assert.equal(downloads, 0);
    }
    await by('dialog [data-action=dialog-language]').click();
    const [file] = await Promise.all([
      page.waitForEvent('download'),
      by('dialog [type=submit]').click(),
    ]);
    assert.equal(fs.readFileSync(await file.path(), 'utf8'), lines);
    assert.equal(downloads, 1);
    await by('.logCard [data-action=go][data-id=cleanup]').click();
    await page.waitForURL(/#cleanup$/);
    await by('[data-action=cleanup-config]').first().waitFor();
    await page.setViewportSize(viewport);
    await page.goto(origin + '/#panel-logs');
    await by('#live').filter({ hasText: 'Поток остановлен' }).waitFor();
    assert.equal(await toggle.count(), 0);
    assert.equal(await count(), keep.length + ordinary.length);
    frames.splice(-1, 0, { gap: true });
    Object.assign(frames.at(-1), {
      error: 'Service not found',
      error_key: 'server.ops.service_missing',
    });
    await nav('journal');
    await by('#live').filter({ hasText: 'Сервис не найден' }).waitFor();
    await by('#log-level').selectOption('WARN');
    const gap = by('.line').filter({ hasText: 'из-за перегрузки' });
    await gap.waitFor();
    assert.equal(await gap.locator('b').innerText(), 'WARN');
    assert.doesNotMatch(await by('#log-window').innerText(), /undefined/);
    assert.equal(downloads, 1);
    console.log(
      'ok  only routine systemd broker lines are hidden, search and full journal export remain intact',
    );
  } finally {
    await page.setViewportSize(viewport);
    await page.unroute(locale, setLanguage);
    await page.unroute(live, stream);
    await page.unroute(exported, download);
  }
};
