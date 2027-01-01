// Isolated browser contracts for failures and confirmation flows. Static files
// and ready catalogs come from this checkout. Intercept every request before DNS, including the mock API.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const origin = 'https://panel.arivo.test';
const root = path.join(__dirname, '..', 'web');
const languages = path.join(__dirname, '..', 'i18n');
const registry = JSON.parse(fs.readFileSync(path.join(languages, 'registry.json'), 'utf8'));
const languageAssets = new Map([
  ['i18n/registry.json', 'registry.json'],
  ['i18n/' + registry.version + '/contracts.json', 'contracts.json'],
]);
for (const { tag, surfaces } of registry.locales) {
  for (const name of new Set(surfaces.flatMap((s) => registry.surfaces[s]))) {
    const file = 'locales/' + tag + '/' + name + '.json';
    languageAssets.set('i18n/' + registry.version + '/' + file, file);
  }
}
const assets = new Set(
  fs
    .readdirSync(root)
    .concat(['vendor/xterm/terminal.js', 'vendor/xterm/terminal.css'])
    .concat(fs.readdirSync(path.join(root, 'landscapes')).map((n) => 'landscapes/' + n)),
);
const ts = Math.floor(Date.now() / 1000);
const host = {
  name: 'panel-fixture',
  total: 1024 ** 3,
  capacity: 8 * 1024 ** 3,
  os: 'Linux',
  cores: 1,
  interface: 'eth0',
};
const snapshot = {
  ts,
  host,
  services: {},
  free: 4 * 1024 ** 3,
  ram: 128 * 1024 ** 2,
  disk: 4 * 1024 ** 3,
  uptime: 4100,
  cpu: 8,
  load: [1, 1, 1],
};
const nodes = [
  {
    id: 'local',
    local: true,
    control: true,
    updates: true,
    online: true,
    version: '0.1.0',
    update_available: true,
    snapshot,
  },
  {
    id: 'edge',
    name: 'Edge',
    control: true,
    updates: true,
    online: true,
    version: '0.1.0',
    update_available: true,
    snapshot: { ...snapshot, host: { ...host, name: 'edge-fixture' } },
  },
  {
    id: 'watch',
    name: 'Observer',
    control: false,
    updates: false,
    online: true,
    version: '0.1.0',
    update_available: true,
    snapshot,
  },
];
const app = {
  id: 'site:prod',
  project: 'site',
  instance: 'prod',
  method: 'compose',
  version: 'release-a',
  branch: 'main',
  source: 'compose.yaml',
  service: 'web',
  paths: [
    { prefix: '/api', service: 'api', port: 5000 },
    { prefix: '/api/v2', service: 'next', port: 8000 },
  ],
  repo: 'https://example.test/team/site.git',
  directory: '',
  port: 8080,
  domains: ['app.example.test', 'keep.example.test'],
  variables: ['SECRET_NAME'],
  runtime: {
    targets: ['docker:front', 'docker:jobs'],
    primary: 'docker:front',
    endpoint: '127.0.0.1:8080',
    running: true,
    changed: ts,
  },
};
const projects = [
  app,
  { ...app, id: 'site:dev', instance: 'dev', domains: [], branch: 'dev', version: 'release-b' },
];
const external = {
  instance: 'site:prod',
  host: 'app.example.test',
  target: '127.0.0.1:8080',
  enabled: true,
  external: true,
  paths: { '/api': '172.18.0.2:5000', '/api/v2': '172.18.0.3:8000' },
};
const service = {
  name: 'weather',
  kind: 'docker',
  id: 'docker:weather',
  docker: { id: 'b'.repeat(64), health: 'none', ports: [] },
  running: true,
  monitor: true,
  restart: true,
  state: 'running',
};
const release = {
  current: '0.1.0',
  available: '0.2.0',
  notes: {
    version: '0.2.0',
    changes: [
      'Выбор способа установки',
      'Обновление выбранных контейнеров',
      'Проверка портов <img src=broken>',
    ],
  },
  history: [{ version: '0.1.0', changes: ['Первая версия панели'] }],
  configured: true,
  checked: ts,
  rollback: true,
};
const clean = {
  mode: 'off',
  weekday: 0,
  hour: 3,
  minute: 0,
  days: [7, 7, 7, 7],
  selected: [true, false, false, false],
};
const preview = {
  count: 1,
  bytes: 1024,
  confirmed: 'preview-hash',
  items: [
    { kind: 0, name: 'previous.log.gz', bytes: 1024, age: 10 },
    { kind: 2, name: 'skip.tmp', bytes: 512, age: 19 },
  ],
};

