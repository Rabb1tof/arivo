// Keep the normal services API and live snapshot stream independent of the
// existing service-control fixture. Only requests for this view are intercepted.
const assert = require('node:assert/strict');

module.exports = async function serviceSort(page, nav) {
  const match = /\/api\/v1\/nodes\/local\/(services|stream\?services=1)$/;
  const viewport = page.viewportSize();
  const items = ['paused', 'edge', 'pending', 'queue', 'worker', 'idle'].map((name) => {
    const kind = ['edge', 'pending', 'worker'].includes(name) ? 'docker' : 'systemd';
    const running = name !== 'paused';
    return {
      name,
      kind,
      running,
      id: kind + ':' + name,
      monitor: ['edge', 'queue'].includes(name),
      state: running ? 'running' : 'inactive',
    };
  });
  const mib = 1024 ** 2;
  const services = {
    // Both CPUs render as 2%. Sorting their displayed text would give the wrong order.
    'docker:edge': { cpu: 2.003, ram: 512 * mib, rd: 128 * 1024, wr: 2 * mib },
    'docker:worker': { cpu: 2.004, ram: 99 * mib, rd: 3 * mib, wr: 4800 },
    'systemd:queue': { cpu: 10, ram: 3 * 1024 * mib, rd: 2048, wr: 2 * mib },
    'systemd:idle': { cpu: 0, ram: 0, rd: 0, wr: 0 },
    'systemd:paused': { cpu: 100, ram: 8 * 1024 * mib, rd: 5 * mib, wr: 5 * mib },
  };
  let version = 1;
  await page.route(match, (route) => {
    if (route.request().url().endsWith('/services'))
      return route.fulfill({ json: { items, version, control: true, warning: '' } });
    const snapshot = { ts: Math.floor(Date.now() / 1000), services, inventory_version: version };
    return route.fulfill({
      contentType: 'text/event-stream',
      body: 'data: ' + JSON.stringify(snapshot) + '\n\n',
    });
  });
  const by = (s) => page.locator(s);
  const sort = (key) => by(`[data-action=service-sort][data-id="${key}"]`);
  const filter = (id) => by(`[data-action=service-filter][data-id="${id}"]`).click();
  const names = by('#service-rows [data-service] .svcName b');
  const order = async (expected) => {
    await page.waitForFunction(
      (value) =>
        Array.from(
          document.querySelectorAll('#service-rows [data-service] .svcName b'),
          (el) => el.innerText,
        ).join(' ') === value,
      expected,
    );
    assert.equal(await by('#service-count').innerText(), String(await names.count()));
  };
  const focused = async (el) => assert.ok(await el.evaluate((b) => b === document.activeElement));
  try {
    await nav('services');
    const original = 'paused edge pending queue worker idle';
    await order(original);
    const cpu = new Intl.NumberFormat('ru', { style: 'percent', maximumFractionDigits: 2 }).format(
      2.003 / 100,
    );
    await by('[data-service="docker:edge"] [data-value=cpu]').filter({ hasText: cpu }).waitFor();
    assert.equal(await by('[data-service="docker:worker"] [data-value=cpu]').innerText(), cpu);
    assert.equal(await by('[data-service="systemd:paused"] [data-value=cpu]').innerText(), '—');
    await by('#view .section-head [data-action=help]').click();
    await by('[role=tooltip]')
      .filter({ hasText: /третье.*исходный порядок/ })
      .waitFor();
    await page.keyboard.press('Escape');
    for (const [key, descending, ascending] of [
      ['cpu', 'queue worker edge idle', 'idle edge worker queue'],
      ['ram', 'queue edge worker idle', 'idle worker edge queue'],
      ['rd', 'worker edge queue idle', 'idle queue edge worker'],
      ['wr', 'edge queue worker idle', 'idle worker edge queue'],
    ]) {
      const control = sort(key);
      await control.click();
      await order(descending + ' paused pending');
      await focused(control);
      assert.match(await control.getAttribute('aria-label'), /по убыванию/);
      await page.keyboard.press('Enter');
      await order(ascending + ' paused pending');
      assert.match(await control.getAttribute('aria-label'), /по возрастанию/);
      await page.keyboard.press('Space');
      await order(original);
      assert.equal(await control.getAttribute('aria-pressed'), 'false');
    }
    console.log('ok  service_sort_numeric_desc_asc_reset_zero_ties_and_missing_samples');

    await sort('cpu').click();
    const edge = by('[data-service="docker:edge"] .svcName');
    await edge.focus();
    const unchanged = await by('[data-service="docker:edge"] [data-value=ram]').evaluateHandle(
      (el) => el.firstChild,
    );
    services['docker:edge'].cpu = 80;
    await order('edge queue worker idle paused pending');
    assert.ok(
      await unchanged.evaluate(
        (node) => node?.isConnected && node.parentElement.dataset.value === 'ram',
      ),
      'An unchanged memory reading keeps its text node',
    );
    await unchanged.dispose();
    await focused(edge);
    items[3].running = false;
    items[3].state = 'inactive';
    version++;
    await order('edge worker idle paused pending queue');
    await focused(edge);
    await filter('docker');
    await order('edge worker pending');
    const query = by('#service-query');
    await query.fill('WORK');
    await order('worker');
    await query.fill('no-such-service');
    await by('#service-rows .empty').waitFor();
    await query.fill('');
    await order('edge worker pending');
    await focused(query);
    await filter('selected');
    await order('edge queue');
    await filter('running');
    await order('edge worker idle pending');
    await filter('all');
    await order('edge worker idle paused pending queue');
    console.log('ok  service_sort_live_stream_inventory_focus_search_and_filters');

    for (const width of [390, 320]) {
      await page.setViewportSize({ width, height: 760 });
      assert.equal(await by('.svcTitle button:visible').count(), 4);
      assert.ok(
        await by('.svcTitle button').evaluateAll(
          (buttons) =>
            document.documentElement.scrollWidth <= innerWidth + 1 &&
            buttons.every((button) => {
              const box = button.getBoundingClientRect();
              return (
                box.height >= 40 &&
                box.left >= 0 &&
                box.right <= innerWidth &&
                button.scrollWidth <= button.clientWidth + 1
              );
            }),
        ),
      );
      await sort('rd').click();
      await order('worker edge idle paused pending queue');
      await sort('ram').click();
      await order('edge worker idle paused pending queue');
    }
    await sort('ram').click();
    await sort('ram').click();
    await order(original);
    console.log('ok  service_sort_mobile_buttons_switch_columns_without_horizontal_scroll');
  } finally {
    await page.unroute(match);
    await page.setViewportSize(viewport);
  }
};
