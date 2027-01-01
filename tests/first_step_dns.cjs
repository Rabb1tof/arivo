const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const { captureScreen } = require('./ui_runner.cjs');
const chooseInDialog = require('./dialog_language.cjs');

module.exports = async function start(browser) {
  const marker = 'one-time-fixture-must-not-return';
  const base = origin + '/api/v1/',
    node = 'nodes/local/';
  const release = 'c'.repeat(32);
  const main = 'app.example.test';
  const app = (name, template, options = {}) => ({
    id: name + ':prod',
    project: name,
    instance: 'prod',
    method: 'compose',
    version: 'release-a',
    repo: '',
    source: 'compose.yaml',
    service: 'web',
    directory: '',
    port: 8080,
    domains: [],
    paths: [],
    ports: [],
    variables: [],
    template,
    template_hash: 'd'.repeat(64),
    runtime: {
      release,
      lineage: release,
      targets: ['docker:' + name],
      running: true,
      changed: 1711000000,
    },
    ...options,
  });
  const projects = [
    app('site', 'gitea', { domains: [main, 'example.test'] }),
    app('bot', '', { method: 'systemd', port: 0, variables: ['BOT_TOKEN'] }),
    app('office', 'outline', {
      port: 0,
      ports: [
        { host: 18388, public: true, protocol: 'tcp', target: 18388 },
        { host: 18388, public: true, protocol: 'udp', target: 18388 },
        { host: 19091, protocol: 'tcp', target: 19091 },
      ],
    }),
    app('admin', 'adminer', { bind: 19080 }),
    app('store', 'postgres', { port: 0, ports: [{ host: 15432, protocol: 'tcp', target: 5432 }] }),
  ];
  let diagnoses = 0;
  let untrusted = false,
    proxy = false,
    ipv6 = true,
    missing = false,
    tls = false,
    http = 200;
  const calls = [],
    writes = [];
  const open = async (width, height) => {
    const page = await browser.newPage({
      viewport: { width, height },
      locale: 'ru-RU',
      hasTouch: true,
    });
    const api = await fixture(page);
    page.setDefaultTimeout(7500);
    const answer = (path, fn) =>
      page.route(base + path, (r) => r.fulfill({ json: fn(r.request().postDataJSON() || {}) }));
    await answer('auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'qa', language: 'ru' },
      server_tools: true,
      access_version: 7,
    }));
    await answer('auth/language', (data) => data);
    await answer('panel/inbox', () => ({ items: [], unread: 0, decisions: 0 }));
    await answer('panel/diagnose', () => {
      diagnoses++;
      return {
        probes: [
          {
            node: 'local',
            observer: 'edge',
            state: 'down',
            site: { kind: 'tcp', host: 'bot.example.test', port: 443, instance: 'bot:prod' },
            last: {
              at: 1770000000,
              ok: false,
              elapsed_ms: 12,
              detail: 'No TCP connection',
              labels: { detail: { key: 'server.ops.no_tcp', args: {} } },
            },
          },
        ],
        type: 'worker',
        checked: 1770000000,
        items: [
          {
            status: 'failed',
            area: 'Process',
            detail: 'Service or container stopped',
            next: 'Check the startup log and the reason for the stop.',
            labels: {
              area: { key: 'server.diagnosis.process', args: {} },
              detail: { key: 'server.diagnosis.stopped', args: {} },
              next: { key: 'server.diagnosis.inspect_log', args: {} },
            },
          },
          { area: 'DNS', status: 'unknown', detail: 'legacy · <example> {ip}', next: '' },
        ],
      };
    });
    await answer(node + 'package-requirements', () => ({ manager: 'apt', tools: [] }));
    await answer(node + 'projects', () => projects);
    await answer(node + 'domains', () =>
      projects[0].domains.map((host) => ({
        instance: 'site:prod',
        host,
        enabled: true,
        external: proxy,
        target: '127.0.0.1:8080',
      })),
    );
    await answer(node + 'backup-status', () => ({ installed: false, items: [] }));
    await answer(node + 'installed-recipe', ({ id }) => {
      const project = projects.find((p) => p.id === id);
      return {
        id: project.template,
        hash: 'd'.repeat(64),
        release,
        version: 'v2',
        name: project.template,
        data_volumes: ['catalog-data'],
        unrelated: marker,
      };
    });
    await answer(node + 'client-list', ({ id }) => ({
      id,
      provider: 'outline',
      entries: [],
      credential: marker,
    }));
    await answer(node + 'domain-dns', (data) => {
      assert.equal(data.release, release);
      assert.equal(data.id, 'site:prod');
      calls.push('dns');
      return {
        domain: data.domain,
        id: data.id,
        release,
        enabled: true,
        external: proxy,
        a: missing ? [] : ['192.0.2.10'],
        aaaa: ipv6 ? ['2001:db8::20'] : [],
        observed: 1770000000,
        resolver: 'Системный резолвер узла',
        expected: untrusted ? null : '192.0.2.10',
        status: missing ? 'unknown' : 'observed',
      };
    });
    await answer(node + 'domain-check', (data) => {
      assert.equal(data.release, release);
      calls.push('https');
      return { connected: '192.0.2.10', tls, http_status: tls ? http : 0 };
    });
    page.on('request', (req) => {
      if (
        /\/(retry-https|bind-domains|deploy|lifecycle|client-issue|template-apply|catalog-apply)$/.test(
          req.url(),
        )
      )
        writes.push(req.url().split('/').pop());
    });
    return { page, api };
  };
  async function login(p) {
    await p.goto(origin + '/#overview');
    await p.fill('[data-form=handoff] [name=code]', 'transition');
    await p.click('[data-form=handoff] [type=submit]');
    await p.locator('#metric-grid').waitFor();
  }
  const { page, api } = await open(360, 780);
  const coverage = await startCoverage(page, 'first-step-dns');
  const by = (s) => page.locator(s);
  const act = (a) => by('[data-action="' + a + '"]:visible').first();
  const go = (name) => page.goto(origin + '/#project/' + name + '%3Aprod');
  const close = () => page.keyboard.press('Escape');
  const dns = by('#dns-review');
  const copied = async (id, value) => {
    const count = calls.length;
    await dns.locator('[data-action=copy-dns][data-id=' + id + ']').tap();
    assert.equal(await by('html').getAttribute('data-copy-field'), value);
    assert.equal(calls.length, count);
    assert.deepEqual(writes, []);
  };
  try {
    await login(page);
    await go('site');
    await act('first-publication').waitFor();
    assert.equal(await by('.projectHeader .service-link').count(), 0);
    assert.match(await by('[data-first-step]').innerText(), /SQLite/);
    await by('[data-first-step] summary').tap();
    await by('[data-first-step]')
      .getByText(/catalog-data/)
      .waitFor();
    assert(!(await page.content()).includes(marker));
    await captureScreen(page, 'after-install');
    projects[0].runtime.release = 'e'.repeat(32);
    await act('first-publication').tap();
    await page
      .getByText(/Публикация изменилась/)
      .first()
      .waitFor();
    assert.deepEqual(calls, []);
    projects[0].runtime.release = release;
    await act('first-publication').tap();
    await dns.getByText(/другие A или AAAA/).waitFor();
    assert.match(await dns.innerText(), /2001:db8::20/);
    await copied('name', 'app');
    await copied('value', '192.0.2.10');
    assert.deepEqual(calls, ['dns']);
    assert(
      await dns.evaluate(
        (el) => el.closest('dialog').scrollWidth <= el.closest('dialog').clientWidth + 1,
      ),
    );
    await captureScreen(page, 'dns-answers');
    await page.setViewportSize({ width: 780, height: 360 });
    ipv6 = false;
    untrusted = true;
    await act('dns-refresh').tap();
    await dns.getByText(/Системный резолвер/).waitFor();
    assert.equal(await dns.locator('[name=dns_target]').inputValue(), '');
    assert(await dns.locator('[data-action=copy-dns][data-id=value]').isDisabled());
    untrusted = false;
    await act('dns-refresh').tap();
    await dns.getByText(/Запись совпадает/).waitFor();
    assert.match(await dns.innerText(), /TLS · не проверен/);
    await act('dns-https').tap();
    await page.waitForFunction(() =>
      document.querySelector('#dns-review').innerText.includes('Проверено'),
    );
    assert.equal(await dns.locator('a').count(), 0);
    tls = true;
    http = 502;
    await act('dns-https').tap();
    await dns.getByText(/HTTP · 502/).waitFor();
    assert.match(await dns.innerText(), /сертификат подтверждён/);
    assert.equal(await dns.locator('a').count(), 0);
    http = 200;
    await act('dns-https').tap();
    await dns.locator('a').waitFor();
    assert.equal(await dns.locator('a').getAttribute('href'), 'https://' + main + '/');
    await close();
    await page.setViewportSize({ width: 1366, height: 840 });
    await page.goto(origin + '/#domains');
    proxy = true;
    untrusted = true;
    const root = by('[data-host="example.test"] [data-action=verify-dns]');
    await root.press('Enter');
    await dns.getByText(/Прокси или CDN/).waitFor();
    await copied('name', '@');
    assert.equal(await dns.locator('[name=dns_target]').inputValue(), '');
    await dns.locator('[name=dns_target]').fill('192.0.2.99');
    await copied('value', '192.0.2.99');
    const before = calls.length;
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, msg, action] of [
      ['de', 'Proxy oder CDN', 'HTTPS prüfen'],
      ['en', 'proxy or CDN', 'Check HTTPS'],
      ['ru', 'Прокси или CDN', 'Проверить HTTPS'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await dns.innerText()).includes(msg));
      assert.equal(await dns.locator('[name=dns_target]').inputValue(), '192.0.2.99');
      assert(await dns.locator('[name=dns_proxy]').isChecked());
      assert.equal(await act('dns-https').innerText(), action);
      await copied('name', '@');
      await copied('value', '192.0.2.99');
      assert.equal(calls.length, before);
      assert(
        await by('dialog').evaluate((el) => el.clientWidth + 1 >= el.scrollWidth),
        'DNS dialog width ' + tag,
      );
      await act('dns-https').scrollIntoViewIfNeeded();
      await captureScreen(page, 'dns-verify-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1366, height: 840 });
    await close();
    await root.click();
    assert.equal(await dns.locator('[name=dns_target]').inputValue(), '192.0.2.99');
    await dns.getByText(/Системный резолвер/).waitFor();
    missing = true;
    await act('dns-refresh').click();
    await dns.getByText(/Нет полного ответа/).waitFor();
    assert.equal(await dns.locator('[name=dns_target]').inputValue(), '192.0.2.99');
    assert.equal(await dns.locator('a').count(), 0);
    await close();
    projects[3].template_hash = 'e'.repeat(64);
    await go('admin');
    await act('first-local').waitFor();
    assert(!(await by('[data-first-step]').textContent()).includes('catalog-data'));
    await act('first-local').click();
    const beforeLocal = calls.length;
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, caption] of [
      ['de', 'Lokale Adresse kopieren'],
      ['en', 'Copy local address'],
      ['ru', 'Скопировать локальный адрес'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await act('copy-local-login').innerText(), caption);
      assert.equal(await by('dialog [name=first_address]').inputValue(), 'http://127.0.0.1:19080');
      assert.equal(
        await by('dialog code').innerText(),
        'ssh -N -L 127.0.0.1:19080:127.0.0.1:19080 user@server',
      );
      assert(
        await page.evaluate(() =>
          [
            document.documentElement,
            document.querySelector('[data-first-step]'),
            document.querySelector('dialog[open]'),
          ].every((e) => e.scrollWidth <= e.clientWidth + 1),
        ),
      );
      assert.equal(calls.length, beforeLocal);
      assert.deepEqual(writes, []);
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1366, height: 840 });
    await act('copy-local-login').click();
    assert.equal(await by('html').getAttribute('data-copy-field'), 'http://127.0.0.1:19080');
    assert.equal(await by('dialog a').count(), 0);
    await close();
    await go('bot');
    await by('[data-first-step] [data-action=diagnose]').press('Enter');
    await by('dialog')
      .getByText(/Фоновая служба/)
      .waitFor();
    for (const [tag, message, instruction, probe] of [
      ['de', 'Prozess · Dienst oder Container gestoppt', 'Startprotokoll', 'Keine TCP-Verbindung'],
      ['en', 'Process · Service or container stopped', 'startup log', 'No TCP connection'],
      [
        'ru',
        'Процесс · Служба или контейнер остановлены',
        'журнал запуска',
        'Нет подключения по TCP',
      ],
    ]) {
      await chooseInDialog(page, tag);
      const content = await by('dialog').innerText();
      assert(content.includes(message) && content.includes(instruction));
      assert(content.includes('legacy · <example> {ip}'));
      assert(content.includes(probe) && content.includes('bot.example.test:443'));
      assert.equal(await by('dialog example').count(), 0);
      assert.equal(diagnoses, 1);
    }
    await close();
    await go('store');
    await act('first-export').click();
    assert.match(await by('[data-first-step]').innerText(), /базу app/);
    assert.equal(await by('[data-access=postgres] [name=secret]:focus').inputValue(), '');
    await go('office');
    await by('[data-first-step] [data-action=client-open]').click();
    await by('#client-entries').waitFor();
    assert(!(await page.content()).includes(marker));
    await close();
    projects[2].runtime.publication_pending = true;
    const fresh = await open(1280, 900);
    try {
      await login(fresh.page);
      await fresh.page.goto(origin + '/#project/office%3Aprod');
      await fresh.page.locator('[data-first-step] [data-action=reload-project]').waitFor();
      assert.equal(
        await fresh.page.locator('[data-first-step] [data-action=client-open]').count(),
        0,
      );
      assert(!(await fresh.page.content()).includes(marker));
      fresh.api.check();
    } finally {
      await fresh.page.close();
    }
    assert.deepEqual(writes, []);
    api.check();
    await coverage();
    console.log(
      'ok  first use, fresh browser, root and subdomain, split A and AAAA, DNS failure and separate TLS',
    );
  } finally {
    await page.close();
  }
};
if (require.main === module) require('./ui_runner.cjs').main('first_step_dns');
