// Real browser sessions. Keep all generated credentials out of screenshots.
const assert = require('node:assert/strict');
const { randomUUID, randomBytes } = require('node:crypto');
const chooseInDialog = require('./dialog_language.cjs');
module.exports = async ({ page, browser, nav, shot, assertNoOverflow }) => {
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('dialog[open]').waitFor({ state: 'hidden' });
  };
  const viewport = page.viewportSize();
  assert.deepEqual(
    await by('#side [data-rail][data-action=go]').evaluateAll((rows) =>
      rows.map((el) => el.dataset.id),
    ),
    [
      'overview',
      'nodes',
      'projects',
      'services',
      'traffic',
      'cleanup',
      'events',
      'integrations',
      'settings',
    ],
  );
  await nav('settings');
  await action('members').click();
  await action('grant-new').click();
  await field('name').fill('tester');
  await field('project').fill('shop');
  await field('instance').fill('dev');
  await field('zones').filter({ visible: true }).first().waitFor();
  await by('dialog [name=zones][value=logs]').check();
  await by('dialog [name=zones][value=backups]').check();
  await shot('invite-member');
  await submit();
  const invite = await by('#new-access').inputValue();
  await close();
  const visitor = await browser.newPage({ viewport: { width: 375, height: 820 } });
  const pass = randomBytes(16).toString('hex');
  try {
    await visitor.goto(new URL('/', page.url()).href);
    await visitor.locator('[data-action=join-team]').click();
    for (const [name, value] of Object.entries({
      name: 'tester',
      code: invite,
      password: pass,
      repeat: pass,
    }))
      await visitor.locator('[data-form=member-signin] [name="' + name + '"]').fill(value);
    await visitor.locator('[data-form=member-signin] [type=submit]').click();
    await visitor.locator('[data-action=go][data-id=settings]').last().waitFor();
    assert.equal(await visitor.locator('#side [data-rail][data-id=integrations]').count(), 0);
    assert.equal(await visitor.locator('#side [data-rail][data-id=nodes]').count(), 0);
    assert.equal(await visitor.locator('.quick-actions, .shortcut-groups').count(), 0);
    assert.equal(await visitor.locator('#side .brand + .server-switch .nodeSelect').count(), 1);
    await assertNoOverflow(visitor);
    await visitor.route('**/nodes/local/backup-status', (route) =>
      route.fulfill({
        json: {
          executor: true,
          installed: true,
          configured: true,
          settings: null,
          trials: [],
          instances: [
            { id: 'shop:dev', count: 1, latest: 1770000000, checked: 1770000040, protected: false },
          ],
          items: [
            {
              id: 'shop:dev',
              snapshot: 'd'.repeat(64),
              bytes: 155,
              created: 1770000000,
              checked: 1770000040,
              volumes: ['data'],
              exports: [],
            },
          ],
          total: 1,
          offset: 0,
          next_offset: null,
          next_instances_offset: null,
        },
      }),
    );
    await visitor.locator('#view [data-action=go][data-id=backups]').click();
    await visitor.locator('#view').getByText('Backups · shop / dev').waitFor();
    assert.equal(await visitor.locator('html').getAttribute('lang'), 'en');
    await visitor
      .locator('#view')
      .getByText(/Ask the server owner to test recovery/)
      .waitFor();
    assert.equal(
      await visitor
        .locator(
          '[data-action=backup-setup],[data-action=backup-start],[data-action=backup-restore]',
        )
        .count(),
      0,
    );
    await assertNoOverflow(visitor);
    await action('members').click();
    await action('grant-revoke').click();
    await action('confirm').click();
    await by('#delegation').waitFor();
    await close();
    await visitor.reload();
    await visitor.locator('[data-action=member-login]').waitFor();
  } finally {
    await visitor.close();
  }

  await nav('integrations');
  await action('manage-api').click();
  await action('grant-diagnostic').press('Enter');
  await field('name').fill('read-shop');
  await field('project').fill('shop');
  await field('instance').fill('prod');
  await field('full_spec').check();
  await page.setViewportSize({ width: 360, height: 800 });
  const selectedScope = by('dialog [data-diagnostic-scope]');
  assert.match(await selectedScope.innerText(), /shop \/ prod/);
  const deadline = await field('expires').inputValue();
  const validateTime = async (tag, before, after) => {
    const date = await page.evaluate(
      ([lang, iso]) =>
        new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(
          new Date(iso),
        ),
      [tag, deadline],
    );
    const line = await selectedScope.locator('span').nth(1).innerText();
    assert.equal(line, before + ' ' + date + ' · ' + after);
    assert.equal(await field('expires').inputValue(), deadline);
  };
  await validateTime('ru', 'До', 'Без журналов');
  await field('diagnostic_logs').check();
  assert.match(await selectedScope.innerText(), /Запрошено чтение журналов/);
  await field('diagnostic_logs').uncheck();
  assert(await by('dialog [type=submit]').isDisabled());
  await action('diagnostic-examples').click();
  await by('[data-review]')
    .getByText(/Журналы выключены/)
    .waitFor();
  await assertNoOverflow(page);
  await shot('diagnostic-key');
  const review = await by('dialog [data-review]').elementHandle();
  for (const [tag, before, after, limit] of [
    ['de', 'Bis', 'Ohne Protokolle', 'Protokollexporte'],
    ['en', 'Until', 'No logs', 'export logs'],
    ['ru', 'До', 'Без журналов', 'выгружать журналы'],
  ]) {
    await chooseInDialog(page, tag);
    await validateTime(tag, before, after);
    assert((await review.innerText()).includes(limit));
    assert.equal(await field('name').inputValue(), 'read-shop');
    assert(await field('full_spec').isChecked());
    assert(!(await field('diagnostic_logs').isChecked()));
    assert(await by('dialog [type=submit]').isEnabled());
    assert.doesNotMatch(await by('dialog').innerText(), /L-WEB-01/);
    await assertNoOverflow(page);
    assert(await by('dialog').evaluate((el) => el.clientWidth + 1 >= el.scrollWidth));
  }
  await field('instance').fill('next');
  assert(await by('dialog [type=submit]').isDisabled());
  await field('instance').fill('prod');
  await page.setViewportSize({ width: 800, height: 360 });
  await action('diagnostic-examples').click();
  await submit();
  const readKey = await by('#new-access').inputValue();
  const headers = { Authorization: 'Bearer ' + readKey };
  const base = new URL('/api/v1/', page.url()).href;
  const details = await page.request.get(base + 'control/capabilities', { headers });
  const scope = await details.json();
  assert.equal(scope.targets.length, 1);
  assert.deepEqual(scope.targets[0].target, { node: 'local', project: 'shop', instance: 'prod' });
  assert.deepEqual(scope.targets[0].operations.map((o) => o.operation).sort(), [
    'node.history',
    'node.projects',
    'panel.diagnose',
    'panel.nodes',
  ]);
  const denied = await page.request.post(base + 'control/nodes/local/service-log-read', {
    headers,
    data: { id: 'docker:shop' },
  });
  assert.equal(denied.status(), 403);
  const mcp = await page.request.post(base + 'mcp', {
    headers,
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'tools/call',
      params: { name: 'node_service_log_read', arguments: { id: 'docker:shop', node: 'local' } },
    },
  });
  assert.equal((await mcp.json()).result.isError, true);
  await close();
  await page.setViewportSize(viewport);
  await action('manage-api').click();
  await action('grant-edit').click();
  await action('diagnostic-advanced').click();
  assert.equal(await field('project').inputValue(), 'shop');
  assert.equal(await field('instance').inputValue(), 'prod');
  await close();
  await action('manage-api').click();
  await action('grant-revoke').click();
  await action('confirm').click();
  await by('#delegation').waitFor();
  assert.equal((await page.request.get(base + 'control/capabilities', { headers })).status(), 401);
  console.log('ok  diagnostic preset scope, read-only examples, HTTP, MCP and immediate revoke');
  await action('grant-new').click();
  await field('name').fill('Agent');
  const expires = by('dialog [name=expires]');
  assert.ok(
    Math.abs((new Date(await expires.inputValue()).getTime() - Date.now()) / 86400000 - 90) < 0.02,
  );
  await action('grant-zones').click();
  assert.equal(await by('dialog [name=rights]:checked').count(), 1);
  assert.equal(await by('dialog [name=nodes]:checked').count(), 1);
  await shot('api-key');
  await page.setViewportSize({ width: 360, height: 800 });
  await assertNoOverflow(page);
  await by('dialog [data-review]').scrollIntoViewIfNeeded();
  await shot('api-key-mobile');
  await page.setViewportSize(viewport);
  await expires.fill('');
  await action('grant-full').click();
  assert.ok(await expires.evaluate((el) => el.required && !!el.value));
  assert.match(await by('[data-expiry]').innerText(), /90 дней/);
  assert(await by('dialog [name=packages][value=restic]').isChecked());
  await action('grant-no-packages').click();
  assert.equal(await by('dialog [name=packages]:checked').count(), 0);
  await action('grant-packages').click();
  assert((await by('dialog [name=packages]:checked').count()) > 10);
  assert.equal(await by('dialog [name=rights]:checked').count(), 4);
  const limits = by('dialog [data-limits]');
  await limits.locator('summary').click();
  await action('add-rule').click();
  await field('rule_mode').selectOption('ask');
  const ruleMode = field('rule_mode');
  const menu = by('dialog #arivo-choices');
  for (const op of ['node.client-list', 'node.client-plan']) {
    await field('rule_operation').selectOption(op);
    assert.equal(await ruleMode.inputValue(), 'deny');
    assert.ok(
      await ruleMode
        .locator('option[value=ask]')
        .evaluate((option) => option.disabled && option.hidden && option.matches(':disabled')),
    );
    // Let the modal finish scrolling before opening its non-scrolling menu.
    await ruleMode.scrollIntoViewIfNeeded();
    await ruleMode.focus();
    await ruleMode.click();
    await menu.waitFor();
    assert.deepEqual(await menu.locator('[role=option]:visible span').allTextContents(), [
      'Запрещено',
      'Разрешить сразу',
    ]);
    await menu.getByRole('option', { name: 'Разрешить сразу' }).click();
    assert.equal(await ruleMode.inputValue(), 'allow');
    await ruleMode.press('Enter');
    assert.equal(await menu.locator('[aria-selected=true] span').innerText(), 'Разрешить сразу');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('Enter');
    assert.equal(await ruleMode.inputValue(), 'deny');
    await ruleMode.press('Enter');
    assert.equal(await menu.locator('[aria-selected=true] span').innerText(), 'Запрещено');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    assert.equal(await ruleMode.inputValue(), 'allow');
    await ruleMode.click();
    await menu.getByRole('option', { name: 'Запрещено' }).click();
    assert.equal(await ruleMode.inputValue(), 'deny');
  }
  await action('drop-rule').click();
  await limits.locator('summary').click();
  assert.equal(await by('dialog [name=nodes]:checked').count(), 1);
  await field('mode').selectOption('ask');
  await field('full_spec').check();
  await submit();
  const token = await by('#new-access').inputValue();
  assert.ok(token.startsWith('arivo_k_'));
  await close();
  const api = await browser.newContext();
  try {
    const url = new URL('/api/v1/control/nodes/local/save-storage', page.url()).href;
    const r = await api.request.post(url, {
      headers: { Authorization: 'Bearer ' + token },
      data: { minutes: 5, request_id: randomUUID() },
    });
    assert.equal(r.status(), 202);
    await action('inbox').click();
    await action('read-all').click();
    await action('review-op').click();
    await by('dialog').getByText('Agent', { exact: true }).waitFor();
    await shot('approval');
    await action('decide-yes').click();
    await by('#inbox').waitFor();
    assert.equal(await by('[data-action=review-op]').count(), 0);
    await close();
    await action('manage-api').click();
    // Simulate duplicating the owner's signed-in tab in this throwaway
    // browser context. Neither the session nor the key is copied into logs.
    const second = page.waitForEvent('popup');
    await page.evaluate(() => {
      window.open(location.href, '_blank');
    });
    const peer = await second;
    peer.setDefaultTimeout(7500);
    try {
      await peer.locator('[data-action=manage-api]').first().click();
      await peer.locator('[data-action=grant-edit]').first().click();
      await peer.locator('dialog [name=name]').fill('Stale editor');
      await action('grant-edit').click();
      await by('dialog [name=zones][value=services]').uncheck();
      await submit();
      await by('#delegation').waitFor();
      await peer.locator('dialog [type=submit]').click();
      await peer.locator('dialog [role=alert]').filter({ hasText: 'Ключ изменён' }).waitFor();
      const stale = await api.request.post(
        new URL('/api/v1/control/nodes/local/services', url).href,
        {
          headers: { Authorization: 'Bearer ' + token },
          data: {},
        },
      );
      assert.equal(stale.status(), 403);
      assert.equal(await by('#delegation').getByText('Stale editor').count(), 0);
    } finally {
      await peer.close();
    }
    await action('grant-revoke').click();
    await action('confirm').click();
    await by('#delegation').waitFor();
    await close();
    const denied = await api.request.get(new URL('/api/v1/openapi.json', url).href, {
      headers: { Authorization: 'Bearer ' + token },
    });
    assert.equal(denied.status(), 401);
  } finally {
    await api.close();
  }
  console.log('ok  invite_scope_revoke_scoped_key_full_profile_and_human_approval');
};