async function fixture(page) {
  const calls = [],
    errors = [];
  let panelNames = [],
    redirectPanel = false;
  let versionHeader = '0.2.0',
    directIP = true,
    externalProxy = false,
    firewallPlan = null;
  const file = ({ target, lines }) => {
    assert.ok([500, 2000, 10000].includes(lines));
    return {
      gzip: require('node:zlib')
        .gzipSync('fixture · ' + target + ' · ' + lines + '\n')
        .toString('base64'),
      truncated: false,
    };
  };
  let pending = 'panel.arivo.test',
    daily = true,
    rollout = '',
    sent = false,
    logAttempts = 0;
  // Do not touch the user's clipboard. Verify the copied invitation locally.
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        writeText: async (value) => {
          if (
            document.querySelector('#modal [data-action=copy-api-example]') &&
            value === location.origin + '/api/v1/mcp\nAuthorization: Bearer <API_KEY>'
          ) {
            document.documentElement.dataset.apiExample = 'ok';
            return;
          }
          if (
            document.querySelector('#dns-review,#modal [name=first_address],[data-compose-screen]')
          ) {
            document.documentElement.dataset.copyField = value;
            return;
          }
          if (
            value === document.querySelector('#agent-install-command')?.textContent &&
            value.endsWith('sudo arivo join --control --updates') &&
            !value.includes('test-invitation')
          ) {
            document.documentElement.dataset.commandCopy = 'ok';
            return;
          }
          if (value !== 'test-invitation') throw Error('Wrong invitation');
          document.documentElement.dataset.copy = 'ok';
        },
      },
    });
  });
  const jobs = [];
  let offline = false,
    addressPending;
  const externalApp = {
    ...service,
    name: 'mailer',
    id: 'docker:mailer',
    docker: { id: 'e'.repeat(64), health: 'none', ports: [] },
    stack: 'letters',
    restart: false,
    manage: false,
  };
  const delayAddress = () =>
    new Promise((resolve) => {
      addressPending = (data) => {
        const job = {
          operation: 'bind-domains',
          id: data.request_id,
          target: data.id,
          method: 'compose',
          state: 'running',
          started: Math.floor(Date.now() / 1000),
        };
        jobs.push(job);
        return new Promise((finish) =>
          resolve(() => {
            const item = projects.find((p) => p.id === data.id);
            Object.assign(item, { publish: data.publish, server_ip: '192.168.10.13' });
            job.state = 'done';
            job.message = 'Сохранён порт ' + data.publish;
            finish();
          }),
        );
      };
    });
  let lan;
  let chartRecovery;
  let longDomain;
  const chartGap = (fail) => {
    chartRecovery = { before: Math.floor(Date.now() / 1000) - 55, fail };
  };
  let previewBlocked;
  function holdPreview() {
    let resume;
    previewBlocked = new Promise((resolve) => {
      resume = resolve;
    });
    return resume;
  }
  const commands = (name) => calls.filter((c) => c.name === name).map((c) => c.body);
  let discord = { enabled: true, has_secret: true, charts: false };
  let bot = {
    enabled: true,
    address: '12345',
    has_secret: true,
    delete_commands: true,
    charts: false,
  };
  const catalog = { names: ['example.test'], zones: ['example.test'] };
  let lastPlacement;
  let polls = 0;
  let newBuild = false;
  const responses = {
    'panel/placement-review': ({ mode, config, source, targets, instance }) => {
      lastPlacement = {
        id: 'run-' + commands('panel/placement-review').length,
        created: ts,
        state: 'review',
        mode,
        source,
        instance: instance || config.project + ':' + config.instance,
        method: config?.method || 'compose',
        targets: targets.map((node) => ({
          node,
          name: node === 'local' ? 'panel-fixture' : 'Edge',
          request_id: node + '-job-' + calls.length,
          state: 'ready',
          changes: node === 'edge' && config?.method === 'compose' ? 1 : 0,
        })),
        variables: config ? Object.keys(config.env).length : 1,
        domains: config?.domains ?? ['app.example.test'],
        health: config?.health ?? '/ready',
        publish: 0,
      };
      return lastPlacement;
    },
    'panel/placement-start': ({ id }) => {
      assert.equal(id, lastPlacement.id);
      polls = 0;
      lastPlacement.state = 'running';
      for (const row of lastPlacement.targets) row.state = 'running';
      return lastPlacement;
    },
    'panel/placements': ({ id, review_stop }) => {
      if (!id) return lastPlacement ? [lastPlacement] : [];
      assert.equal(id, lastPlacement.id);
      if (lastPlacement.state === 'running' && polls++ > 0) {
        const fail = lastPlacement.mode === 'deploy';
        lastPlacement.state = fail ? 'partial' : 'done';
        for (const row of lastPlacement.targets) {
          row.state = fail && row.node === 'edge' ? 'failed' : 'done';
          row.message = row.state === 'failed' ? 'Порт занят на Edge' : 'Запуск проверен';
        }
      }
      return review_stop ? { ...lastPlacement, stop_check: { external: [] } } : lastPlacement;
    },
    'panel/placement-stop': ({ id, confirm_stop }) => {
      assert.equal(id, lastPlacement.id);
      assert.equal(confirm_stop, true);
      assert.equal(lastPlacement.state, 'done');
      lastPlacement.state = 'stopped';
      return lastPlacement;
    },
    deploy: ({ config }, node) => {
      assert.equal(node, 'edge');
      assert.equal(config.source, 'weather:one');
      return { id: config.project + ':' + config.instance, version: '1.0' };
    },
    'panel/removal-pending': () => ({ items: [] }),
    'panel/domain-catalog': ({ action, names = [], zones }) => {
      if (action === 'add') {
        catalog.names = [...new Set([...catalog.names, ...names])];
        if (zones) catalog.zones = [...new Set([...catalog.zones, ...names])];
      } else if (action === 'forget')
        catalog.names = catalog.names.filter((n) => !names.includes(n));
      else if (action === 'default')
        catalog.zones = [names[0], ...catalog.zones.filter((n) => !names.includes(n))];
      else if (action === 'unzone') catalog.zones = catalog.zones.filter((n) => !names.includes(n));
      return catalog;
    },
    'log-export': file,
    'service-log-export': file,
    'route-firewall': ({ target, confirmation }) => {
      if (!firewallPlan) return { state: 'inactive' };
      assert.equal(target, firewallPlan.target);
      if (confirmation) assert.equal(confirmation, 'approved-plan');
      return {
        state: 'active',
        key: 'approved-plan',
        ip: '192.0.2.2',
        ports: firewallPlan.ports,
        manual: [],
        applied: !!confirmation,
      };
    },
    'auth/account': () => ({ password: true, totp: false, keys: [], pair: false, passkey: false }),
    'auth/status': () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'qa', language: 'ru' },
    }),
    'auth/handoff': () => ({ owner: 'qa', language: 'ru', token: 's'.repeat(43) }),
    'panel/nodes': () =>
      nodes.map((n) => ({
        ...n,
        ...(newBuild ? { version: '0.2.0' } : {}),
        snapshot: { ...n.snapshot, ts: Math.floor(Date.now() / 1000) },
      })),
    'panel/settings': () => ({ zone: 'example.test' }),
    'retry-https': () => ({ ready: false }),
    'panel/access-check': () => ({ addresses: ['192.0.2.2'], connected: '192.0.2.2', panel: true }),
    'panel/access': () => ({
      ip_origin: lan || externalProxy ? undefined : 'https://192.0.2.2:8731',
      ip_enabled: !lan && !externalProxy && directIP,
      tls: !lan,
      direct: lan ? undefined : 'https://192.0.2.2:8731',
      mode: lan ? 'private' : 'domain',
      local_port: 8731,
      managed: true,
      domains: lan ? [] : panelNames,
      domain: lan ? '' : panelNames[0],
      redirect_aliases: redirectPanel,
      pending,
      lan,
    }),
    'panel/access-ip': ({ enabled }) => ({ ip_enabled: (directIP = enabled) }),
    'panel/access-stage': ({ domain }) => ({
      external: !firewallPlan,
      code: 'test-code',
      domain: (pending = domain),
      port: 8731,
    }),
    'panel/access-domain': ({ action, domain, enabled }) => {
      if (action === 'primary')
        panelNames = [domain, ...panelNames.filter((name) => name !== domain)];
      if (action === 'remove') panelNames = panelNames.filter((name) => name !== domain);
      if (action === 'redirect') redirectPanel = enabled;
      return {};
    },
    'panel/access-confirm': () => {
      panelNames = [pending, 'other.arivo.test'];
      pending = '';
      return {};
    },
    'panel/access-mode': () => {
      pending = '';
      return {};
    },
    'panel/invite': ({ address, local }) => ({
      code: 'test-invitation',
      local,
      port: Number(address.split(':').at(-1)),
      expires: ts + 600,
      fingerprint: 'fixture',
      installer: { version: '0.17.0-rc.1', source: 'official', published: true, prerelease: true },
    }),
    ports: ({ agent_port }) => ({ port: agent_port, access: 'blocked' }),
    'panel/fleet-status': () => ({
      listening: true,
      port: 8732,
      local_only: false,
      online: 2,
      servers: 2,
      invitations: 1,
      revision: 'initial',
    }),
    'panel/revoke': () => true,
    'panel/channel-set': ({ channel, config }) => {
      if (channel === 'discord')
        discord = { ...discord, charts: config.charts, chart_hours: config.chart_hours };
      if (channel === 'telegram')
        bot = {
          ...bot,
          delete_commands: config.delete_commands,
          charts: config.charts,
          chart_hours: config.chart_hours,
        };
      return true;
    },
    'panel/channels': () => ({
      channels: { telegram: bot, discord, webhook: { enabled: true, has_secret: true } },
      rules: { traffic_gb: 5 },
    }),
    'panel/test-channel': () => true,
    'panel/deliveries': () => [
      {
        id: 41,
        channel: 'webhook',
        state: sent ? 'sent' : 'failed',
        message: 'Обновление · edge\n\nСервис  site:prod\nСостояние  Доставлено',
        ts,
        tries: sent ? 1 : 3,
      },
    ],
    'panel/retry-delivery': () => {
      sent = true;
      return true;
    },
    'panel/update-checks': ({ enabled }) => (daily = enabled),
    'panel/release': () => {
      if (rollout === 'historic')
        return {
          nodes: nodes.map((n) => ({ ...n, version: '0.2.0', update_available: false })),
          release: { ...release, current: '0.2.0', available: '0.2.0' },
          checks: daily,
          plan: {
            version: '0.1.6',
            steps: [{ id: 'local', name: 'Arivo', state: 'done', message: 'Служба в сети' }],
          },
        };
      const plan = rollout
        ? {
            id: 'managed-queue',
            generation: 3,
            track: 'installed',
            version: '0.2.0',
            steps: [
              { name: 'Arivo', state: rollout, id: 'local' },
              { name: 'Edge', id: 'edge', state: rollout === 'done' ? 'done' : 'waiting' },
            ],
          }
        : null;
      if (rollout === 'applying') rollout = 'reverted';
      return {
        nodes,
        release: plan?.steps.every((s) => s.state === 'done')
          ? { ...release, current: plan.version }
          : release,
        checks: daily,
        plan,
      };
    },
    'panel/check-release': () => ({ release }),
    'panel/start-release': () => {
      rollout = 'applying';
      return {};
    },
    'panel/retry-release': () => {
      rollout = 'done';
      return {};
    },
    'panel/rollback-panel': () => true,
    storage: () => ({ minutes: 1 }),
    overview: (_, node) => {
      const current = nodes.find((n) => n.id === node).snapshot;
      return {
        ...current,
        ts: chartRecovery ? chartRecovery.before : Math.floor(Date.now() / 1000),
      };
    },
    projects: (_, node) => {
      if (!newBuild)
        return longDomain ? [{ ...app, domains: [longDomain] }, projects[1]] : projects;
      const project = node === 'edge' ? 'weather' : 'weather-batch';
      return [
        ...projects,
        {
          ...app,
          id: project + ':prod',
          project,
          method: 'docker',
          repo: '',
          source: project === 'weather' ? 'weather:one' : 'weather:both',
        },
      ];
    },
    'project-version': () => ({
      kind: 'git',
      current: 'a'.repeat(40),
      latest: 'f'.repeat(40),
      available: true,
      branch: 'dev',
      check: 'git-stamp',
    }),
    'git-rule': () => ({
      rule: { mode: 'existing', watch: ['dev'], max: 0, pattern: '', branches: [] },
    }),
    'deployment-tasks': (_, node) => (node === 'local' ? jobs : []),
    security: () => ({
      sources: true,
      items: [
        {
          ts,
          kind: 'ssh',
          outcome: 'denied',
          method: 'SSH · пароль',
          reason: 'Имя пользователя не найдено',
          ip: '2001:db8::8',
          port: 54123,
          login: 'alice',
          message: 'Failed password for invalid user alice from 2001:db8::8 port 54123 ssh2',
        },
        {
          ts,
          kind: 'firewall',
          outcome: 'blocked',
          ip: '192.0.2.90',
          port: 443,
          reason: 'Пакет отклонён',
          message: '[UFW BLOCK] IN=eth0 SRC=192.0.2.90 DPT=443',
        },
        { ts, kind: 'security', message: 'Вход владельца · старое событие' },
      ],
    }),
    'security-summary': () => ({ accepted: 2, denied: 1 }),
    proxy: () => ({ engine: 'caddy', running: true, sites: [], routes: [], conflicts: [] }),
    usage: () => ({ broker: true }),
    history: () => [{ ts: ts - 60, step: 60, cpu: 6, ram: 512, rd: 100, wr: 125 }],
    events: () => [],
    services: () => ({
      control: true,
      docker_guard: true,
      items: [
        service,
        externalApp,
        ...['front', 'jobs'].map((name) => ({
          ...service,
          name,
          id: 'docker:' + name,
          docker: { id: (name === 'front' ? 'c' : 'd').repeat(64), health: 'none', ports: [] },
          managed_by: 'site:prod',
          restart: false,
        })),
      ],
      version: 0,
      warning: '',
    }),
    'panel/probe-list': () => ({ items: [] }),
    'service-config': ({ id, manage }) => {
      if (id === externalApp.id) externalApp.manage = manage;
      return { ok: true };
    },
    'service-control': ({ action, project }) => {
      if (action === 'check') {
        const items = [
          {
            name: 'mailer',
            image: 'mailer:latest',
            current: 'sha256:' + '1'.repeat(64),
            latest: 'sha256:' + '2'.repeat(64),
            source: 'registry',
            available: true,
          },
        ];
        if (project)
          items.push({
            name: 'worker',
            image: 'worker:latest',
            current: '3'.repeat(64),
            latest: '3'.repeat(64),
            available: false,
            source: 'registry',
          });
        return {
          items,
          kind: 'images',
          available: true,
          check: project ? 'all-checked' : 'one-checked',
        };
      }
      if (action === 'update') return { updated: 1 };
      externalApp.running = action !== 'stop';
      externalApp.state = externalApp.running ? 'running' : 'exited';
      return { ok: true };
    },
    'service-restart': () => true,
    domains: () => [external],
    'bind-domains': (data) => ({ ...data, runtime: { running: true } }),
    'port-status': ({ port }) =>
      port === 18080
        ? { available: false, message: 'Порт 18080 занят', suggestion: 8080 }
        : { available: true, port },
    'domain-check': () => ({ addresses: ['192.0.2.1'], http_status: 204, tls: true }),
    'source-access': (body) => {
      if (body.action === 'save')
        return {
          id: (body.scope === 'once' ? 'once-' : '') + body.id,
          label: body.target,
          kind: body.kind,
          target: body.target,
          temporary: body.scope === 'once',
          public_key: body.generate ? 'ssh-ed25519 sample-public-key' : '',
        };
      if (body.action === 'list')
        return [
          {
            kind: 'git',
            id: 'profile-1',
            provider: 'gitea',
            label: 'Team',
            base: 'https://forge.example/git/',
            target: 'https://forge.example/git/',
          },
        ];
      if (body.action === 'repositories')
        return {
          repositories: [
            { name: 'team/app', repo: 'https://forge.example/git/team/app.git', branch: 'stable' },
          ],
        };
      if (body.action === 'refs')
        return { items: [{ kind: 'tag', value: 'v1.0', sha: '1'.repeat(40) }] };
      if (body.action === 'image')
        return {
          digest: 'sha256:' + '1'.repeat(64),
          architecture: 'amd64',
          platform_verified: true,
        };
      return { ok: true };
    },
    detect: () => ({ files: ['compose.yaml', 'Dockerfile', 'package.json', 'go.mod'] }),
    'source-files': ({ directory }) => ({
      entries: directory ? [{ name: 'compose.yaml', file: true }] : [{ name: 'shop', file: false }],
      truncated: false,
    }),
    preview: ({ config }) => ({
      ...(config.repo ? { revision: '3'.repeat(40) } : {}),
      hash: 'file-fingerprint',
      service: 'web',
      port: 8080,
      changes: [{ service: 'web', isolated_name: true }],
      bind: config.bind,
    }),
    'cleanup-policy': () => ({ policy: clean, events: [] }),
    'cleanup-preview': () => preview,
    'cleanup-run': () => ({ count: 1 }),
    traffic: ({ iface }) => ({
      interfaces: ['eth0', 'eth1'],
      iface: iface || 'eth0',
      since: ts - 60,
      month_rx: 123,
      month_tx: 45,
      points: [],
      speed: 0,
      by_app: { 'docker:weather': { rx: 123, tx: 45 } },
    }),
  };
  page.on('pageerror', (err) => errors.push(err.message));
  await page.route('**/*', async (route) => {
    const req = route.request(),
      url = new URL(req.url());
    if (url.origin !== origin) {
      errors.push('Unexpected off-site request');
      return route.abort();
    }
    if (url.pathname === '/healthz')
      return route.fulfill({
        status: 200,
        headers: { 'X-Arivo-Version': versionHeader },
        body: '',
      });
    if (!url.pathname.startsWith('/api/v1/')) {
      const file = url.pathname.slice(1) || 'index.html';
      if (languageAssets.has(file)) {
        return route.fulfill({
          contentType: 'application/json; charset=utf-8',
          path: path.join(languages, languageAssets.get(file)),
        });
      }
      if (!assets.has(file)) {
        errors.push('Missing fixture asset ' + file);
        return route.abort();
      }
      if (file === 'index.html')
        return route.fulfill({
          contentType: 'text/html',
          body: fs
            .readFileSync(path.join(root, file), 'utf8')
            .replace('__ARIVO_RELEASE__', versionHeader),
        });
      return route.fulfill({ path: path.join(root, file) });
    }
    const parts = url.pathname.slice(8).split('/');
    const node = parts[0] === 'nodes' ? parts[1] : '';
    const name = node ? parts[2] : parts.join('/');
    const body = req.postDataJSON() || {};
    calls.push({ name, node, body });
    if (name === 'domain-check' && body.domain === external.host && commands(name).length === 1)
      return route.fulfill({ status: 400, json: { error: 'Внешний прокси недоступен' } });
    if (name === 'panel/access-check' && commands(name).length === 2)
      return route.fulfill({
        status: 400,
        json: {
          code: 'https_pending',
          error: 'DNS → 192.0.2.2. HTTPS is temporarily unavailable.',
        },
      });
    if (name === 'security-summary' && node === 'edge')
      return route.fulfill({ status: 404, json: { error: 'Older agent' } });
    if (name === 'bind-domains' && addressPending) {
      const wait = addressPending;
      addressPending = null;
      await wait(body);
    }
    if (name === 'history' && chartRecovery) {
      const { before, fail } = chartRecovery;
      if (body.series === 'host') {
        chartRecovery = undefined;
        if (fail) return route.fulfill({ status: 503, json: { error: 'History unavailable' } });
        return route.fulfill({
          json: [10, 20, 30, 40, 50].map((d) => ({ ts: before + d, step: 10, cpu: 15 + d })),
        });
      }
      return route.fulfill({
        json: [
          { ts: before - 60, step: 10, cpu: 8 },
          { ts: before, step: 10, cpu: 8 },
        ],
      });
    }
    if (name === 'stream' && offline) return route.abort();
    if (name === 'stream')
      return route.fulfill({
        contentType: 'text/event-stream',
        body:
          'data: ' +
          JSON.stringify({
            ...nodes.find((n) => n.id === node).snapshot,
            ts: Math.floor(Date.now() / 1000),
          }) +
          '\n\n',
      });
    if (name === 'logs') {
      if (!logAttempts++)
        return route.fulfill({
          status: 503,
          contentType: 'text/plain',
          body: 'fixture unavailable',
        });
      return route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"text":"INFO last line","end":false}\n\ndata: {"text":"","end":true}\n\n',
      });
    }
    if (!Object.hasOwn(responses, name)) {
      errors.push('Unexpected API request ' + name);
      return route.fulfill({ status: 400, json: { error: 'Unexpected route' } });
    }
    if (name === 'preview' && previewBlocked) {
      await previewBlocked;
      previewBlocked = undefined;
    }
    return route.fulfill({ json: responses[name](body, node) });
  });
  const setLan = (info) => {
    lan = info;
  };
  return {
    commands,
    externalProxy: (enabled) => {
      externalProxy = enabled;
    },
    upgrade: (version) => {
      versionHeader = version;
    },
    firewall: (plan) => {
      firewallPlan = plan;
    },
    historicRollout: () => {
      rollout = 'historic';
    },
    enablePlacements: () => {
      newBuild = true;
    },
    chartGap,
    useLongDomain: (domain) => {
      longDomain = domain;
    },
    holdPreview,
    jobs,
    setLan,
    delayAddress,
    offline: (value) => {
      offline = value;
    },
    check: () => assert.deepEqual(errors, []),
  };
}
module.exports = { fixture, origin, languageAssets };
