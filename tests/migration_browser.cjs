// Real browser against a disposable panel. Controlled replies exercise
// network loss, consent and mobile layout, not host operations.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, saveCoverage }) => {
  const wide = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const send = (name) => by('[data-form="' + name + '"] button[type=submit]').click();
  const field = (name) => by('dialog [name="' + name + '"]');
  const id = 'notes:prod';
  const app = {
    id,
    version: '1.2.0',
    project: 'notes',
    instance: 'prod',
    method: 'compose',
    service: 'web',
    repo: 'https://git.example.test/team/notes',
    branch: 'main',
    source: 'compose.yaml',
    port: 8080,
    publish: 9040,
    domains: ['notes.example.test'],
    ports: [],
    variables: ['APP_KEY'],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: 1770000000 },
  };
  const config = { arch: 'x86_64', docker: '29.1.0', compose: '2.37.1', restic: '0.16.4' };
  let submitted = [],
    reviews = [],
    job,
    polls = 0;
  const routes =
    /\/(?:nodes\/local\/projects|panel\/(?:nodes|migration-(?:review|start)|placements))$/;
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop();
    const data = r.request().postDataJSON();
    const send = (json) => r.fulfill({ json });
    if (op === 'nodes') {
      const original = await (await r.fetch()).json();
      return send([
        ...original,
        {
          ...original[0],
          local: false,
          id: 'observer',
          name: 'Наблюдатель',
          online: true,
          control: false,
        },
        {
          ...original[0],
          local: false,
          id: 'target',
          name: 'Другая площадка',
          online: true,
          control: true,
        },
      ]);
    }
    if (op === 'projects') return send([app]);
    if (op === 'migration-review') {
      reviews.push(data);
      job = {
        id: 'review-' + reviews.length,
        state: 'review',
        mode: data.mode,
        method: 'compose',
        source: 'local',
        instance: 'notes:' + (data.as_instance || 'prod'),
        created: 1770000000,
        targets: [{ node: 'target', name: 'Другая площадка', state: 'ready' }],
        domains: app.domains,
        ports: [],
        publish: 9040,
        health: '/ready',
        parallel_required: data.mode === 'copy',
        migration: {
          source_instance: id,
          from: 'Исходный сервер',
          source_running: true,
          volume_bytes: 1048576,
          volumes: { records: 1048576 },
          variables: app.variables,
          git: true,
          registries: 1,
          source_free: 1073741824,
          source_profile: config,
          target_profile: {
            ...config,
            bind: data.bind || 9041,
            missing: 1,
            free: 2147483648,
            required: 268435456,
          },
          sample_speed: 7340032,
          phase: 'review',
        },
      };
      return send(job);
    }
    if (op === 'migration-start') {
      submitted.push(data);
      job.state = 'running';
      job.targets[0].state = 'running';
      job.targets[0].message = 'Передаём копию';
      Object.assign(job.migration, { phase: 'copy', total: 2048, sent: 1024 });
      return send(job);
    }
    if (op === 'placements') {
      if (!data.id) return send(job ? [job] : []);
      polls++;
      if (polls > 1) {
        job.state = job.targets[0].state = 'done';
        job.targets[0].message = 'Проверено';
        Object.assign(job.migration, {
          phase: 'done',
          source_running: false,
          sent: 2048,
          speed: 87000,
          checks: { databases: 1, volumes: 1 },
        });
      }
      return send(job);
    }
    return r.abort();
  });
  try {
    await saveCoverage(true);
    await page.reload();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await nav('projects');
    await act('project', id).click();
    await act('transfer', id).click();
    await by('[data-form=migration-review]').waitFor();
    assert.equal(await field('node').inputValue(), 'target');
    assert(await by('dialog option[value=observer]').evaluate((el) => el.disabled));
    await act('migration-settings').click();
    await by('[data-form=transfer]').waitFor();
    await act('migration-data').click();
    await by('[data-form=migration-review]').waitFor();
    await by('dialog [name=mode][value=copy]').check();
    await by('dialog details summary').click();
    await field('as_instance').fill('copy-a');
    await field('bind').fill('9041');
    await send('migration-review');
    await field('confirm_data').check();
    await field('confirm_pause').check();
    await send('migration-start');
    assert(await field('confirm_parallel').evaluate((e) => e.validity.valueMissing));
    assert.equal(submitted.length, 0);
    await shot('migration-copy-review');
    await act('migration-edit').click();
    assert.equal(await field('as_instance').inputValue(), 'copy-a');
    await by('dialog [name=mode][value=move]').check();
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await shot('migration-mobile');
    await send('migration-review');
    await by('[data-form=migration-start]').waitFor();
    assert.equal(await field('confirm_parallel').count(), 0);
    assert.equal(await by('dialog [name=confirm_data]').isChecked(), false);
    assert.equal(submitted.length, 0);
    await assertNoOverflow(page);
    assert(await by('dialog').evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
    assert.equal(await by('dialog').evaluate((el) => el.scrollTop), 0);
    await shot('migration-review-mobile');
    await page.setViewportSize({ width: 320, height: 730 });
    await assertNoOverflow(page);
    assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await field('confirm_data').focus();
    await page.keyboard.press('Space');
    await field('confirm_pause').check();
    await send('migration-start');
    await by('#placement-state progress').waitFor();
    assert.equal(submitted.length, 1);
    assert.deepEqual(reviews.at(-1), {
      source: 'local',
      node: 'target',
      bind: 9041,
      as_instance: 'copy-a',
      mode: 'move',
      instance: id,
    });
    assert.deepEqual(submitted[0], {
      source: 'local',
      node: 'target',
      id: job.id,
      confirm_pause: true,
      confirm_data: true,
      confirm_stop: true,
      confirm_parallel: false,
    });
    await by('.migration-list')
      .getByText(/Вебхуки/)
      .waitFor();
    const text = await by('#placement-state').innerText();
    assert.match(text, /notes.example.test/);
    assert.match(text, /APP_KEY/);
    assert.match(text, /Данные сохранены/i);
    assert.match(text, /127\.0\.0\.1:9041/);
    assert.equal(await act('stop-source').count(), 0);
    await assertNoOverflow(page);
    await shot('migration-checklist-mobile');
    await page.setViewportSize(wide);
    await act('migration-instance', 'local').click();
    await act('transfer', id).waitFor();
    assert.equal(submitted.length, 1);
    await nav('overview');
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await saveCoverage(true);
    await page.reload();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  }
  console.log(
    'ok  migration source and target selection, explicit parallel consent, progress and mobile switch checklist',
  );
};
