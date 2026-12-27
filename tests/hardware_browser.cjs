const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (name) => by('[data-form="' + name + '"] [type=submit]').click();
  const close = () => page.keyboard.press('Escape');
  const unit = 'worker.service',
    id = 'systemd:' + unit;
  const service = {
    name: unit,
    id,
    kind: 'systemd',
    running: true,
    state: 'active',
    monitor: true,
    manageable: true,
    manage: true,
    description: 'Worker',
    autostart: 'disabled',
    stack: '',
    restart: false,
  };
  const info = {
    unit,
    state: 'active',
    sub: 'running',
    autostart: 'disabled',
    managed: true,
    protected: false,
    result: 'exit-code',
    exit: { code: 1, status: 7, time: '2026-03-01 10:00:00 UTC' },
    restarts: 2,
    Requires: ['network.target'],
    Wants: [],
    After: ['network-online.target'],
    Before: [],
    TriggeredBy: ['worker.timer'],
    ports: [{ address: '127.0.0.1', protocol: 'tcp', port: 8081 }],
    timers: [{ unit: 'worker.timer', next: 1770010000000000, last: 1770000000000000 }],
    memory_current: 20263800,
    memory_high: 1073741824,
    cpu_percent: 50,
    tasks_max: 256,
    tasks_current: 4,
  };
  const base = {
    previous: { at: 1770000000, bytes: 1024 },
    change: 1024,
    used: 2048,
    project: '',
    warning: '',
  };
  const disk = {
    checked: 1770120000,
    total: 2,
    visited: 2,
    warnings: [],
    items: [
      {
        ...base,
        key: 'root',
        kind: 'mount',
        name: '/',
        source: '/dev/vda1',
        filesystem: 'ext4',
        inodes: 3000,
        inodes_free: 1700,
        used: 3000,
        free: 4000,
        size: 7000,
        trend: { per_day: 520, days_left: 8, span_days: 2 },
      },
      {
        ...base,
        key: 'remote',
        kind: 'mount',
        name: '/mnt/shared',
        used: null,
        free: null,
        change: null,
        previous: null,
        source: 'nfs',
        filesystem: 'nfs',
        warning: 'Сетевое хранилище.',
      },
      {
        ...base,
        key: 'data',
        kind: 'volume',
        name: 'arivo-abcdef_data',
        project: 'shop:prod',
        used: 1073741824,
        change: 1073740800,
      },
      { ...base, key: 'logs', kind: 'logs', name: 'Системные журналы' },
    ],
  };
  const files = [
    { kind: 2, id: 'first', name: 'staging.tmp', bytes: 4096, age: 10 },
    { kind: 2, id: 'second', name: 'other.tmp', bytes: 8192, age: 28 },
  ];
  let scanned = false,
    changed = false;
  const writes = [];
  const routes =
    /\/nodes\/local\/(services|unit-(info|plan|apply)|disk-[a-z-]+|cleanup-(preview|run))$/;
  await page.route(routes, async (r) => {
    const action = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    switch (action) {
      case 'services':
        return send({ version: 1, items: [service], control: true, warning: '' });
      case 'unit-info':
        return send(info);
      case 'unit-plan':
        return send({ plan: 'checked', before: info, limits: data.limits });
      case 'unit-apply':
        writes.push({ action, data });
        if (data.action === 'enable') info.autostart = service.autostart = 'enabled';
        if (data.action === 'limits') info.cpu_percent = data.limits.cpu_percent;
        return send({ verified: true });
      case 'disk-overview':
        return send(scanned ? disk : { checked: 0, items: [] });
      case 'disk-scan':
        scanned = true;
        return send(disk);
      case 'disk-history':
        return send({
          key: data.key,
          points: [
            { at: 1770000000, bytes: 1024 },
            { at: 1770120000, bytes: 2048 },
          ],
        });
      case 'disk-devices':
        return send({
          table: true,
          supported: true,
          detected: true,
          devices: [
            { name: 'sda', smart: { passed: false, celsius: 41, hours: 2400 } },
            { name: 'sdb', smart: null },
          ],
          prepared: [{ target: '/mnt/backup', fs: 'ext4', uuid: 'archive' }],
        });
      case 'disk-mount-plan':
        return send({ target: data.target, fs: 'ext4', uuid: 'archive', plan: 'mount' });
      case 'disk-mount':
        writes.push({ action, data });
        return send({ verified: true });
      case 'cleanup-preview': {
        const items = files.filter((i) => !data.only || data.only.includes(i.id));
        return send({
          selectable: true,
          items,
          bytes: items.reduce((sum, i) => sum + i.bytes, 0),
          count: items.length,
          confirmed: data.only ? 'picked' : 'full',
          snapshot: changed ? 'new' : 'full',
        });
      }
      case 'cleanup-run':
        writes.push({ action, data });
        return send({ count: data.only?.length || 2 });
      default:
        return r.abort();
    }
  });
  try {
    await nav('services');
    await act('service-filter', 'systemd').click();
    await act('service-view', id)
      .getByText(/Автозапуск · Отключён/)
      .waitFor();
    await act('service-view', id).click();
    await by('[data-unit]').getByText(/код 7/).waitFor();
    await by('[data-unit]').getByText(/8081/).waitFor();
    await by('[data-unit] summary').filter({ hasText: 'Таймеры' }).click();
    await by('[data-unit] details[open]').getByText('worker.timer', { exact: true }).waitFor();
    await shot('systemd-details');
    await act('unit-preview', 'enable').click();
    await by('dialog')
      .getByText(/Текущее состояние/)
      .waitFor();
    assert.equal(writes.length, 0);
    await submit('unit-apply');
    await act('unit-preview', 'disable').waitFor();
    assert.equal(writes[0].data.plan, 'checked');
    assert.equal(writes[0].data.confirm, true);
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await shot('systemd-mobile');
    await act('unit-limits').click();
    await by('dialog [name=cpu_percent]').fill('25');
    await submit('unit-limits');
    await by('dialog')
      .getByText(/50 → 25/)
      .waitFor();
    await submit('unit-apply');
    await by('dialog').waitFor({ state: 'hidden' });
    assert.deepEqual(writes.at(-1).data.limits, { cpu_percent: 25 });
    await page.setViewportSize(wide);
    info.protected = true;
    info.managed = service.manage = false;
    await nav('services');
    await act('service-view', id).click();
    await by('[data-unit]')
      .getByText(/Служба защищена/)
      .waitFor();
    assert.equal(await act('unit-limits').count(), 0);
    await nav('cleanup');
    await page.setViewportSize({ width: 375, height: 815 });
    await act('disk-scan').click();
    await by('[data-disk-panel]')
      .getByText(/До заполнения примерно 8 дн/)
      .waitFor();
    await by('.disk-area')
      .filter({ hasText: '/mnt/shared' })
      .getByText(/Свободно inode · Нет данных/)
      .waitFor();
    await assertNoOverflow(page);
    await shot('storage-mobile');
    await page.setViewportSize(wide);
    await by('summary').filter({ hasText: 'Тома Docker' }).click();
    await by('.disk-area')
      .getByText(/Инстанс · shop:prod/)
      .waitFor();
    await shot('storage-report');
    await act('disk-details', 'data').click();
    await by('dialog [data-action=preview-clean]').click();
    await by('[data-change=clean-all]').uncheck();
    assert(await act('remove-files').isDisabled());
    await by('[data-change=clean-one][value=first]').check();
    assert.match(await by('#clean-sum').textContent(), /4 КиБ/);
    await shot('storage-selection');
    changed = true;
    await act('remove-files').click();
    await by('dialog [role=alert]')
      .getByText(/изменились/)
      .waitFor();
    assert.equal(writes.length, 2);
    changed = false;
    await act('remove-files').click();
    await by('dialog .clean-confirm').filter({ hasText: 'staging.tmp' }).waitFor();
    assert(!(await by('dialog').innerText()).includes('other.tmp'));
    await act('confirm').click();
    await by('dialog').waitFor({ state: 'hidden' });
    assert.deepEqual(writes.at(-1).data.only, ['first']);
    assert.equal(writes.at(-1).data.confirmed, 'picked');
    await act('job-open', 'disks').click();
    assert.equal(await by('dialog [name=job_action]').inputValue(), 'disks');
    await close();
    await by('summary').filter({ hasText: 'Расширенные настройки' }).click();
    await act('disk-devices').click();
    await by('dialog').getByText('Возможен отказ диска').waitFor();
    await act('disk-review').click();
    await by('dialog')
      .getByText(/только для чтения/)
      .first()
      .waitFor();
    assert.equal(writes.length, 3);
    await close();
    await nav('overview');
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
  }
  console.log(
    'ok  systemd startup and limits, trusted mounts, mobile disk growth, subset cleanup, stale refusal and schedule',
  );
};
