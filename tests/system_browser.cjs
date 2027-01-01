const assert = require('node:assert/strict');

// UI only. Package writes and reboot controls never reach the host.
module.exports = async ({ page, nav, shot, assertNoOverflow, expectRecoveryFailure }) => {
  const by = (s) => page.locator(s);
  const act = (a, id) =>
    by('[data-action="' + a + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const submit = (form) => by('[data-form="' + form + '"] [type=submit]').click();
  const view = page.viewportSize();
  const row = (name, settings = {}) => ({
    id: name + ':amd64',
    name,
    arch: 'amd64',
    dependency: false,
    current: '1.0',
    version: '1.1',
    source: 'Ubuntu/noble',
    trusted: true,
    ...settings,
  });
  const choices = [
    row('restic', { current: '' }),
    row('git'),
    row('tree', { current: '', trusted: false }),
  ];
  const updates = [
    row('libssl3t64', { security: true }),
    row('linux-image-generic', { kernel: true, security: true }),
    row('curl', { held: true }),
    row('nginx'),
  ];
  const system = {
    kernel: '6.8.0-50-generic',
    hostname: 'demo',
    checked: 1770000000,
    boot: 'boot-token',
    last: null,
  };
  const response = { manager: 'apt', available: true, choices, updates, system };
  const plan = {
    system,
    transaction: 'native-preview',
    plan: 'bound-plan',
    start: 1770000000,
    end: 1770003600,
    services: ['nginx.service'],
    download: 56891234,
    space: 67000202,
    blocked: [],
  };
  const servers = ['test', 'north', 'south'].map((node) => ({
    name: 'Сервер ' + node,
    node,
    items: [{ id: 'shop:prod', version: '1.0' }],
  }));
  let reviews = 0;
  let wave = null,
    installed = false,
    upgrades = 0,
    repairs = 0,
    reboots = 0,
    bootChecks = 0;
  const delegated = (data, result, state = 'done') => ({
    operation_id: data.request_id,
    operation: 'node.' + (probe?.op || 'server-reboot'),
    node: 'local',
    state,
    result,
  });
  let probe;
  const checkReply = async (op, answer, submitAction, notice) => {
    probe = { op, answer, calls: 0 };
    await submitAction();
    if (notice) await by('#toast.visible').filter({ hasText: notice }).waitFor();
    else
      await by('[data-package-outcome]')
        .getByText(/Нет подтверждения результата/)
        .waitFor();
    await act('package-reload').click();
    await by('[data-package-outcome] [role=alert]').waitFor({ state: 'hidden' });
    assert.equal(probe.calls, 1, op);
    probe = null;
  };
  const paths =
    /\/(?:nodes\/local\/(?:package-[a-z-]+|system-boot|server-reboot)|panel\/app-update-[a-z-]+)$/;
  // Hold a real UI request until a different dialog owns the same modal.
  const whileReplaced = async (action, op) => {
    let release;
    const held = new Promise((resolve) => (release = resolve));
    const url = new RegExp('/nodes/local/' + op + '$');
    await page.route(
      url,
      async (route) => {
        await held;
        return route.fallback();
      },
      { times: 1 },
    );
    const original = await act(action).elementHandle();
    try {
      await Promise.all([page.waitForRequest(url), original.click()]);
      if (action === 'confirm') await page.keyboard.press('Escape');
      await act('package-sync').click();
      await by('dialog').getByText('Обновить список пакетов?').waitFor();
    } finally {
      release();
    }
    await page.waitForFunction((b) => !b.hasAttribute('data-pending'), original);
    assert.equal(await by('dialog[open] #modal-title').innerText(), 'Обновить список пакетов?');
    await page.keyboard.press('Escape');
  };
  await page.route(paths, (route) => {
    const op = route.request().url().split('/').pop();
    const data = route.request().postDataJSON();
    const send = (json) => route.fulfill({ json });
    if (probe?.op === op) {
      probe.calls++;
      return send(probe.answer(data));
    }
    switch (op) {
      case 'package-list':
        return send(response);
      case 'system-boot':
        bootChecks++;
        return send(system);
      case 'server-reboot':
        assert(data.confirm && data.confirmation === system.hostname && data.request_id);
        assert.equal(data.boot, system.boot);
        system.restart = {
          state: 'pending',
          boot: system.boot,
          kernel: system.kernel,
          at: system.checked,
        };
        if (++reboots === 1) return send({ ...system.restart, audit_failed: true });
        if (reboots === 2)
          return route.fulfill({ status: 200, contentType: 'application/json', body: '{' });
        if (reboots === 3) return send(delegated(data, { state: 'pending', audit_failed: true }));
        if (reboots === 4) return send(delegated(data, { state: 'pending', boot: 'other' }));
        return send({ state: 'pending' }); // Direct acknowledgements require the reviewed boot.
      case 'package-install-plan':
        assert.equal(data.component, 'restic');
        return send({ ...plan, changes: [choices[0], row('libc6', { dependency: true })] });
      case 'package-install':
        assert.equal(data.plan, plan.plan);
        assert.equal(data.transaction, plan.transaction);
        assert(data.confirm && data.request_id);
        installed = true;
        choices[0].current = '1.1';
        return send({ applied: true });
      case 'package-upgrade-plan':
        assert.deepEqual(
          data.packages.sort(),
          updates
            .filter((p) => p.security)
            .map((p) => p.id)
            .sort(),
        );
        assert(data.start > 0 && data.end - data.start === 3600);
        return send({
          ...plan,
          start: data.start,
          end: data.end,
          possible_reboot: true,
          changes: updates.filter((p) => p.security),
        });
      case 'package-upgrade':
        assert(data.impact && data.confirm);
        upgrades++;
        response.pending = {
          id: 'schedule',
          packages: data.packages,
          start: data.start,
          end: data.end,
        };
        if (upgrades === 2)
          return route.fulfill({ status: 200, contentType: 'application/json', body: '{' });
        return send({ scheduled: true });
      case 'package-configure-plan':
        assert.deepEqual(data, {});
        return send({
          ...plan,
          download: 0,
          space: 0,
          changes: response.package_states.filter((p) =>
            ['configure', 'triggers'].includes(p.state),
          ),
        });
      case 'package-configure':
        assert(data.confirm && data.impact && data.request_id);
        assert.equal(data.packages, undefined);
        assert.equal(data.plan, plan.plan);
        assert.equal(data.transaction, plan.transaction);
        repairs++;
        if (repairs === 1)
          return route.fulfill({
            status: 400,
            json: { error: 'Состав триггеров изменился. Откройте новый план.' },
          });
        response.recovery = { count: 0, blocked: [] };
        response.package_states[1].state = 'installed';
        response.package_states[2].state = 'installed';
        response.activity = { state: 'done', action: op, count: 2, finished: plan.start };
        return send({ applied: true });
      case 'package-cancel':
        assert.equal(data.id, 'schedule');
        response.pending = null;
        if (upgrades === 2) return send({});
        return send({ cancelled: true });
      case 'app-update-status':
        return send({ plan: wave });
      case 'app-update-options':
        return send({ servers });
      case 'app-update-plan':
        reviews++;
        assert.deepEqual(
          data.targets.map((t) => t.node),
          ['test', 'south', 'north'],
        );
        return send({
          id: 'group',
          created: 1770000000,
          start: 1770000001,
          end: 1770003600,
          steps: data.targets.map((t) => ({
            target: t,
            server: t.node,
            state: 'waiting',
            from: '1.0',
            to: '1.1',
            warning: 'Сверьте совместимость образов и отсутствие миграций данных.',
            labels: { warning: { key: 'server.wave.images', args: {} } },
          })),
        });
      case 'app-update-start':
        assert(data.confirm && data.reviewed);
        assert.equal(data.id, 'group');
        assert.equal(data.created, 1770000000);
        assert.deepEqual(
          data.targets.map((t) => t.node),
          ['test', 'south', 'north'],
        );
        assert(!data.labels && !data.steps);
        wave = {
          ...data,
          state: 'paused',
          generation: 9,
          steps: data.targets.map((t, i) => ({
            target: t,
            server: t.node,
            state: ['done', 'failed', 'waiting'][i],
            message: i === 1 ? 'Сервер недоступен' : '',
            from: '1.0',
            to: '1.1',
          })),
        };
        return send(wave);
      case 'app-update-resume':
        assert(data.confirm && data.id === 'group' && data.generation === 9 && !data.intent);
        wave.state = 'done';
        wave.steps = wave.steps.map((r) => ({ ...r, state: 'done', message: 'Запуск проверен' }));
        return send(wave);
      default:
        throw Error('Unexpected request ' + op);
    }
  });
  try {
    await nav('services');
    await act('service-filter', 'components').click();
    await act('os-install').click();
    await act('install-preview', 'restic').waitFor();
    assert(await act('install-preview', 'tree').isDisabled());
    const install = async () => {
      await act('install-preview', 'restic').click();
      await submit('os-approve');
    };
    for (const bad of [
      {},
      { scheduled: true },
      { applied: true, unchanged: true },
      { applied: 'true' },
      { operation_id: 'another-id', state: 'done', result: { applied: true } },
    ])
      await checkReply('package-install', () => bad, install);
    for (const missing of [{ operation: null }, { node: undefined }, { node: 'other' }])
      await checkReply(
        'package-install',
        (data) => ({ ...delegated(data, { applied: true }), ...missing }),
        install,
      );
    await checkReply(
      'package-install',
      (data) => delegated(data, {}, 'pending'),
      install,
      'отправлен владельцу',
    );
    await checkReply(
      'package-install',
      (data) => delegated(data, { unchanged: true }),
      install,
      'уже установлены',
    );
    await act('install-preview', 'restic').click();
    await by('dialog')
      .getByText(/Зависимости/)
      .waitFor();
    await submit('os-approve');
    await by('dialog[open]').waitFor({ state: 'hidden' });
    assert(installed);
    await nav('updates');
    await act('os-target').click();
    const sync = async () => {
      await act('package-sync').click();
      await act('confirm').click();
    };
    await checkReply('package-refresh', () => ({ refreshed: 'now' }), sync);
    await checkReply(
      'package-refresh',
      (data) => delegated(data, { refreshed: 123 }, 'unknown'),
      sync,
    );
    await checkReply(
      'package-refresh',
      (data) => delegated(data, { refreshed: 123, audit_failed: true }),
      sync,
      'запись журнала',
    );
    await act('os-select', 'security').click();
    assert.equal(await by('[name=packages]:checked').count(), 2);
    assert(await by('input[value="curl:amd64"]').isDisabled());
    await by('[data-form=os-preview] [name=when]').selectOption('later');
    const tomorrow = await page.evaluate(() => {
      const d = new Date(Date.now() + 86400000);
      return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    });
    await by('[data-form=os-preview] [name=at]').fill(tomorrow);
    await submit('os-preview');
    await by('dialog [name=impact]').waitFor();
    await page.setViewportSize({ width: 375, height: 812 });
    await assertNoOverflow(page);
    await by('dialog')
      .getByText(/linux-image-generic/)
      .first()
      .waitFor();
    await shot('package-plan-mobile');
    await submit('os-approve');
    await by('dialog [role=alert]').filter({ hasText: 'Подтвердите' }).waitFor();
    assert.equal(upgrades, 0);
    await by('dialog [name=impact]').check();
    await submit('os-approve');
    await act('package-cancel').click();
    await whileReplaced('confirm', 'package-cancel');
    await act('package-cancel').waitFor({ state: 'detached' });
    assert.equal(upgrades, 1);
    // The second response is truncated after scheduling. The refreshed
    // window is real, so the form must not report a definite rejection.
    await act('os-select', 'security').click();
    await by('[data-form=os-preview] [name=when]').selectOption('later');
    await by('[data-form=os-preview] [name=at]').fill(tomorrow);
    await submit('os-preview');
    await by('dialog [name=impact]').check();
    await submit('os-approve');
    await by('[data-package-outcome]')
      .getByText(/Нет подтверждения результата/)
      .waitFor();
    await act('package-cancel').click();
    await act('confirm').click();
    await act('package-cancel').waitFor({ state: 'detached' });
    assert.equal(upgrades, 2);
    await by('#toast.visible').filter({ hasText: 'Отмена не подтверждена' }).waitFor();
    assert.equal(await by('dialog[open] [data-action=confirm]').count(), 0);
    await whileReplaced('reboot-review', 'system-boot');
    assert.equal(bootChecks, 1);
    assert.equal(reboots, 0);
    await act('reboot-review').click();
    await by('dialog [name=host]').fill('другой-сервер');
    await by('dialog [name=confirm]').check();
    await submit('reboot-approve');
    await by('dialog [role=alert]').filter({ hasText: 'Сверьте имя' }).waitFor();
    assert.equal(reboots, 0);
    for (const [i, notice] of [
      'запись журнала',
      'Не повторяйте команду',
      'запись журнала',
      'Не повторяйте команду',
      'Не повторяйте команду',
    ].entries()) {
      if (i) {
        system.boot = 'new-boot-' + i;
        system.restart = null;
        await act('package-reload').click();
        await act('reboot-review').click();
        await by('dialog [name=confirm]').check();
      }
      await by('dialog [name=host]').fill(system.hostname);
      await submit('reboot-approve');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      await by('#view [role=alert]').filter({ hasText: notice }).waitFor();
      assert(await act('reboot-review').isDisabled());
      assert.equal(reboots, i + 1);
      assert.equal(bootChecks, [2, 4, 5, 7, 9][i]);
    }
    system.restart = null;
    response.package_states = [
      row('sudo', { state: 'unchanged' }),
      row('nginx', { state: 'configure', current: '1.1', matches_plan: true }),
      row('libc-bin', { state: 'triggers', current: '1.1', matches_plan: false }),
      row('curl', { state: 'installed', current: '1.1' }),
    ];
    response.recovery = { count: 2, blocked: [] };
    response.activity = {
      state: 'failed',
      message: 'Настройка · nginx. Проверьте состояние пакетов.',
    };
    await act('package-reload').click();
    await act('configure-preview').waitFor();
    assert.equal(await by('[data-form=os-preview]').count(), 0);
    for (const label of ['Не обновлено', 'Требуется настройка', 'Ожидает обработки', 'Установлено'])
      await by('#view').getByText(label, { exact: true }).first().waitFor();
    await act('configure-preview').click();
    await by('dialog').getByText('nginx.service').waitFor();
    await by('dialog').getByText('Версия совпадает с последним планом Arivo').waitFor();
    await by('dialog').getByText('Вне последнего плана Arivo').waitFor();
    assert.equal(await by('dialog').getByText('sudo:amd64').count(), 0);
    await submit('os-approve');
    await by('dialog [role=alert]').filter({ hasText: 'Подтвердите' }).waitFor();
    assert.equal(repairs, 0);
    await assertNoOverflow(page);
    await shot('package-recovery-mobile');
    expectRecoveryFailure();
    await by('dialog [name=impact]').check();
    await submit('os-approve');
    await by('#view [role=alert]').filter({ hasText: 'Состав триггеров' }).waitFor();
    await page.setViewportSize(view);
    await nav('updates');
    await act('os-target').click();
    await act('configure-preview').click();
    assert.equal(repairs, 1);
    await by('dialog [name=impact]').check();
    await submit('os-approve');
    await by('#view')
      .getByText(/Настройка завершена и проверена/)
      .waitFor();
    assert.equal(await act('configure-preview').count(), 0);
    assert.equal(repairs, 2);
    await nav('updates');
    await act('wave-open').click();
    for (let i = 0; i < 3; i++) await act('wave-add').click();
    await act('wave-up', '2').click();
    await submit('wave-setup');
    await by('dialog [name=reviewed]').check();
    for (const [tag, warning] of [
      ['de', 'Kompatibilität der Images'],
      ['en', 'images are compatible'],
      ['ru', 'Сверьте совместимость образов'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await by('dialog').innerText()).includes(warning));
      assert(await by('dialog [name=reviewed]').isChecked());
      assert.equal(reviews, 1);
      assert.equal(wave, null);
    }
    await submit('wave-confirm');
    await act('wave-resume').waitFor();
    assert((await by('#view').innerText()).includes('Сервер недоступен'));
    await assertNoOverflow(page);
    await shot('app-rollout-pause');
    await act('wave-resume').click();
    await act('confirm').click();
    await by('#view').getByText('Запуск проверен').first().waitFor();
    assert.equal(wave.state, 'done');
  } finally {
    await page.unroute(paths);
    await page.setViewportSize(view);
  }
  console.log(
    'ok  OS package impact, window and cancellation, invalid reboot confirmation, group order and continuation',
  );
};
