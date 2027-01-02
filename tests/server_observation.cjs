// Read-only entry points, discovery, retained samples and the reboot forecast.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function observation(browser) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 840 },
    locale: 'ru-RU',
    hasTouch: true,
    timezoneId: 'Europe/Moscow',
  });
  page.setDefaultTimeout(7500);
  const api = await fixture(page),
    coverage = await startCoverage(page, 'server-observation');
  const by = (selector) => page.locator(selector);
  const act = (action, id) =>
    by(
      '[data-action="' + action + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible',
    ).first();
  const go = (hash) => page.goto(origin + '/#' + hash);
  const size = (width, height) => page.setViewportSize({ width, height });
  const fits = async () =>
    assert(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
      page.url(),
    );
  const now = Math.floor(Date.now() / 1000),
    ts = Math.floor(now / 60) * 60 - 600;
  const source = { available: true, complete: true, at: now };
  const sources = { systemd: source, docker: source };
  const discovery = {
    groups: 1,
    containers: 7,
    standalone: 2,
    systemd: 5,
    sources,
    ports: [{ host: 8080, protocol: 'tcp', name: 'frontend' }],
  };
  const snapshot = {
    host: { name: 'demo', total: 1024 ** 3, capacity: 8 * 1024 ** 3, os: 'Linux', cores: 4 },
    ts: now,
    load: [1, 1, 1],
    ram: 1024 ** 2,
    disk: 4180,
    uptime: 3800,
    cpu: 0,
    interval: 10,
    logical_cpus: 4,
    overhead: 0,
    services: { 'docker:only-today': { cpu: 99 } },
    privileges: { enabled: ['ssh', 'connections', 'services', 'reboot', 'packages'] },
    discovery,
  };
  const nodes = [
    { id: 'local', local: true, online: true, control: true, snapshot, version: '0.1.0' },
    {
      id: 'edge',
      name: 'Edge',
      online: true,
      control: true,
      snapshot: {
        ...snapshot,
        discovery: { ...discovery, sources: { systemd: source, docker: { available: false } } },
      },
    },
    {
      id: 'watch',
      name: 'Observer',
      online: true,
      control: false,
      snapshot: {
        ...snapshot,
        discovery: {
          ...discovery,
          sources: { systemd: source, docker: { ...source, complete: false } },
        },
      },
    },
    { id: 'offline', name: 'Old server', last_seen: now - 120, online: false, control: false },
  ];
  const picks = [],
    writes = [];
  const base = origin + '/api/v1/',
    local = 'nodes/local/';
  const reply = (url, fn) =>
    page.route(base + url, async (r) => {
      const body = r.request().postDataJSON() || {};
      const value = await fn(body);
      if (value === null) return r.fulfill({ status: 404, json: { error: 'Older agent' } });
      return r.fulfill({ json: value });
    });
  const system = { kernel: '6.8', hostname: 'demo', checked: now, boot: 'boot-token', last: null };
  let used = 0,
    newer = false,
    older = false,
    hold;
  await reply('auth/status', () => ({
    registered: true,
    password: true,
    handoff: true,
    session: { owner: 'qa' },
    server_tools: true,
    access_version: 6,
  }));
  await reply('auth/language', ({ language }) => ({ language }));
  await reply('panel/nodes', () => nodes);
  await reply('panel/inbox', () => ({ items: [], unread: 0, decisions: 0 }));
  await reply(local + 'overview', () => snapshot);
  await page.route(/\/nodes\/\w+\/stream$/, (r) =>
    r.fulfill({ contentType: 'text/event-stream', body: ': keepalive\n\n' }),
  );
  await reply(local + 'usage', () => ({
    version: 'test',
    sampled: now,
    interval: 60,
    logical_cpus: 4,
    overhead: used,
    cpu: used,
    db: 12,
    fd: 3,
    rss: 12000,
    peak: 13800,
    subscribers: 1,
    broker: true,
  }));
  await reply('nodes/watch/usage', () => ({ version: 'older', sampled: now, cpu: null }));
  await reply(local + 'ssh-users', () => ({ users: [], sessions: [] }));
  await reply(local + 'history', ({ range }) =>
    range === 3600
      ? [
          { ts: ts + 20, step: 10, cpu: 12.5 },
          { ts: ts + 30, step: 10, cpu: 0 },
          { ts: ts + 210, step: 10, cpu: 0 },
        ]
      : [
          { ts, step: 60, cpu: 1.4 },
          { ts: ts + 180, step: 60, cpu: 0 },
        ],
  );
  const timelineRequests = [];
  await reply(local + 'timeline', (data) => {
    timelineRequests.push(data);
    return {
      from: data.from,
      to: data.to,
      items: [{ ts, kind: 'service', message: 'sample-at-chart-point' }],
    };
  });
  await reply(local + 'cpu-interval', async (data) => {
    picks.push(data);
    if (hold) await hold;
    if (older) return null;
    return {
      items: data.ts > ts + 60 ? [] : [{ id: 'docker:worker', host: 0.83 }],
      cpu: newer ? 99 : undefined,
      seconds: data.step,
      cores: 4,
      partial: true,
      recorded: 1,
      samples: 1,
    };
  });
  await reply(local + 'package-list', () => ({
    manager: 'apt',
    available: true,
    choices: [],
    updates: [],
    system,
  }));
  await reply(local + 'system-boot', () => system);
  await reply(local + 'unit-info', () => null);
  const oldContainer = 'a'.repeat(64);
  await reply(local + 'services', ({ boot }) => {
    if (!boot)
      return {
        control: true,
        sources,
        items: [
          {
            id: 'systemd:off.service',
            kind: 'systemd',
            running: true,
            name: 'off.service',
            state: 'running',
            autostart: 'disabled',
          },
          {
            id: 'docker:worker',
            kind: 'docker',
            running: true,
            name: 'worker',
            state: 'running',
            docker: { id: 'b'.repeat(64) },
          },
        ],
      };
    assert.equal(boot, true);
    return older
      ? { items: [{ name: 'unscoped' }] }
      : {
          items: [
            {
              id: 'systemd:arivo.service',
              name: 'arivo.service',
              verdict: 'enabled',
              current: 'active',
              mechanism: 'systemd · enabled',
            },
            {
              id: 'systemd:off.service',
              name: 'off.service',
              verdict: 'manual',
              current: 'active',
              mechanism: 'systemd · disabled',
            },
            {
              id: 'systemd:test.service',
              name: 'test.service',
              verdict: 'unknown',
              current: 'inactive',
              mechanism: 'systemd · static',
            },
            {
              id: 'docker:worker',
              container: oldContainer,
              name: 'worker',
              verdict: 'conditional',
              current: 'running',
              mechanism: 'Docker · on-failure',
            },
          ],
          sources,
        };
  });
  page.on('request', (req) => {
    const path = new URL(req.url()).pathname;
    if (
      /\/(server-reboot|start-release|invite|[a-z-]+-apply|git-key|connection-save|service-control|service-restart)$/.test(
        path,
      )
    )
      writes.push(path);
  });
  try {
    await go('overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    const trigger = by('.quick-actions summary');
    const shortcuts = by('.shortcut-groups');
    await by('#metric-grid').waitFor();
    assert.equal(await by('.quick-actions').count(), 1);
    assert.equal(await by('#view .quick-actions, #view [data-action=linux-open]').count(), 0);
    assert.equal(await shortcuts.isVisible(), false);
    const modes = by('.overview-toolbar [data-action=mode]');
    assert.equal(await modes.count(), 3);
    assert(
      await modes.evaluateAll((buttons) =>
        buttons.every((button) => {
          const range = document.createRange();
          range.selectNodeContents(button.lastChild);
          return range.getClientRects().length === 1;
        }),
      ),
      'view labels stay on one line on desktop',
    );
    await captureScreen(page, 'overview-clean');
    await trigger.press('Enter');
    await shortcuts.waitFor();
    const noClipping = () =>
      shortcuts.locator('button').evaluateAll(
        (bs) =>
          bs.length >= 10 &&
          bs.every((b) => {
            b.scrollIntoView({ block: 'nearest' });
            const r = b.getBoundingClientRect();
            return (
              r.left >= 0 &&
              r.y >= 0 &&
              r.right <= innerWidth &&
              r.bottom <= innerHeight &&
              b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
            );
          }),
      );
    assert(await noClipping());
    await captureScreen(page, 'overview-shortcuts');
    const locate = (name) => shortcuts.getByRole('button', { name, exact: true });
    await locate('Обновить Arivo').press('Enter');
    await by('#arivo-release-heading:focus').waitFor();
    assert.match(await by('#arivo-release-heading').innerText(), /Панель и агенты/);
    await act('about').click();
    await by('dialog [data-action=arivo-versions]').click();
    await by('#arivo-release-heading:focus').waitFor();
    await go('overview');
    await size(360, 780);
    await trigger.tap();
    await shortcuts.waitFor();
    await by('#metric-grid').waitFor();
    assert(await noClipping());
    await captureScreen(page, 'overview-shortcuts-touch');
    await fits();
    await size(320, 680);
    assert(await noClipping());
    for (const [width, height] of [
      [320, 680],
      [680, 320],
    ]) {
      await size(width, height);
      assert(
        await shortcuts.evaluate((list) => {
          document.documentElement.style.fontSize = '32px';
          window.scrollTo(0, 0);
          list.scrollTop = list.scrollHeight;
          const last = list.querySelector('[data-action=arivo-versions]');
          const r = last.getBoundingClientRect();
          return (
            r.bottom <= innerHeight &&
            r.left >= 0 &&
            r.right <= innerWidth &&
            last.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
          );
        }),
        'last action is reachable by scrolling only the open menu at 200% text',
      );
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await size(320, 680);
    await page.keyboard.press('Escape');
    const sections = by('.overview-toolbar nav[data-tabs=overview]');
    const layout = () =>
      sections.evaluate((el) => [
        getComputedStyle(el).flexWrap,
        ...[...el.querySelectorAll('button')].map((btn) => getComputedStyle(btn).flexBasis),
      ]);
    const initialLayout = await layout();
    assert.equal(initialLayout[0], 'wrap');
    assert.notEqual(initialLayout[1], 'auto');
    await sections.evaluate((el) => el.setAttribute('aria-label', 'Serverübersicht'));
    assert.deepEqual(await layout(), initialLayout);
    await fits();
    await size(360, 780);
    await trigger.tap();
    await locate('SSH-ключ пользователя Linux').tap();
    await by('#ssh-page [data-action=ssh-access-start]:focus').waitFor();
    await go('overview');
    await trigger.tap();
    await locate('Ключ репозитория Git').tap();
    await by('[data-form=create-git-key] [name=url]:focus').waitFor();
    await page.keyboard.press('Escape');
    assert(await trigger.evaluate((el) => document.activeElement === el));
    await size(780, 360);
    await fits();
    await trigger.tap();
    await locate('Обновить Arivo').tap();
    await by('#arivo-release-heading:focus').waitFor();
    await fits();
    await size(1366, 840);
    await go('monitor');
    await Promise.all([
      page.waitForResponse(
        (r) => r.url() === base + local + 'history' && r.request().postDataJSON().range === 3600,
      ),
      act('range', '3600').click(),
    ]);
    await by('[data-action=range][data-id="3600"][aria-pressed=true]').first().waitFor();
    const plot = by('#detail svg[data-detail=cpu]'),
      box = by('#cpu-window');
    await plot.hover({ position: { x: 1, y: 5 } });
    await plot.press('Home');
    assert.equal(picks.length, 0);
    await plot.press('Enter');
    await box.getByText('docker:worker', { exact: true }).waitFor();
    assert.deepEqual(picks.at(-1), { ts: ts + 20, step: 10, sample: true });
    assert.match(await box.innerText(), /Europe\/Moscow[\s\S]*10 с · 12,5\s*% сервера/);
    assert.doesNotMatch(await box.innerText(), /only-today/);
    const geometry = () =>
      plot.evaluate((svg) =>
        [...svg.querySelectorAll('path,rect')].map((el) => [
          el.getAttribute('d'),
          el.getAttribute('x'),
          el.getAttribute('width'),
        ]),
      );
    const paths = await geometry();
    assert.ok(paths.some(([, x]) => x !== null));
    const timeLabel = by('#detail [data-cursor]');
    const selectedTime = await timeLabel.innerText();
    const plotNode = await plot.elementHandle();
    for (const [language, label, unit] of [
      ['de', 'Prozessor', 'GiB'],
      ['en', 'CPU', 'GiB'],
      ['ru', 'Процессор', 'ГиБ'],
    ]) {
      await act('account-language').click();
      await act('choose-language', language).press('Enter');
      await by(
        'html[lang=' + language + '] dialog [aria-pressed=true][data-id=' + language + ']',
      ).waitFor();
      await page.keyboard.press('Escape');
      await by('dialog[open]').waitFor({ state: 'hidden' });
      assert.equal(await plot.getAttribute('aria-label'), label);
      const cpuText = {
        de: 'Mittelwert über 10 s',
        en: 'Average over 10 s',
        ru: 'Среднее за 10 с',
      };
      assert.ok((await box.innerText()).includes(cpuText[language]));
      assert.ok((await box.innerText()).includes('docker:worker'));
      assert.ok(!(await box.innerText()).includes('L-WEB-01'));
      assert.equal(await by('.server-switch').getAttribute('data-connection-state'), 'online');
      assert.equal(await by('.nodeSelect').inputValue(), 'local');
      assert.equal(
        await by('.nodeSelect option[value=offline]').getAttribute('data-connection'),
        language === 'ru' ? 'Нет связи' : 'Offline',
      );
      assert.ok(await plotNode.evaluate((node) => node.isConnected));
      assert.ok((await by('#metric-grid [data-id=ram] .metricValue').innerText()).includes(unit));
      assert.deepEqual(await geometry(), paths);
      if (language === 'de') {
        await size(320, 680);
        for (const scale of [1, 2]) {
          const failures = await page.evaluate((z) => {
            document.documentElement.style.fontSize = 16 * z + 'px';
            const over = [
              ...document.querySelectorAll(
                '#metric-grid .metric,#metric-grid .metricTitle,#cpu-detail,#cpu-detail .btn,#cpu-window,#host-details,.history-axis,.seg:has([data-action=range])',
              ),
            ]
              .filter((el) => el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1)
              .map((el) => el.id || el.className);
            if (document.documentElement.scrollWidth > innerWidth + 1) over.push('page');
            return over;
          }, scale);
          assert.deepEqual(
            failures,
            [],
            'German monitoring at ' + scale * 100 + '% · ' + failures.join(', '),
          );
        }
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await size(1366, 840);
      }

      assert.equal(picks.length, 1);
      assert.equal(
        await by('[data-action=range][data-id="3600"]').first().getAttribute('aria-pressed'),
        'true',
      );
      const shown = new Intl.DateTimeFormat(language, {
        timeZone: 'Europe/Moscow',
        day: '2-digit',
        month: 'short',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      }).format((ts + 20) * 1000);
      assert.equal((await timeLabel.innerText()).replace(/\s/g, ' '), shown.replace(/\s/g, ' '));
    }
    assert.equal(await timeLabel.innerText(), selectedTime);
    await plotNode.dispose();
    console.log(
      'ok  a language change preserves the selected CPU point, range, geometry and interval request',
    );
    await act('range', '21600').click();
    await box.getByText(/с учётом длительности/).waitFor();
    await box.getByText(/Неполная выборка/).waitFor();
    assert.deepEqual(picks.at(-1), { ts, step: 60, sample: false });
    assert.match(await box.innerText(), /60 с · 1,4\s*% сервера/);
    await plot.press('Home');
    await plot.press('ArrowRight');
    await plot.press('Enter');
    await box.getByText(/Нет измерений/).waitFor();
    assert.equal(picks.length, 2);
    assert.doesNotMatch(await box.innerText(), /worker|only-today/);
    await plot.press('ArrowRight');
    await plot.press('Enter');
    await box.getByText(/Нет сопоставимой/).waitFor();
    newer = true;
    await plot.press('Home');
    await plot.press('Enter');
    await box.getByText(/Измерение обновилось/).waitFor();
    assert.doesNotMatch(await box.innerText(), /worker|only-today/);
    newer = false;
    await size(360, 780);
    await plot.tap({ position: { x: 2, y: 12 } });
    await box.getByText('docker:worker', { exact: true }).waitFor();
    await box.scrollIntoViewIfNeeded();
    await captureScreen(page, 'cpu-window-touch');
    await size(780, 360);
    await fits();
    assert.match(await box.innerText(), /1,4\s*% сервера/);
    await act('chart-events').tap();
    await page.waitForURL('**/#events/host/' + ts);
    await by('#timeline-list').filter({ hasText: 'sample-at-chart-point' }).waitFor();
    assert.equal(timelineRequests.length, 1);
    assert.equal(timelineRequests[0].target, '');
    assert.equal(timelineRequests[0].from, ts - 900);
    assert.ok(timelineRequests[0].to >= ts && timelineRequests[0].to <= ts + 900);
    await go('usage');
    const cost = by('#overhead');
    await cost.getByText(/доля одного ядра/).waitFor();
    assert.match(await cost.innerText(), /Процесс панели · доля одного ядра\s+0\s*%/);
    assert.match(await cost.innerText(), /Исполнитель за тот же интервал\s+Нет данных/);
    for (const [seconds, expected] of [
      [
        2,
        new Intl.NumberFormat('ru', { style: 'percent', maximumFractionDigits: 3 }).format(2 / 240),
      ],
      [
        60,
        new Intl.NumberFormat('ru', { style: 'percent', maximumFractionDigits: 3 }).format(
          60 / 240,
        ),
      ],
    ]) {
      used = (seconds / 60) * 100;
      await act('retry').click();
      await cost.getByText(expected, { exact: true }).first().waitFor();
    }
    await cost.locator('summary').tap();
    assert.match(await cost.innerText(), /240 CPU·с/);
    await size(360, 780);
    await go('updates/system');
    await act('reboot-review').tap();
    await by('.boot-plan summary').tap();
    await by('.boot-rows')
      .getByText(/Нужно проверить/)
      .waitFor();
    assert.equal(await by('[data-startup=enabled]:visible').count(), 0);
    await by('dialog [name=boot_filter]').uncheck();
    await by('[data-startup=enabled]').waitFor();
    await fits();
    await captureScreen(page, 'startup-preview');
    await by('[data-startup=manual] [data-action=startup-service]').tap();
    await by('#service-management').waitFor();
    assert.match(page.url(), /workload\/systemd%3Aoff\.service$/);
    await page.goBack();
    await act('reboot-review').tap();
    await by('.boot-plan summary').tap();
    await by('[data-startup=conditional] [data-action=startup-service]').tap();
    await by('#view')
      .getByText(/Контейнер заменён/)
      .waitFor();
    assert(page.url().endsWith(oldContainer));
    assert.deepEqual(writes, []);
    await page.goBack();
    older = true;
    await act('reboot-review').tap();
    await by('dialog')
      .getByText(/Прогноз автозапуска недоступен/)
      .waitFor();
    await page.keyboard.press('Escape');
    await go('monitor');
    await box.getByText(/Нет сопоставимой/).waitFor();
    older = false;
    let release;
    hold = new Promise((resolve) => {
      release = resolve;
    });
    try {
      await Promise.all([
        page.waitForRequest(base + local + 'cpu-interval'),
        plot.tap({ position: { x: 2, y: 6 } }),
      ]);
      await go('nodes');
      await by('#fleet-count').waitFor();
      const fleet = by('#fleet-content');
      assert.match(await fleet.innerText(), /В сети|Обнаружено/);
      assert.match(await fleet.innerText(), /Последний обмен/);
      assert.match(await fleet.innerText(), /Docker недоступен/);
      assert.match(await fleet.innerText(), /неполные данные/);
      assert.match(await fleet.innerText(), /Наблюдение/);
      await size(320, 680);
      await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
      assert.ok(
        await by('.fleet-summary').evaluate((box) =>
          [box, ...box.querySelectorAll('.fleet-value')].every(
            (el) => el.scrollWidth <= el.clientWidth + 1,
          ),
        ),
      );
      await page.evaluate(() => (document.documentElement.style.fontSize = ''));
      await size(360, 780);
      await act('found-units', 'edge').waitFor();
      assert.equal(await by('[data-action=found-containers][data-id=edge]').count(), 0);
      await act('invite').tap();
      await page.keyboard.press('Escape');
      await act('invite').tap();
      await page.keyboard.press('Escape');
      assert.equal(api.commands('panel/invite').length, 0);
      assert.equal(api.commands('services').length, 0);
      await Promise.all([
        page.waitForRequest(base + 'nodes/watch/services'),
        act('found-containers', 'watch').tap(),
      ]);
      await page.waitForURL('**/#services/docker/standalone');
      await by('#docker-mode').waitFor();
      assert.equal(api.commands('services').length, 1);
      await fits();
    } finally {
      release();
    }
    await by('#service-query').fill('absent');
    await go('nodes');
    await act('found-all', 'watch').tap();
    await by('#docker-mode [data-id=flat][aria-pressed=true]').waitFor();
    assert.equal(await by('#service-query').inputValue(), '');
    await by('#service-query').fill('absent');
    await go('nodes');
    await act('found-compose', 'watch').tap();
    await by('#docker-mode [data-id=groups][aria-pressed=true]').waitFor();
    assert.equal(await by('#service-query').inputValue(), '');
    await go('usage');
    await cost.getByText('Процесс агента · доля одного ядра').waitFor();
    assert.doesNotMatch(await cost.innerText(), /Процесс панели|worker|25\s*% сервера/);
    await go('overview');
    await trigger.tap();
    assert(await locate('Ключ репозитория Git').isDisabled());
    assert(await locate('SSH-ключ пользователя Linux').isDisabled());
    assert.equal(await box.count(), 0);
    await go('monitor');
    await plot.press('End');
    await plot.press('Enter');
    await box.getByText(/Длительность замера неизвестна/).waitFor();
    assert.doesNotMatch(await box.innerText(), /Среднее за|worker/);
    assert.deepEqual(writes, []);
    api.check();
    await coverage();
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('server_observation');
