// Deliberately delayed client commands. The server and all keys are synthetic.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');

module.exports = async function operationsReview(browser) {
  const page = await browser.newPage({ viewport: { width: 1366, height: 840 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'operations-review-controls');
  page.setDefaultTimeout(7500);
  const by = (selector) => page.locator(selector);
  const act = (name) => by('[data-action="' + name + '"]:visible').first();
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('#modal[open]').waitFor({ state: 'hidden' });
  };
  const go = (route) => page.goto(origin + '/#' + route);
  const root = origin + '/api/v1/';
  const intercept = (path, fn) =>
    page.route(root + path, (r) => r.fulfill({ json: fn(r.request().postDataJSON()) }));
  const now = Math.floor(Date.now() / 1000);
  const instance = {
    id: 'outline:prod',
    project: 'outline',
    instance: 'prod',
    version: 'release',
    method: 'compose',
    service: 'app',
    repo: '',
    source: 'templates/outline/compose.yaml',
    template: 'outline',
    port: 0,
    domains: [],
    variables: [],
    paths: [],
    ports: [],
    runtime: { release: 'a'.repeat(32), running: true, targets: [], changed: now },
  };
  const node = {
    id: 'local',
    local: true,
    control: true,
    online: true,
    version: '0.18.0-rc.1',
    snapshot: {
      ts: now,
      host: { name: 'panel-fixture', cores: 1, total: 2 ** 30, capacity: 4 * 2 ** 30 },
      privileges: { enabled: ['apps'] },
    },
  };
  const history = {
    id: 'retired',
    detached: true,
    paused: true,
    node: 'old',
    observer: 'local',
    former_target: 'Edge',
    site: { instance: instance.id, kind: 'https', host: 'edge.example.test', port: 443 },
    interval: 5,
    threshold: 2,
    history: [{ at: now, detail: 'Last confirmed probe', ok: true, elapsed_ms: 100 }],
    state: 'paused',
  };
  let deleted = false;
  const profile = { id: instance.id, provider: 'outline', endpoint: 'vpn.example.test:1234' };
  const hidden = 'fixture-response-that-must-stay-hidden';
  let pending;
  let replies = 0;
  let selected = 0;
  let decisions = 0;
  let approved = false;
  const statuses = [];
  const receipts = [];
  const delay = async (route) => {
    const body = route.request().postDataJSON();
    if (body.approve) {
      approved = true;
      decisions++;
    } else selected++;
    await new Promise((resolve) => {
      pending = resolve;
    });
    replies++;
    await route.fulfill({
      json: {
        node: 'local',
        applied: true,
        one_time: { ...profile, recipient: 'Sample', credential: hidden },
      },
    });
  };
  try {
    await intercept('auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'qa' },
      server_tools: true,
      access_version: 6,
    }));
    await intercept('panel/nodes', () => [node]);
    await intercept('panel/inbox', () => ({
      unread: 0,
      decisions: approved ? 0 : 1,
      items: approved
        ? []
        : [
            {
              id: 'decision',
              operation_id: 'approved',
              kind: 'key',
              actor: 'Operator',
              node: 'local',
              operation: 'node.client-issue',
              resource: instance.id,
              created: now,
              expires: now + 600,
              state: 'pending',
              can_decide: true,
              title: 'Выдать ключ Outline',
              summary: {},
            },
          ],
    }));
    await intercept('nodes/local/projects', () => [instance]);
    await intercept('nodes/local/package-requirements', () => ({ tools: [] }));
    await intercept('nodes/local/client-list', () => {
      statuses.push('list');
      return {
        ...profile,
        entries: replies
          ? [
              {
                kind: 'key',
                title: 'Sample',
                target: 'opaque',
                state: 'active',
                action: 'revoke-key',
              },
            ]
          : [],
      };
    });
    await intercept('nodes/local/client-plan', () => ({
      ...profile,
      action: 'issue-key',
      operation: 'client-issue',
      recipient: 'Sample',
      title: 'Подключение',
      impact: 'До отзыва',
      prepared: now,
      plan: 'checked',
    }));
    await page.route(root + 'nodes/local/client-issue', delay);
    await page.route(root + 'panel/decision', delay);
    await intercept('panel/probe-list', (d) => ({ items: d.node === 'old' ? [history] : [] }));
    await intercept('panel/jobs', () => ({
      jobs: [],
      events: [],
      builtin: deleted
        ? []
        : [
            {
              id: 'retired',
              title: 'Edge · HTTPS',
              targets: ['old', 'local'],
              builtin: 'availability',
              action: 'availability',
              cron: 'Каждые 5 минут',
              zone: 'UTC',
              paused: true,
              detached: true,
              former_target: 'Edge',
            },
          ],
    }));
    await intercept('panel/probe-delete', (body) => {
      receipts.push(body);
      deleted = true;
      return { removed: true };
    });
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.hero').waitFor();
    await go('project/outline%3Aprod');
    await by('[data-client-block]').filter({ hasText: '--enable clients' }).waitFor();
    assert.equal(await act('client-open').count(), 0);
    assert.deepEqual(statuses, []);
    node.snapshot.privileges.enabled.push('clients');
    await by('[data-client-block] [data-action=retry]').click();
    await act('client-open').click();
    await by('[data-action=client-command][data-id=issue-key]').click();
    await by('[data-form=client-editor] [name=name]').fill('Sample');
    await by('[data-form=client-editor] [type=submit]').click();
    const settle = async (approval) => {
      const url = root + (approval ? 'panel/decision' : 'nodes/local/client-issue');
      const control = approval ? act('decide-yes') : by('[data-form=client-apply] [type=submit]');
      await Promise.all([page.waitForRequest(url), control.click()]);
      await by('dialog [role=status]').filter({ hasText: 'Не закрывайте окно' }).waitFor();
      await close();
      await by('#toast').filter({ hasText: 'Проверьте список клиентов' }).waitFor();
      await Promise.all([page.waitForResponse(url), Promise.resolve().then(() => pending())]);
      await page.waitForFunction(() => !document.querySelector('#modal[open]'));
      assert.equal(await by('#client-secret').count(), 0);
      assert(
        !(
          await page.evaluate(() =>
            JSON.stringify([localStorage, sessionStorage, document.body.innerText]),
          )
        ).includes(hidden),
      );
      await act('client-open').click();
      await by('[data-client-unconfirmed]').filter({ hasText: 'отзовите' }).waitFor();
      assert.equal(await by('[data-action=client-command][data-id=issue-key]').count(), 0);
      await act('client-reconciled').click();
      await by('[data-action=client-command][data-id=issue-key]').waitFor();
      await close();
    };
    await settle(false);
    await act('inbox').click();
    await act('review-op').click();
    await settle(true);
    assert.equal(selected, 1);
    assert.equal(decisions, 1);
    console.log(
      'ok  a late one-time reply or approval leaves a review warning without a secret or duplicate request',
    );

    const agentCode = 'ephemeral-fixture-invitation';
    const invitation = {
      id: 'connect',
      operation_id: 'connect',
      kind: 'key',
      actor: 'Access operator',
      node: 'local',
      operation: 'panel.invite',
      created: now,
      expires: now + 600,
      state: 'pending',
      can_decide: true,
      title: 'Пригласить сервер',
      summary: { Панель: 'example.test:8732' },
    };
    let sent = 0;
    await intercept('panel/inbox', () => ({
      unread: 0,
      decisions: sent ? 0 : 1,
      items: sent ? [] : [invitation],
    }));
    await intercept('panel/decision', (data) => {
      assert.deepEqual(data, { id: 'connect', approve: true });
      sent++;
      return {
        state: 'done',
        node: 'local',
        one_time: {
          kind: 'agent',
          code: agentCode,
          expires: now + 600,
          fingerprint: 'SHA256:fixture',
          control: true,
          updates: true,
        },
      };
    });
    await act('inbox').click();
    await act('review-op').click();
    assert.match(await by('dialog').innerText(), /example\.test:8732/);
    await act('decide-yes').click();
    await by('#invitation').waitFor();
    assert.equal((await by('#invitation').inputValue()).trim(), agentCode);
    assert.match(await by('dialog').innerText(), /arivo join --control --updates/);
    await close();
    assert.equal(sent, 1);
    assert.ok(
      !(
        await page.evaluate(() =>
          JSON.stringify([localStorage, sessionStorage, document.body.innerText]),
        )
      ).includes(agentCode),
    );
    console.log('ok  approving owner gets the exact invitation once and does not persist the code');

    const allDomains = Array.from({ length: 128 }, (_, i) => 'app' + i + '.example.test');
    await intercept('panel/inbox', () => ({
      unread: 0,
      decisions: 1,
      items: [
        {
          ...invitation,
          id: 'history',
          operation_id: 'history',
          operation: 'node.access-log-save',
          title: 'Настроить сбор обращений',
          summary: { 'Проекты через прокси': 'Все проекты', 'Домены через прокси': allDomains },
        },
      ],
    }));
    const previousSize = page.viewportSize();
    await page.setViewportSize({ width: 360, height: 800 });
    await act('inbox').click();
    await act('review-op').click();
    await by('dialog dd').filter({ hasText: 'Все проекты' }).waitFor();
    await by('dialog summary').filter({ hasText: 'Показать список · 128' }).press('Enter');
    const expanded = by('dialog details[open]');
    assert.match(await expanded.innerText(), /app127\.example\.test/);
    assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await close();
    await page.setViewportSize(previousSize);
    console.log('ok  proxy log approval shows the full list and unrestricted projects on mobile');

    // Both operations can finish after their dialog was closed. A late
    // reply must not dismiss a new draft or submit the old action again.
    {
      const path = 'nodes/local/access-log';
      let policy = {
        revision: 'original',
        settings: {
          enabled: true,
          panel: true,
          proxy: false,
          identify: true,
          user_agent: false,
          network: false,
          full_ip: false,
          days: 7,
          mib: 100,
          projects: [],
          domains: [],
        },
      };
      const sent = [];
      await intercept(path, () => ({ items: [] }));
      await intercept(path + '-settings', () => policy);
      await go('requests');
      const days = by('dialog[open] [name=days]');
      for (const op of ['clear', 'save']) {
        let resume;
        const delay = new Promise((resolve) => (resume = resolve));
        const endpoint = root + path + '-' + op;
        await page.route(endpoint, async (r) => {
          const data = r.request().postDataJSON();
          sent.push(op);
          assert(data.confirm && data.request_id);
          await delay;
          if (op === 'save') {
            assert.equal(data.revision, policy.revision);
            assert.equal(data.settings.days, 37);
            policy = { revision: 'updated', settings: data.settings };
          }
          await r.fulfill({ json: true });
        });
        if (op === 'clear') {
          await act('request-clear').click();
          assert.match(await by('dialog').innerText(), /фильтры не ограничивают удаление/);
        }
        const source = await (
          op === 'clear' ? act('confirm') : by('[data-form=request-settings]')
        ).elementHandle();
        const submit = op === 'clear' ? act('confirm') : by('dialog [type=submit]');
        try {
          await Promise.all([page.waitForRequest(endpoint), submit.click()]);
          await close();
          await act('request-settings').click();
          await days.fill(op === 'clear' ? '37' : '44');
        } finally {
          resume();
        }
        await page.waitForFunction((el) => !el.dataset.pending, source);
        assert.equal(await days.inputValue(), op === 'clear' ? '37' : '44');
      }
      await close();
      await act('request-settings').click();
      assert.equal(await days.inputValue(), '37');
      await by('dialog [name=identify]').uncheck();
      assert(await by('dialog [name=clear_history]').evaluate((el) => el.required));
      await close();
      assert.deepEqual(sent, ['clear', 'save']);
      console.log(
        'ok  late journal replies preserve a replacement draft and reopening reads the saved policy',
      );
    }

    await go('jobs');
    await by('[data-action=job-detail][data-id=retired]').click();
    await by('[data-probe-history]').filter({ hasText: 'Last confirmed probe' }).waitFor();
    assert.equal(await act('job-origin').count(), 0);
    await act('probe-remove').click();
    await act('confirm').click();
    await by('[data-action=job-detail][data-id=retired]').waitFor({ state: 'detached' });
    assert.deepEqual(receipts, [{ node: 'old', observer: 'local', id: 'retired', confirm: true }]);
    assert.equal(new URL(page.url()).hash, '#jobs');
    console.log(
      'ok  an archived probe can be reviewed and removed without opening a different server',
    );

    const candidate = '12af'.repeat(10);
    await intercept('panel/app-update-status', () => ({
      plan: {
        id: 'legacy',
        state: 'paused',
        generation: 1,
        start: now - 60,
        end: now + 60,
        steps: [
          {
            server: 'local',
            target: { id: 'shop:prod' },
            state: 'unknown',
            after: '',
            from: 'old',
            to: candidate,
          },
        ],
      },
    }));
    await go('updates/apps');
    await by('.warn').filter({ hasText: 'Повторная установка заблокирована' }).waitFor();
    assert.equal(await act('wave-resume').count(), 0);
    assert.equal(await act('wave-cancel').count(), 1);
    const revision = by('#view .revision-detail');
    assert.match(await revision.locator('summary').innerText(), /12af12af12af…/);
    await revision.locator('summary').press('Enter');
    assert((await revision.locator('code').innerText()).includes(candidate));
    console.log(
      'ok  a legacy interrupted install offers reconciliation without replay, with the full commit on demand',
    );

    instance.runtime.unknown = true;
    instance.runtime.running = false;
    await go('overview');
    await by('#home-projects').filter({ hasText: 'Нет данных' }).waitFor();
    await by('#view .card')
      .filter({ hasText: 'Требует внимания' })
      .filter({ hasText: 'Нет данных' })
      .waitFor();
    assert.doesNotMatch(await by('#view').innerText(), /остановлен/i);
    assert.deepEqual(api.commands('lifecycle'), []);
    console.log('ok  both overview views distinguish unknown runtime from a confirmed stop');
    let serviceState = 'unknown';
    const service = {
      id: 'systemd:worker.service',
      name: 'worker.service',
      kind: 'systemd',
      running: false,
      description: 'worker',
      monitor: true,
      managed_by: null,
      manageable: true,
      restart: true,
      manage: true,
    };
    await intercept('nodes/local/services', (request) => {
      if (request.refresh) serviceState = 'dead';
      return {
        version: 4,
        control: true,
        items: [
          { ...service, state: serviceState },
          {
            ...service,
            id: 'systemd:adhoc.service',
            name: 'adhoc.service',
            manage: false,
            state: 'not-loaded',
          },
        ],
      };
    });
    await go('services');
    for (const name of ['adhoc', 'worker']) {
      await by('[data-action=service-menu][data-id="systemd:' + name + '.service"]').click();
      await by('dialog [data-action=recheck-service]').waitFor();
      assert.equal(
        await by('dialog [data-action=service-power],dialog [data-action=restart-service]').count(),
        0,
      );
      if (name === 'adhoc') await close();
    }
    await act('recheck-service').click();
    await by('dialog[open]').waitFor({ state: 'hidden' });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    await by('[data-action=service-menu][data-id="systemd:worker.service"]').click();
    await by('dialog [data-action=service-power]').filter({ hasText: 'Запустить' }).waitFor();
    assert.deepEqual(api.commands('service-control'), []);
    assert.deepEqual(api.commands('service-restart'), []);
    await close();
    const changes = [];
    await intercept('nodes/local/source-access', (body) => {
      if (body.action === 'list')
        return [
          {
            kind: 'git',
            id: 'repo',
            label: 'Private docs',
            target: 'ssh://git@git.example.test/team/docs',
            project: 'site',
          },
        ];
      if (body.action === 'revoke') changes.push(body.id);
      return true;
    });
    await go('settings');
    await act('source-profiles').click();
    await act('revoke-profile').click();
    await by('dialog').filter({ hasText: 'Удалить подключение из Arivo' }).waitFor();
    assert.match(await by('dialog').innerText(), /panel-fixture/);
    assert.match(await by('dialog').innerText(), /Deploy keys/);
    assert.match(await by('dialog').innerText(), /Проект · site/);
    await close();
    assert.deepEqual(changes, []);
    const outages = [];
    await intercept('auth/logout', (data) => {
      outages.push(data);
      return true;
    });
    await act('account').click();
    await by('dialog [data-action=sign-out][data-id=all]').click();
    await by('dialog').filter({ hasText: 'все участники' }).waitFor();
    await close();
    assert.deepEqual(outages, []);
    await by('#view [data-action=sign-out][data-id=all]').click();
    assert.match(await by('dialog').innerText(), /Код перехода/);
    await act('confirm').click();
    await by('[data-form=handoff]').waitFor();
    assert.deepEqual(outages, [{ all: true }]);
    console.log(
      'ok  service status is rechecked and Git removal and global logout disclose their scope',
    );
    await intercept('auth/handoff', () => ({
      owner: 'member',
      member: 'viewer',
      token: 'v'.repeat(43),
    }));
    await intercept('panel/my-access', () => ({
      role: 'operator',
      groups: [],
      nodes: [node],
      policy: {
        targets: [{ node: 'local', project: 'outline' }],
        operations: ['node.projects', 'node.lifecycle'],
        rules: [],
        mode: 'allow',
      },
    }));
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('[name=member-node]').waitFor();
    assert.equal(await by('#side [data-rail][data-id=nodes]').count(), 0);
    for (const [running, unknown, recovery, message, actions] of [
      [false, true, '', 'Нет данных', 0],
      [null, false, '', 'Нет данных', 0],
      [true, false, 'publication', 'Нужна сверка состояния', 0],
      [false, false, '', 'Остановлен', 1],
      [true, false, '', 'Запущен', 2],
    ]) {
      Object.assign(instance.runtime, { running, unknown, recovery });
      await page.evaluate(() => window.dispatchEvent(new Event('refresh')));
      await by('#view[aria-busy]').waitFor({ state: 'detached' });
      await by('#view').getByText(message, { exact: true }).waitFor();
      assert.equal(await act('client-open').count(), 0);
      assert.equal(await by('[data-action=member-lifecycle]').count(), actions);
    }
    assert.deepEqual(api.commands('lifecycle'), []);
    await act('account').click();
    await by('dialog [data-action=sign-out][data-id=all]').click();
    await by('dialog').filter({ hasText: 'сеансы аккаунта' }).waitFor();
    assert.doesNotMatch(await by('dialog').innerText(), /все участники/);
    await close();
    assert.deepEqual(outages, [{ all: true }]);
    api.check();
    await hits();
    console.log(
      'ok  a scoped operator sees consistent runtime and no lifecycle choice without confirmation',
    );
  } finally {
    await page.close();
  }
};
