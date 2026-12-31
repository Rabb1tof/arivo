// Delayed responses on an isolated panel. The browser never reaches a real server.
const assert = require('node:assert/strict');
const { origin, fixture } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const endpoint = origin + '/api/v1/';
function pause() {
  let release;
  const waiting = new Promise((ok) => {
    release = ok;
  });
  return { waiting, release };
}
module.exports = async (browser) => {
  const page = await browser.newPage({ viewport: { width: 375, height: 815 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const capture = await startCoverage(page, 'update-review-controls');
  const by = (s) => page.locator(s);
  const click = (id) =>
    by('[data-action="' + id + '"]:visible')
      .first()
      .click();
  const now = Math.floor(Date.now() / 1000);
  const save = pause(),
    scan = pause();
  let count = 0,
    reminders = [],
    reads = 0;
  const row = (name, ver) => ({
    key: name.toLowerCase(),
    name,
    kind: 'image',
    project: name.toLowerCase() + ':prod',
    version: '1.2.3',
    source: 'example:1.2.3',
    managed: true,
    status: 'available',
    checked: now - 3600,
    available: ver,
    major: '2.0.0',
    next_tag: '1.2.4',
    offers: [
      { kind: 'direct', label: 'Содержимое тега', version: ver, snoozed: false },
      { kind: 'tag', label: 'Совместимый тег', version: '1.2.4', snoozed: false },
      { kind: 'major', label: 'Новая основная версия', version: '2.0.0', snoozed: true },
    ],
  });
  const catalog = {
    key: 'catalog:Каталог шаблонов::#42',
    kind: 'catalog',
    name: 'Каталог шаблонов',
    source: 'Arivo',
    version: 'Встроенный · 1.2.3',
    labels: {
      name: { key: 'server.versions.catalog', args: {} },
      version: { key: 'server.catalog.embedded', args: { version: '1.2.3' } },
      detail: { key: 'server.versions.new_tag', args: {} },
    },
    detail: 'tag information',
    available: 'winter',
    checked: now,
    status: 'available',
    offers: [
      {
        kind: 'direct',
        label: 'Версия',
        labels: { label: { key: 'server.versions.version', args: {} } },
        version: 'winter',
        snoozed: false,
      },
    ],
  };
  try {
    page.setDefaultTimeout(7500);
    api.upgrade('0.17.0-rc.1');
    await page.addInitScript((host) => {
      if (location.origin === host)
        sessionStorage.setItem(
          'arivo-session',
          JSON.stringify({ tab: 'r'.repeat(43), node: 'local' }),
        );
    }, origin);
    let language = 'ru';
    await page.route(endpoint + 'auth/language', (r) => {
      const data = r.request().postDataJSON();
      language = data.language;
      return r.fulfill({ json: data });
    });
    await page.route(endpoint + 'auth/status', (route) =>
      route.fulfill({
        json: {
          registered: true,
          password: true,
          access_version: 6,
          session: { owner: 'qa', language },
        },
      }),
    );
    await page.route(endpoint + 'panel/inbox', (route) =>
      route.fulfill({ json: { unread: 0, decisions: 0, items: [] } }),
    );
    await page.route(endpoint + 'panel/update-center', (route) =>
      route.fulfill({
        json: {
          servers: [
            {
              node: 'local',
              online: true,
              checked: now,
              apps_checked: now - 3600,
              rows: ++reads === 1 ? [row('Z', '02')] : [row('Z', '02'), row('A', '03'), catalog],
              warnings: [],
            },
          ],
        },
      }),
    );
    await page.route(endpoint + 'panel/update-checks', async (route) => {
      count++;
      if (count === 1) {
        await save.waiting;
        return route.fallback();
      }
      return route.fulfill({ status: 400, json: { error: 'fixture settings error' } });
    });
    await page.route(endpoint + 'panel/scan-updates', async (route) => {
      await scan.waiting;
      return route.fulfill({ json: { count: 2 } });
    });
    await page.route(endpoint + 'panel/version-reminder', (route) => {
      reminders.push(route.request().postDataJSON());
      return route.fulfill({ json: true });
    });
    await page.goto(origin + '/#updates/panel');
    const daily = by('[data-change=update-checks]');
    await daily.uncheck();
    await by('[data-checks-status]').filter({ hasText: 'Сохраняем' }).waitFor();
    assert.ok(await daily.isDisabled());
    await daily.evaluate((el) => el.click());
    save.release();
    await by('[data-checks-status]').filter({ hasText: 'выключена' }).waitFor();
    assert.equal(count, 1);
    assert.equal(await daily.isChecked(), false);
    await daily.click();
    await by('[data-checks-status]').filter({ hasText: 'Нет подтверждения' }).waitFor();
    assert.equal(count, 2);
    assert.equal(await daily.isChecked(), false);
    assert.ok(await daily.isEnabled());
    await capture(true);
    await page.reload();
    await daily.waitFor();
    assert.equal(await daily.isChecked(), false);
    await page.goto(origin + '/#updates');
    await click('software-check');
    await click('component-detail');
    await by('dialog [data-action=version-resume]').waitFor();
    assert.equal(await by('dialog [data-action=version-skip]').count(), 2);
    assert.equal(await by('dialog').evaluate((el) => el.scrollWidth > el.clientWidth + 1), false);
    scan.release();
    await by('[data-action=component-detail]').filter({ hasText: 'A' }).first().waitFor();
    assert.equal(await by('#modal-title').innerText(), 'Z');
    await by('dialog [data-action=version-skip]').filter({ hasText: '1.2.4' }).click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(reminders, [
      { node: 'local', key: 'z', offer: 'tag', version: '1.2.4', action: 'skip' },
    ]);
    await by('[data-action=component-detail]').filter({ hasText: catalog.name }).first().click();
    for (const [tag, title, version, note] of [
      ['de', 'Vorlagenkatalog', 'Integriert · 1.2.3', 'Kompatibilität'],
      ['en', 'Template catalog', 'Built-in · 1.2.3', 'compatibility'],
      ['ru', catalog.name, 'Встроенный · 1.2.3', 'совместимости'],
    ]) {
      await by('dialog [data-action=dialog-language]').click();
      await by('dialog [data-action=choose-language][data-id=' + tag + ']').click();
      await by('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]').waitFor();
      await by('dialog [data-action=dialog-language]').click();
      assert.equal(await by('#modal-title').innerText(), title);
      const review = await by('dialog [data-component-view]').innerText();
      assert(
        review.includes(version) && review.includes('winter') && review.includes(note),
        review,
      );
      assert.equal(reminders.length, 1);
    }
    await by('dialog [data-action=version-day]').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert.deepEqual(reminders.at(-1), {
      node: 'local',
      key: catalog.key,
      offer: 'direct',
      version: 'winter',
      action: 'day',
    });
    // The local switcher still holds the pre-upgrade snapshot. A release
    // refresh can see a newly upgraded server or a later permission review.
    let needsReview = true;
    await page.route(endpoint + 'panel/release', (r) =>
      r.fulfill({
        json: {
          nodes: [
            {
              id: 'edge',
              name: 'Edge',
              online: true,
              control: true,
              updates: true,
              version: '0.18.0-rc.1',
              snapshot: { privileges: { review: needsReview } },
            },
            { id: 'offline', name: 'Archive', online: false, control: false },
          ],
          release: { current: '0.18.0-rc.1', configured: true, available: '0.18.0-rc.1' },
          checks: false,
        },
      }),
    );
    await page.goto(origin + '/#updates/panel');
    await daily.waitFor();
    const permissions = by('.release-hero [data-id=nodes]');
    assert.equal(await permissions.count(), 1);
    assert.equal(await permissions.innerText(), 'Посмотреть разрешения');
    await page.route(endpoint + 'panel/nodes', (r) =>
      r.fulfill({
        json: [
          {
            id: 'local',
            local: true,
            control: true,
            online: true,
            updates: true,
            version: '0.17.0-rc.1',
            snapshot: {
              ts: now,
              host: {
                name: 'Example',
                total: 1024 ** 3,
                capacity: 8 * 1024 ** 3,
                os: 'Linux',
                cores: 2,
              },
              services: {},
              free: 4 * 1024 ** 3,
              disk: 4 * 1024 ** 3,
              ram: 1024 ** 2,
              uptime: 4100,
              cpu: 8,
              load: [1, 1, 1],
              privileges: { enabled: ['apps', 'logs'], review: true, previous: '0.14.0-rc.1' },
            },
          },
        ],
      }),
    );
    await page.goto(origin + '/#nodes');
    const policy = by('details.server-rights').first();
    await policy.locator(':scope > summary').click();
    assert.match(await policy.innerText(), /0\.14\.0-rc\.1/);
    assert.match(await policy.innerText(), /sudo arivo settings/);
    assert.equal(await policy.locator('input,button,select').count(), 0);
    const firewall = policy.locator('[data-grant=firewall]');
    await firewall.locator('summary').press('Enter');
    assert.equal(
      await firewall.locator('code').innerText(),
      'sudo arivo settings --enable firewall',
    );
    assert.equal(await policy.locator('[data-grant=app-logs],[data-grant=app-deploy]').count(), 0);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    needsReview = false;
    await page.goto(origin + '/#updates/panel');
    await daily.waitFor();
    assert.equal(await permissions.count(), 0);
    console.log('ok  permissions warning tracks the current release response in both directions');
    api.check();
    console.log(
      'ok  update controls pin the inspected component and wait for confirmed toggle values',
    );
    await capture();
  } finally {
    save.release();
    scan.release();
    await page.close();
  }
};
