// Deliberately delayed client commands. The server and all keys are synthetic.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseInDialog = require('./dialog_language.cjs');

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
      privileges: { enabled: ['apps', 'services'] },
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
      session: { owner: 'qa', language: 'ru' },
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
    await require('./access_refresh_controls.cjs')(page, browser, node);
    await intercept('auth/language', (data) => data);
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
      await by('dialog [role=status]')
        .filter({ hasText: 'Не закрывайте диалог до ответа' })
        .filter({ hasText: 'только один раз' })
        .waitFor();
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

    {
      let accepted = 0,
        answered = false;
      const request = {
        ...invitation,
        id: 'reboot-review',
        operation_id: 'reboot-review',
        operation: 'node.server-reboot',
        title: 'Перезагрузить сервер',
        summary: {},
      };
      const receipt = {
        ...request,
        state: 'done',
        can_decide: false,
        result: { state: 'pending', audit_failed: true },
      };
      await intercept('panel/inbox', () => ({
        unread: 1,
        decisions: answered ? 0 : 1,
        items: [answered ? receipt : request],
      }));
      await intercept('panel/decision', (data) => {
        assert.deepEqual(data, { id: request.operation_id, approve: true });
        accepted++;
        answered = true;
        return receipt;
      });
      const outcomes = [
        [
          'server-reboot',
          receipt.result,
          'Запрос принят',
          /Запрос перезагрузки принят.+запись журнала/,
        ],
        [
          'package-install',
          { applied: true, audit_failed: true },
          'Выполнено',
          /Пакеты установлены.+запись журнала/,
        ],
        [
          'package-upgrade',
          { scheduled: true, status_failed: true },
          'Запланировано',
          /Окно обслуживания сохранено.+состояние операции/,
        ],
        ['package-cancel', { cancelled: true }, 'Выполнено', /Окно обслуживания отменено/],
        ['package-refresh', {}, 'Проверьте результат', /Нет подтверждения результата/],
        [
          'package-upgrade',
          { applied: true, scheduled: true },
          'Проверьте результат',
          /Нет подтверждения результата/,
        ],
      ];
      for (const [action, result, label, text] of outcomes) {
        answered = false;
        request.title = receipt.title = action;
        request.operation_id = receipt.operation_id = 'review-' + accepted;
        request.operation = receipt.operation = 'node.' + action;
        receipt.result = result;
        await act('inbox').click();
        await act('review-op').click();
        await act('decide-yes').click();
        await by('dialog p').filter({ hasText: text }).waitFor();
        assert.equal(await act('decide-yes').count(), 0);
        await close();
        await act('inbox').click();
        await by('.notice-item').filter({ hasText: text }).waitFor();
        assert.equal(await by('.notice-meta small').innerText(), label);
        await close();
      }
      assert.equal(accepted, outcomes.length);
      answered = false;
      let release;
      const held = new Promise((resolve) => (release = resolve));
      const url = root + 'panel/decision';
      await page.route(
        url,
        async (route) => {
          await held;
          await route.fulfill({
            json: { ...receipt, result: { applied: true, audit_failed: true } },
          });
        },
        { times: 1 },
      );
      await act('inbox').click();
      await act('review-op').click();
      const button = await act('decide-yes').elementHandle();
      await Promise.all([page.waitForRequest(url), button.click()]);
      await close();
      await page.evaluate(() => window.dispatchEvent(new Event('session-ended')));
      const previousNotice = await by('#toast').textContent();
      release();
      await page.waitForFunction((b) => !b.hasAttribute('data-pending'), button);
      assert.equal(await by('#toast').textContent(), previousNotice);
      assert.equal(await by('dialog[open]').count(), 0);
      assert.equal(await by('html').getAttribute('lang'), 'en');
      // Resume the authenticated fixture after the simulated session end.
      await hits(true);
      await page.reload();
      await by('html[lang=ru] #side [data-action=account]').waitFor();
      console.log('ok  reboot approval and inbox retain the acknowledgement and audit warning');
    }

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
          title: 'Configure request logging',
          title_key: 'server.op.node.access_log_save',
          resource: 'audit-target',
          summary_display: {
            'Проекты через прокси': {
              labels: {
                name: { key: 'server.review_field.projects', args: {} },
                value: { key: 'server.review_value.all_projects', args: {} },
              },
            },
            'Домены через прокси': {
              labels: { name: { key: 'server.review_field.domains_proxy', args: {} } },
            },
          },
          summary: {
            'Проекты через прокси': 'Все проекты',
            'Домены через прокси': allDomains,
            Alias: 'audit-target',
          },
        },
      ],
    }));
    const previousSize = page.viewportSize();
    await page.setViewportSize({ width: 360, height: 800 });
    await act('inbox').click();
    await act('review-op').click();
    await by('dialog dd').filter({ hasText: 'Все проекты' }).waitFor();
    assert.equal(
      await by('dialog dt')
        .filter({ hasText: /^Объект$/ })
        .count(),
      1,
    );
    await by('dialog summary').filter({ hasText: 'Показать список · 128' }).press('Enter');
    const expanded = by('dialog details[open]');
    assert.match(await expanded.innerText(), /app127\.example\.test/);
    const decision = by('dialog [data-action=decide-yes]');
    for (const [tag, title] of [
      ['de', 'Erfassung von Anfragen einrichten'],
      ['en', 'Configure request logging'],
      ['ru', 'Настроить сбор обращений'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('dialog').innerText()).includes(title));
      const text = await by('dialog').innerText();
      assert(text.includes({ de: 'Alle Projekte', en: 'All projects', ru: 'Все проекты' }[tag]));
      assert(
        text.includes(
          { de: 'Domains über den Proxy', en: 'Proxied domains', ru: 'Домены через прокси' }[tag],
        ),
      );
      assert(text.includes('audit-target'));
      assert.equal(await decision.getAttribute('data-id'), 'history');
      assert.match(await expanded.innerText(), /app127\.example\.test/);
    }
    assert(await by('dialog[open]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
    await close();
    await page.setViewportSize(previousSize);
    console.log('ok  proxy log approval shows the full list and unrestricted projects on mobile');

    // A group approval belongs to the reviewed servers, not to the hub.
    {
      const source = 'West (7ad9beb7-dd7d-476b-a56a-0f7213871eb1)';
      const destination = 'East (5eaab6fe-b50c-4cfa-bcf7-4226d3db3dbf)';
      const details = {
        Инстанс: 'worker:prod',
        'Исходный сервер': source,
        'Источник при проверке': 'Работает',
        'Серверы назначения': destination,
      };
      let task;
      const approved = [];
      await intercept('panel/inbox', () => ({
        unread: 0,
        decisions: task ? 1 : 0,
        items: task ? [task] : [],
      }));
      await intercept('panel/decision', (data) => {
        assert.deepEqual(data, { id: task.operation_id, approve: true });
        approved.push(data.id);
        task = null;
        return { state: 'done' };
      });
      for (const [action, label, title, summary] of [
        [
          'start',
          'Разрешить параллельный запуск',
          'Начать размещение',
          {
            ['1 · ' + destination + ' · Образ']: 'demo:stable',
            ...details,
            Сценарий: 'Перенос без остановки источника',
            Последствия: 'Исходный инстанс продолжит работать.',
            'Parallel execution': 'Two instances may process the same job.',
          },
        ],
        [
          'stop',
          'Остановить источник',
          'Остановить исходный инстанс',
          {
            ...details,
            Сценарий: 'Остановка источника после переноса',
            Последствия: 'После проверки назначения остановится только исходный инстанс.',
            'Релиз назначения': 'a'.repeat(32),
          },
        ],
      ]) {
        task = {
          ...invitation,
          id: action,
          operation_id: action,
          operation: 'panel.placement-' + action,
          review_context: {
            kind: 'placement',
            instance: 'worker:prod',
            parallel_required: action === 'start',
          },
          title,
          summary,
          summary_display:
            action === 'start'
              ? {
                  ['1 · ' + destination + ' · Образ']: {
                    parts: {
                      name: [
                        {
                          key: 'server.value.literal',
                          args: { value: '1 · ' + destination + ' · ' },
                        },
                        { key: 'server.launch.image', args: {} },
                      ],
                    },
                  },
                }
              : {},
        };
        await act('inbox').click();
        await by('.notice-item').filter({ hasText: 'worker:prod' }).waitFor();
        await act('review-op').press('Enter');
        await by('dialog dd').filter({ hasText: 'worker:prod' }).waitFor();
        const dialog = by('dialog[open]');
        const text = await dialog.innerText();
        assert(text.includes(source) && text.includes(destination) && text.includes('Работает'));
        assert.equal(
          await dialog
            .locator('dt')
            .filter({ hasText: /^Сервер$/ })
            .count(),
          0,
        );
        assert.equal(await act('decide-yes').innerText(), label);
        if (action === 'start') {
          assert.match(await dialog.locator('strong.warn').innerText(), /дважды/);
          assert.match(text, /продолжит работать/);
          assert(text.indexOf(source) < text.indexOf('demo:stable'));
        } else {
          assert.match(text, /остановится только исходный/);
          assert.match(text, /прежнему адресу/);
          assert.doesNotMatch(text, /дважды/);
        }
        await page.setViewportSize({ width: 320, height: 680 });
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        const submit = await act('decide-yes').elementHandle();
        const previous = approved.slice();
        for (const [tag, start, stop] of [
          ['de', 'Parallelstart erlauben', 'Quelle stoppen'],
          ['en', 'Allow parallel launch', 'Stop source'],
          ['ru', 'Разрешить параллельный запуск', 'Остановить источник'],
        ]) {
          await chooseInDialog(page, tag);
          const latest = await dialog.innerText();
          assert(
            latest.includes(source) &&
              latest.includes(destination) &&
              latest.includes('worker:prod'),
          );
          if (action === 'start') {
            assert(
              latest.includes('1 · ' + destination + ' · ' + (tag === 'ru' ? 'Образ' : 'Image')),
            );
            assert(latest.includes('demo:stable'));
          }
          assert.equal(await submit.getAttribute('data-id'), task.operation_id);
          assert.equal(await submit.getAttribute('aria-label'), action === 'start' ? start : stop);
          assert.equal(await dialog.locator('strong.warn').count(), action === 'start' ? 1 : 0);
          assert.deepEqual(approved, previous);
          assert(
            await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
            'approval overflow ' + tag,
          );
        }
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await page.setViewportSize({ width: 360, height: 800 });
        assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
        await act('decide-yes').press('Enter');
        await by('#inbox').waitFor();
        await close();
        await page.setViewportSize(previousSize);
      }
      assert.deepEqual(approved, ['start', 'stop']);
      console.log(
        'ok  delegated placement shows parallel work and the exact source before stopping',
      );
    }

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
          const warning = await by('dialog').innerText();
          assert.match(warning, /обращений к панели и приложениям/);
          assert.match(warning, /Фильтры не ограничивают удаление/);
          assert.match(warning, /События безопасности сохранятся/);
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

    {
      const endpoint = 'nodes/local/access-log';
      const device = {
        kind: 'Browser',
        platform: 'Windows',
        device: 'Computer',
        version: '131.0.0.0',
      };
      const header =
        'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
      const base = {
        ts: now,
        origin: 'panel',
        method: 'GET',
        path: '/…',
        asset: 'app.js',
        client: '192.0.2.×',
        peer: '192.0.2.×',
        peer_port: 51907,
        host: 'mesh.example.test',
        port: 443,
        user_agent: 'Chrome',
        agent_details: device,
        labels: { kind: 'server.request.browser', device: 'server.request.computer' },
        instance: '@panel',
        status: 200,
        protocol: 'HTTP/2',
        duration_ms: 3,
      };
      const items = [
        base,
        {
          ...base,
          status: 403,
          stage: 'Arivo panel',
          reason: 'The API origin or required Arivo header failed validation',
          labels: {
            ...base.labels,
            stage: 'server.request.panel',
            reason: 'server.request.origin',
          },
        },
        { ...base, asset: 'requests.js', duration_ms: 57, peer_port: 52000 },
        { ...base, origin: 'caddy', asset: '', instance: 'notes:prod' },
        { ...base, client: '192.0.3.×' },
        {
          ...base,
          labels: undefined,
          agent_details: undefined,
          user_agent: 'TelegramBot',
          asset: '',
        },
        // A path matching an old category caption is still a separate request.
        { ...base, asset: '', path: 'Файлы интерфейса Arivo' },
      ];
      let settings = {
        enabled: true,
        panel: true,
        proxy: false,
        identify: false,
        user_agent: true,
        network: false,
        full_ip: false,
        days: 7,
        mib: 100,
        projects: [],
        domains: [],
      };
      const saves = [];
      const reads = [];
      await intercept(endpoint + '-settings', () => ({
        settings,
        revision: 'latest',
        supports_user_agent_raw: true,
        warning: 'Original warning',
        warning_keys: ['server.request.legacy', 'server.request.replaced'],
      }));
      await intercept(endpoint + '-save', (data) => {
        saves.push(data);
        settings = data.settings;
        return { enabled: settings.enabled };
      });
      await intercept(endpoint, (query) => {
        reads.push(query);
        return {
          items: items.map((e, i) =>
            query.include_user_agent_raw && i === 2 ? { ...e, user_agent_raw: header } : e,
          ),
        };
      });
      await go('requests/domain/mesh.example.test');
      const group = by('.request-group summary');
      await group.waitFor();
      assert.equal(reads.at(-1).include_user_agent_raw, undefined);
      assert.equal(await by('.request-group').count(), 1);
      assert.equal(await by('[data-action=request-detail]').count(), items.length);
      assert.equal(await by('#request-entries button.component-entry').count(), 5);
      assert.match(await group.innerText(), /Похожих · 2/);
      assert.match(await group.innerText(), /Файлы интерфейса/);
      assert.match(await by('#request-entries').innerText(), /разных клиентов/);
      await act('request-settings').click();
      const rawToggle = by('dialog [name=user_agent_raw]');
      await rawToggle.waitFor();
      assert(!(await rawToggle.isChecked()));
      await rawToggle.check();
      // The old group may still be visible while the saved policy reloads.
      await Promise.all([
        page.waitForResponse(root + endpoint),
        by('[data-form=request-settings] [type=submit]').click(),
      ]);
      await page.waitForFunction(() => !document.querySelector('dialog[open]'));
      await group.waitFor();
      assert.equal(saves.length, 1);
      assert.equal(saves[0].settings.user_agent_raw, true);
      assert.equal(reads.at(-1).include_user_agent_raw, true);
      const oldSize = page.viewportSize();
      for (const size of [{ width: 360, height: 800 }, oldSize]) {
        await page.setViewportSize(size);
        await group.press('Enter');
        const events = by('.request-group[open] [data-action=request-detail]');
        await events.first().waitFor();
        assert.equal(await events.count(), 2);
        assert.match(await events.nth(1).innerText(), /requests\.js/);
        assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
        await events.nth(1).click();
        const modal = by('dialog[open]');
        await modal.waitFor();
        const text = await modal.innerText();
        for (const proof of [
          '57 мс',
          '/requests.js',
          '52000',
          'Chrome 131.0.0.0',
          'Windows',
          'Компьютер',
        ])
          assert(text.includes(proof));
        assert(!text.includes(header));
        await by('dialog .request-agent summary').press('Enter');
        assert.equal(await by('dialog .request-agent code').textContent(), header);
        if (size.width === 360) {
          const n = reads.length;
          for (const [tag, txt] of [
            ['de', 'User-Agent-Header'],
            ['en', 'User-Agent header'],
            ['ru', 'Заголовок User-Agent'],
          ]) {
            await chooseInDialog(page, tag);
            const body = await modal.innerText();
            for (const t of ['57', '/requests.js', '52000', txt]) assert(body.includes(t), t);
            assert(body.includes(tag === 'ru' ? 'Компьютер' : 'Computer'));
            assert.equal(await by('dialog .request-agent code').textContent(), header);
            assert.equal(await events.nth(1).getAttribute('data-id'), '2');
            assert.equal(reads.length, n);
            assert.equal(saves.length, 1);
          }
        }
        assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
        await close();
        await group.press('Enter');
      }
      await by('[data-action=request-detail][data-id="1"]').click();
      const checks = reads.length;
      for (const [tag, reason] of [
        ['de', 'API-Herkunft'],
        ['en', 'API origin'],
        ['ru', 'источника API'],
      ]) {
        await chooseInDialog(page, tag);
        const box = by('dialog .grant-review').first();
        assert((await box.innerText()).includes(reason));
        const warning = await by('[data-request-warning]').innerText();
        for (const term of {
          de: ['Veraltetes', 'ersetzt'],
          en: ['Outdated', 'replaced'],
          ru: ['Устарел', 'заменён'],
        }[tag]) {
          assert(warning.includes(term));
        }
        assert((await by('dialog').innerText()).includes('192.0.2.×'));
        assert.equal(reads.length, checks);
        assert.equal(saves.length, 1);
      }
      await close();
      await by('[data-action=request-detail][data-id="5"]').click();
      assert.match(await by('dialog').innerText(), /TelegramBot/);
      assert.equal(await by('dialog .request-agent').count(), 0);
      await close();
      await act('request-settings').click();
      await rawToggle.uncheck();
      const clear = by('dialog [name=clear_agent_headers]');
      assert(await clear.evaluate((el) => el.required));
      assert(await by('dialog [data-clear-note]').isHidden());
      await by('[data-form=request-settings] [type=submit]').click();
      assert.equal(saves.length, 1);
      const full = by('dialog [name=clear_history]');
      const agent = by('dialog [name=user_agent]');
      const apply = by('dialog [data-form=request-settings] [type=submit]');
      await page.setViewportSize({ width: 320, height: 680 });
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      for (const [tag, title, danger] of [
        ['de', 'Speichern und Zeichenfolgen löschen', 'Speichern und Verlauf löschen'],
        ['en', 'Save and delete strings', 'Save and clear history'],
        ['ru', 'Сохранить и удалить строки', 'Сохранить и очистить историю'],
      ]) {
        await chooseInDialog(page, tag);
        assert.equal(await apply.innerText(), title);
        assert(await clear.evaluate((el) => el.required && !el.checked));
        const box = await clear.boundingBox();
        assert(box.width >= 20 && box.height >= 20, 'User-Agent consent checkbox ' + tag);
        assert(await full.isDisabled());
        await clear.check();
        await agent.uncheck();
        assert(await clear.isDisabled());
        assert(!(await clear.isChecked()));
        assert(await full.evaluate((el) => el.required && !el.checked));
        const historyBox = await full.boundingBox();
        assert(
          historyBox.width >= 20 && historyBox.height >= 20,
          'history consent checkbox ' + tag,
        );
        assert.equal(await apply.innerText(), danger);
        assert.equal(saves.length, 1);
        assert(
          await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
          'data retention width ' + tag,
        );
        await full.check();
        await agent.check();
        assert(await full.isDisabled());
        assert(!(await full.isChecked()));
        assert(!(await clear.isChecked()));
        assert.equal(await apply.innerText(), title);
        assert.equal(saves.length, 1);
      }
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await page.setViewportSize(oldSize);
      await clear.check();
      await by('[data-form=request-settings] [type=submit]').click();
      await by('#modal[open]').waitFor({ state: 'hidden' });
      assert.equal(saves[1].clear_agent_headers, true);
      assert.equal(saves[1].clear_history, false);
      console.log(
        'ok  grouped request entries, owner-only header opt-in and selective removal on phone and desktop',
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
      language: 'ru',
      token: 'v'.repeat(43),
    }));
    let accessReads = 0;
    let policy = {
      targets: [{ node: 'local', project: 'outline' }],
      operations: ['node.projects', 'node.lifecycle'],
      rules: [],
      mode: 'allow',
    };
    await intercept('panel/my-access', () => {
      accessReads++;
      return { role: 'operator', groups: [], nodes: [node], policy };
    });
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
    let unknownActions = 0;
    await intercept('nodes/local/lifecycle', (body) => {
      assert.equal(body.id, instance.id);
      assert.equal(body.action, 'restart');
      unknownActions++;
      return { state: 'unknown', operation_id: 'lost-reply' };
    });
    await act('member-lifecycle').click();
    for (const [tag, title] of [
      ['de', 'Instanz neu starten?'],
      ['en', 'Restart the instance?'],
      ['ru', 'Перезапустить инстанс?'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await by('dialog h2').innerText(), title);
      assert((await by('dialog').innerText()).includes(instance.id));
      assert.equal(unknownActions, 0);
    }
    await act('confirm').click();
    await by('#toast').filter({ hasText: 'Результат не подтверждён' }).waitFor();
    assert.doesNotMatch(await by('#toast').innerText(), /Операция выполнена/);
    assert.equal(unknownActions, 1);
    console.log('ok  member controls require verification after an unconfirmed action');
    policy = {
      ...policy,
      targets: [{ node: 'local' }],
      operations: ['node.projects', 'node.overview', 'node.client-list'],
    };
    node.snapshot.privileges.enabled = ['apps'];
    await intercept('auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'member', member: 'viewer', language: 'ru' },
      server_tools: true,
      access_version: 6,
    }));
    await hits(true);
    await page.reload();
    const retry = by('[data-client-block] [data-action=retry]');
    await retry.waitFor();
    assert.match(await by('[data-client-block]').innerText(), /отключено/);
    const previousReads = accessReads;
    node.snapshot.privileges.enabled.push('clients');
    await retry.click();
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    assert.equal(accessReads, previousReads + 1);
    await act('client-open').waitFor();
    assert.equal(await act('member-lifecycle').count(), 0);
    console.log('ok  operator explicitly reloads local permissions without refreshing the tab');
    let enabled = false;
    const callsBefore = statuses.length;
    await intercept('panel/my-access', () => ({
      role: 'operator',
      groups: [],
      policy: {
        ...policy,
        targets: [{ node: 'local', project: 'outline', instance: 'prod' }],
        operations: ['node.projects', 'node.client-list'],
      },
      nodes: [{ id: 'local', local: true, online: true, control: true, clients_enabled: enabled }],
    }));
    await hits(true);
    await page.reload();
    await retry.waitFor();
    assert.match(await by('[data-client-block]').innerText(), /отключено/);
    assert.equal(await act('client-open').count(), 0);
    assert.equal(statuses.length, callsBefore);
    enabled = true;
    await retry.click();
    await Promise.all([
      page.waitForResponse(root + 'nodes/local/client-list'),
      act('client-open').click(),
    ]);
    await by('#client-directory').waitFor();
    assert.equal(statuses.length, callsBefore + 1);
    await close();
    console.log('ok  instance-only operator sees local client availability without server metrics');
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
