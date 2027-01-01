const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, saveCoverage }) => {
  const by = (s) => page.locator(s);
  const act = (a, id) =>
    by('[data-action="' + a + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (f) => by('[data-form="' + f + '"] [type=submit]').click();
  const wide = page.viewportSize();
  await nav('overview');
  await act('go', 'monitor').first().click();
  await by('svg[data-detail][tabindex="0"]').first().focus();
  await page.keyboard.press('End');
  await page.keyboard.press('ArrowLeft');
  await act('chart-events').click();
  await by('#view')
    .getByText(/Рядом с точкой графика/)
    .waitFor();
  await submit('timeline-filter');
  await by('#timeline-list').waitFor();
  await shot('change-timeline');
  const id = 'notes:prod';
  const app = {
    id,
    version: '1.2.0',
    project: 'notes',
    instance: 'prod',
    method: 'docker',
    service: 'app',
    repo: 'https://git.example.test/team/shop',
    branch: 'main',
    source: 'Dockerfile',
    port: 8080,
    domains: ['app.example.test'],
    ports: [],
    variables: [],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: 1770000000 },
  };
  const sha = '7'.repeat(40);
  const info = {
    id,
    release: app.runtime.release,
    artifacts: [{ artifact: sha, label: 'Git', count: 0 }],
    artifact: sha,
    files: [],
    warnings: [],
    items: [],
    total: 0,
    offset: 0,
    reported: false,
    has_git: true,
  };
  const alert = {
    key: 'check',
    name: 'sample',
    code: 'ADV-17',
    version: '1.2.0',
    fixed: '1.2.1',
    status: 'review',
    confidence: 'report',
    source: 'CI',
    labels: { source: { key: 'server.evidence.source', args: {} } },
    instances: [id],
  };
  const evidenceCalls = [];
  let attached = false,
    done = false,
    probe;
  const site = {
    instance: id,
    host: 'app.example.org',
    port: 443,
    kind: 'https',
    code: 0,
    expected: null,
  };
  const routes =
    /\/(?:nodes\/local\/(?:projects|dependencies|dependency-attach|dependency-requests|advisories|advisory-defer)|panel\/(?:nodes|probe-[a-z]+|diagnose))$/;
  await page.route(routes, async (route) => {
    const op = route.request().url().split('/').pop();
    const body = route.request().postDataJSON();
    const send = (json) => route.fulfill({ json });
    if (['dependencies', 'advisories', 'dependency-attach', 'advisory-defer'].includes(op))
      evidenceCalls.push(op);
    switch (op) {
      case 'nodes': {
        const response = await route.fetch();
        const nodes = await response.json();
        return send([
          ...nodes,
          {
            ...nodes[0],
            local: false,
            id: 'observer',
            name: 'Тестовый наблюдатель',
            online: true,
            control: true,
          },
        ]);
      }
      case 'projects':
        return send([app]);
      case 'probe-list':
        return send({ items: probe ? [probe] : [] });
      case 'probe-options':
        return send({ sites: [site] });
      case 'probe-save':
        assert.equal(body.node, 'local');
        assert.equal(body.observer, 'observer');
        assert.equal(body.site.host, site.host);
        probe = {
          ...body,
          id: 'probe1',
          state: 'up',
          history: [],
          last: { ok: true, at: 1770000000, elapsed_ms: 82, detail: 'HTTP 200' },
          next: 1770000300,
        };
        probe.history.push(probe.last);
        return send(probe);
      case 'probe-run':
        probe.state = 'unknown';
        probe.last = { ok: null, at: 1770000120, detail: 'Наблюдатель недоступен' };
        probe.history.unshift(probe.last);
        return send(probe);
      case 'diagnose':
        return send({
          type: 'web',
          checked: 1770000000,
          id,
          access_log: true,
          probes: probe ? [probe] : [],
          items: [
            { area: 'Процесс', status: 'ok', detail: 'Приложение запущено', next: '' },
            {
              area: 'DNS',
              status: 'warning',
              detail: 'Ожидаемый адрес не найден',
              next: 'Сверьте A и AAAA.',
            },
          ],
        });
      case 'dependencies':
        return send(info);
      case 'dependency-attach':
        assert(body.confirm && body.release === app.runtime.release && body.artifact === sha);
        info.reported = true;
        info.total = 1;
        info.checked = 1770000000;
        info.files = ['Отчёт CI'];
        info.file_labels = [{ key: 'server.evidence.ci', args: {} }];
        info.warnings = ['legacy'];
        info.warning_labels = [{ key: 'server.evidence.limit', args: {} }];
        info.items = [
          {
            name: 'sample',
            version: '1.2.0',
            ecosystem: 'npm',
            source: 'Отчёт CI',
            labels: { source: { key: 'server.evidence.ci', args: {} } },
            findings: [{ code: 'ADV-17', fixed: '1.2.1', state: 'review' }],
          },
        ];
        attached = true;
        return send({ count: 1 });
      case 'dependency-requests':
        return send({
          items: [
            {
              number: 8,
              author: 'renovate',
              branch: 'sample-1.x',
              link: 'https://git.example.test/team/shop/pull/8',
            },
            { number: 9, author: 'fake', link: 'https://other.invalid/private' },
          ],
        });
      case 'advisories':
        return send({
          items: [alert],
          totals: { review: 1 },
          vendor_state: 'unavailable',
          vendor_error: 'Temporarily offline',
          labels: {
            vendor_error: {
              key: 'server.evidence.unavailable',
              args: { vendor: 'Ubuntu', reason: { key: 'server.evidence.timeout', args: {} } },
            },
          },
          checked: 1770000300,
          warnings: [],
          offset: 0,
          total: 1,
        });
      case 'advisory-defer':
        assert.equal(body.key, alert.key);
        if (body.resume) {
          delete alert.deferred;
          done = true;
        } else alert.deferred = body;
        return send({ ok: true });
      default:
        throw Error(op);
    }
  });
  try {
    await saveCoverage(true);
    await page.reload();
    await by('#timeline-list').waitFor();
    await nav('projects');
    await act('project', id).click();
    await act('release-history', id).click();
    await by('#timeline-list').waitFor();
    assert.equal(await by('[data-form=timeline-filter] [name=target]').inputValue(), id);
    await act('project', id).click();
    await act('dependency-open').click();
    await by('#dependency-list')
      .getByText(/нет отчёта/)
      .waitFor();
    await act('dependency-add').click();
    await by('dialog [name=file]').setInputFiles({
      name: 'sbom.json',
      mimeType: 'application/json',
      buffer: Buffer.from('{"bomFormat":"CycloneDX"}'),
    });
    await by('dialog [name=confirm]').check();
    await submit('attach-components');
    await by('#dependency-list')
      .getByText(/ADV-17/)
      .waitFor();
    assert(attached);
    const afterAttachment = evidenceCalls.length;
    for (const [tag, source, warning] of [
      ['de', 'CI-Bericht', 'Berichtsgrenze erreicht'],
      ['en', 'CI report', 'Report limit reached'],
      ['ru', 'Отчёт CI', 'Достигнут лимит отчёта'],
    ]) {
      await require('./draft_language.cjs')(page, tag);
      const text = await by('#dependency-list').innerText();
      assert(text.includes(source) && text.includes(warning));
      assert(text.includes('ADV-17') && text.includes('1.2.1') && text.includes(sha));
      assert.equal(evidenceCalls.length, afterAttachment);
    }
    await act('dependency-pr').click();
    await by('#dependency-links a').waitFor();
    assert.equal(await by('#dependency-links a').count(), 1);
    await act('insights-open').click();
    await act('advisory-mute').click();
    await by('dialog [name=reason]').fill('Проверка обновления');
    const beforeDeferral = evidenceCalls.length;
    for (const [tag, source, timeout] of [
      ['de', 'Komponenten- oder CI-Bericht', 'Zeitüberschreitung'],
      ['en', 'Component or CI report', 'request timed out'],
      ['ru', 'Отчёт состава или CI', 'истекло время'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      const text = await by('#advisory-view').innerText();
      assert(text.includes(source) && text.includes(timeout));
      assert(text.includes('ADV-17'));
      assert.equal(await by('dialog [name=reason]').inputValue(), 'Проверка обновления');
      assert.equal(evidenceCalls.length, beforeDeferral);
    }
    await submit('advisory-delay');
    await act('advisory-resume').click();
    await act('advisory-mute').waitFor();
    assert(done);
    await act('dependency-open', id).click();
    await act('project', id).click();
    await act('probe-new', id).click();
    await by('[data-form=add-probe]').waitFor();
    await submit('add-probe');
    await act('probe-check').click();
    await by('#availability-list').getByText('Нет измерения', { exact: true }).waitFor();
    await act('probe-details').click();
    await by('dialog')
      .getByText(/Последний простой/)
      .waitFor();
    await page.keyboard.press('Escape');
    await act('diagnose', id).click();
    await by('dialog').getByText('Приложение запущено', { exact: true }).waitFor();
    await page.setViewportSize({ width: 375, height: 815 });
    await assertNoOverflow(page);
    await shot('diagnosis-mobile');
    await act('diagnosis-requests').click();
    await by('[data-form=request-filters]').waitFor();
    assert.equal(await by('[data-form=request-filters] [name=instance]').inputValue(), id);
    assert(await by('[data-form=request-filters] [name=from]').inputValue());
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(wide);
    await saveCoverage(true);
    await page.reload();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
  }
  console.log(
    'ok  chart time, report binding, PR origin, deferrals, observer and scoped request links',
  );
};
