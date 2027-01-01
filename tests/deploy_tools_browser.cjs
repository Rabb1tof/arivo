// Test only fixture replies. No host package manager or disk device is contacted.
const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, expectMissingIndex }) => {
  const wide = page.viewportSize(),
    mobile = { width: 360, height: 800 };
  const by = (s) => page.locator(s);
  const act = (a) => by('[data-action="' + a + '"]');
  const project = 'privateapp',
    repo = 'ssh://git@git.example.test/team/private.git',
    secret = 'TOKEN=fixture-deploy-only';
  const routes = /\/nodes\/local\/(package-[a-z-]+|disk-devices|disk-overview)$/;
  const requests = [],
    writes = [];
  let installed = false,
    smart = false,
    upgraded = false,
    smartReads = 0,
    refreshed = 0,
    repair = true,
    blocked = true,
    unlock;
  const wait = new Promise((resolve) => {
    unlock = resolve;
  });
  let releaseSSHCheck;
  const slowCheck = new Promise((resolve) => {
    releaseSSHCheck = resolve;
  });
  const attempts = [];
  const launches = /\/nodes\/local\/(detect|deploy|preview)$/;
  await page.route(launches, (r) => {
    attempts.push(r.request().url().split('/').pop());
    return r.fulfill({ json: {} });
  });
  const pkg = (name) => ({
    name,
    id: name + ':amd64',
    arch: 'amd64',
    current: '',
    version: '9.6p1',
    trusted: true,
    source: 'Ubuntu noble',
  });
  await page.route(routes, async (r) => {
    const op = r.request().url().split('/').pop(),
      d = r.request().postDataJSON();
    requests.push({ op, d });
    const send = (json) => r.fulfill({ json });
    if (op === 'package-requirements') {
      if (d.ssh) await slowCheck;
      const tools = [
        { kind: 'git', required: true, ready: true, providers: ['git'] },
        {
          kind: 'ssh',
          required: d.ssh,
          ready: installed,
          providers: ['openssh-client'],
          reason: d.ssh ? 'Для этой ссылки нужен клиент OpenSSH.' : 'Для HTTPS не нужен.',
        },
        {
          kind: 'docker',
          required: true,
          ready: true,
          providers: ['docker.io'],
          version: '29.1.4',
        },
      ];
      return send({ manager: 'apt', tools });
    }
    const git = { ...pkg('git'), current: upgraded ? '2.45' : '2.43', version: '2.45' };
    if (op === 'package-list')
      return send({
        available: true,
        recovery: { count: repair ? 1 : 0, blocked: [] },
        choices: [pkg('openssh-client'), git],
        updates: upgraded ? [] : [git],
      });
    if (op === 'package-refresh') return send({ refreshed: ++refreshed, status_failed: true });
    if (op === 'package-install-plan' || op === 'package-upgrade-plan') {
      if (d.component === 'smartmontools' && !refreshed) {
        expectMissingIndex();
        return r.fulfill({ status: 400, json: { error: 'В локальном индексе нет smartmontools' } });
      }
      const changes = [
        d.packages ? git : pkg(d.component),
        { ...pkg('libfixture'), dependency: true },
      ];
      return send({
        plan: 'checked-' + (d.component || 'git'),
        transaction: 'tx',
        start: 1770000000,
        end: 1770001800,
        blocked: blocked ? ['Источник не подтверждён.'] : [],
        changes,
        services: [],
        system: { kernel: '6.8.0' },
        download: 1024,
        space: 1024,
      });
    }
    if (op === 'package-upgrade') {
      writes.push(d);
      upgraded = true;
      return send({
        operation_id: d.request_id,
        operation: 'node.package-upgrade',
        node: 'local',
        state: 'done',
        result: { applied: true, status_failed: true },
      });
    }
    if (op === 'package-install') {
      writes.push(d);
      if (d.component === 'smartmontools') smart = true;
      else {
        await wait;
        installed = true;
      }
      return send({ applied: true, audit_failed: true });
    }
    if (op === 'disk-overview') return send({ checked: 0, items: [] });
    if (op === 'disk-devices') {
      smartReads++;
      return send({
        table: true,
        supported: smart,
        detected: true,
        devices: [],
        prepared: [],
        ...(smartReads === 1 ? {} : { smart_install: true }),
      });
    }
    return r.abort();
  });
  try {
    await nav('projects');
    await by('[data-id=deploy]').first().click();
    await by('[data-action=source-kind][data-id=git]').click();
    await by('#deploy-form [name=project]').fill(project);
    await by('#deploy-form [name=repo]').fill(repo);
    await by('[data-action=editor-mode][data-id=pro]').click();
    await by('#deploy-form [name=env]').fill(secret);
    await by('[data-action=editor-mode][data-id=simple]').click();
    const area = by('[data-deploy-tools]');
    await area.getByText('Проверяем компоненты сервера…').waitFor();
    await act('detect').click();
    await act('detect').filter({ hasText: 'Проверяем компоненты' }).waitFor();
    assert(await act('detect').isDisabled());
    assert.deepEqual(attempts, []);
    const chooseForDraft = require('./draft_language.cjs');
    await chooseForDraft(page, 'de');
    assert.equal(await act('detect').innerText(), 'Komponenten werden geprüft…');
    assert(await act('detect').isDisabled());
    releaseSSHCheck();
    await area.getByText('Fehlende Komponenten · 1').waitFor();
    await by('#detected')
      .filter({ hasText: 'Installieren Sie die erforderlichen Komponenten' })
      .waitFor();
    assert.equal(await act('detect').innerText(), 'Aus Dateien erkennen');
    await chooseForDraft(page, 'ru');
    assert.equal(await act('detect').innerText(), 'Определить по файлам');
    await area.getByText('Не хватает компонентов · 1').waitFor();
    await by('#detected').filter({ hasText: 'Установите нужные компоненты' }).waitFor();
    assert.deepEqual(attempts, []);
    assert.deepEqual(Object.keys(requests.at(-1).d).sort(), ['git', 'method', 'ssh']);
    assert.equal(requests.at(-1).d.ssh, true);
    const choose = async () => {
      await area.getByRole('button', { name: /Проверить установку Клиент OpenSSH/ }).click();
      await act('deploy-package-plan').click();
      await by('dialog')
        .getByText(/libfixture/)
        .waitFor();
    };
    await area.getByRole('button', { name: /Проверить установку Клиент OpenSSH/ }).click();
    await by('dialog')
      .getByText(/Сначала завершите настройку dpkg/)
      .waitFor();
    assert.equal(await act('deploy-package-plan').count(), 0);
    const checked = requests.length;
    for (const [tag, title, verb] of [
      ['de', 'Fehlende Komponenten · 1', 'Installation von OpenSSH-Client prüfen'],
      ['en', 'Missing components · 1', 'Check installation of OpenSSH client'],
      ['ru', 'Не хватает компонентов · 1', 'Проверить установку Клиент OpenSSH'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      assert((await area.innerText()).includes(title));
      assert.equal(await area.getByRole('button', { name: new RegExp(verb) }).count(), 1);
      assert.match(await by('dialog').innerText(), /dpkg/);
      assert(
        await by('#deploy-form [name=env]').evaluate((el, value) => el.value === value, secret),
      );
      assert.equal(requests.length, checked);
      assert.equal(writes.length, 0);
      assert.deepEqual(attempts, []);
    }
    await page.keyboard.press('Escape');
    repair = false;
    await choose();
    await by('dialog').getByText('Источник не подтверждён.').waitFor();
    assert.equal(await by('[data-form=os-approve]').count(), 0);
    assert.equal(writes.length, 0);
    await page.keyboard.press('Escape');
    blocked = false;
    await page.setViewportSize(mobile);
    await area.scrollIntoViewIfNeeded();
    await assertNoOverflow(page);
    await shot('deploy-requirements-mobile');
    await choose();
    assert.match(await by('dialog').innerText(), /План ·.+/);
    assert.match(await by('dialog').innerText(), /9.6p1/);
    await assertNoOverflow(page);
    await shot('deploy-requirements-plan');
    await by('[data-form=os-approve] [type=submit]').click();
    await area.getByText('Установка и проверка').waitFor();
    unlock();
    await area.getByText('Компоненты готовы').waitFor();
    assert.match(await area.innerText(), /Не удалось сохранить запись журнала/);
    assert.equal(writes.length, 1);
    assert.equal(writes[0].confirm, true);
    assert.equal(writes[0].plan, 'checked-openssh-client');
    assert.equal(writes[0].transaction, 'tx');
    await page.setViewportSize(wide);
    await area.getByRole('button', { name: /Проверить обновления Git/ }).click();
    await by('dialog')
      .getByText(/2.43 → 2.45/)
      .waitFor();
    await act('deploy-package-plan').click();
    await by('dialog')
      .getByText(/git · amd64/)
      .waitFor();
    await by('[data-form=os-approve] [type=submit]').click();
    await area.getByText('Компоненты готовы').waitFor();
    assert.equal(writes.length, 2);
    assert.match(await area.innerText(), /Не удалось сохранить состояние операции/);
    assert.deepEqual(writes.at(-1).packages, ['git:amd64']);
    assert.equal(writes.at(-1).plan, 'checked-git');
    await area.getByRole('button', { name: /Проверить обновления Git/ }).click();
    await by('dialog').getByText('Обновлений нет.').waitFor();
    assert.equal(await act('deploy-package-plan').count(), 0);
    await page.keyboard.press('Escape');
    assert.equal(await by('[name=project]').inputValue(), project);
    assert.equal(await by('[name=repo]').inputValue(), repo);
    assert.equal(await by('[name=env]').inputValue(), secret);
    const stored = await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]));
    for (const sensitive of [repo, secret]) {
      assert(!stored.includes(sensitive));
      assert(!JSON.stringify(requests).includes(sensitive));
    }
    await page.setViewportSize(wide);
    await nav('cleanup');
    await by('summary').filter({ hasText: 'Расширенные настройки' }).click();
    await act('disk-devices').click();
    await by('dialog')
      .getByText(/Обновите агент до 0\.11\.1, чтобы установить smartmontools из панели\./)
      .waitFor();
    assert.equal(await act('smart-install').count(), 0);
    await page.keyboard.press('Escape');
    await act('disk-devices').click();
    await act('smart-install').click();
    await by('dialog')
      .getByText(/В локальном индексе нет smartmontools/)
      .waitFor();
    await act('os-retry-index').click();
    assert.equal(refreshed, 0);
    await act('confirm').click();
    await by('dialog')
      .getByText(/smartmontools · amd64/)
      .waitFor();
    assert.equal(refreshed, 1);
    assert.match(
      await by('dialog').innerText(),
      /Список обновлён.+Не удалось сохранить состояние операции/,
    );
    assert.equal(writes.length, 2);
    await by('[data-form=os-approve] [type=submit]').click();
    await by('dialog')
      .getByText(/smartmontools установлен/)
      .waitFor();
    assert.match(await by('dialog').innerText(), /Не удалось сохранить запись журнала/);
    await by('dialog')
      .getByText(/гипервизор/)
      .waitFor();
    assert.equal(await act('smart-install').count(), 0);
    assert.equal(smartReads, 3);
    assert.equal(writes.at(-1).plan, 'checked-smartmontools');
    await page.setViewportSize(mobile);
    await assertNoOverflow(page);
    await shot('smart-recheck-mobile');
    await page.keyboard.press('Escape');
  } finally {
    unlock();
    releaseSSHCheck();
    await page.unroute(launches);
    await page.unroute(routes);
    await page.setViewportSize(wide);
  }
  // An open dialog on failure must not mask the original assertion.
  await nav('overview');
  console.log(
    'ok  deploy package plan, blocked and confirmed install, private draft, smartmontools recheck on virtual disks',
  );
};
