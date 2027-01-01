import test from 'node:test';
import assert from 'node:assert/strict';
import { inventory, reservedNames } from '../web/catalog.js';
import { checkedPlan, grantChange, routeDraft, routeTargets } from '../web/node-routes.js';

const managed = 'gateway:prod',
  landing = 'site:prod';
const grant = '00000000-0000-4000-8000-000000000001';
const view = {
  network_enabled: true,
  external_enabled: true,
  dashboard: true,
  panel_domain: 'panel.example.org',
  apps: [
    {
      id: managed,
      template: '3x-ui',
      running: true,
      port: 2053,
      bindings: [
        { port: 2053, protocol: 'tcp' },
        { port: 9443, protocol: 'tcp' },
      ],
    },
    {
      id: landing,
      template: '',
      running: true,
      port: 8080,
      bindings: [
        { port: 8444, protocol: 'tcp' },
        { port: 9010, protocol: 'udp' },
      ],
    },
    { id: 'stopped:prod', template: '', running: false, port: 8080, bindings: [] },
  ],
  grants: [
    {
      id: grant,
      target: 'systemd:x-ui.service',
      port: 9443,
      protocol: 'tcp',
      reachable: true,
      xray: true,
    },
    { id: 'other', target: 'docker:service', port: 8081, protocol: 'tcp', reachable: true },
    { id: 'stopped', target: 'systemd:web.service', port: 8445, protocol: 'tcp', reachable: false },
  ],
  listeners: [{ port: 8443, protocol: 'tcp' }],
};
const web = {
  kind: 'http',
  host: 'App.Example.org',
  path: '/api',
  priority: '100',
  target: 'app:' + landing,
  port: '8080',
  effect: 'strip',
  enabled: 'on',
};
const reality = {
  kind: 'reality',
  host: 'app.example.org',
  target: 'app:' + managed,
  port: '9443',
  landing,
  enabled: 'on',
};
const save = (rule) => ({ op: 'save', rule, id: '' });
const plan = {
  revision: 'a'.repeat(64),
  expires: Math.floor(Date.now() / 1000) + 300,
  plan: grant + 'a'.repeat(64),
  summary: 'Reviewed route',
  affected: ['app.example.org'],
  blocked: [],
  restart: false,
  target_address: '172.17.0.1:31001',
  change: save(routeDraft(view, reality)),
};
test('free domains distinguish host reservations from paths and preserve existing owners', () => {
  const book = { names: ['vpn.test', 'dash.test', 'api.test', 'old.test', 'free.test'] };
  const routes = [{ host: 'old.test', enabled: true }];
  const proxy = {
    routes,
    route_domains: { 'vpn.test': 'host', 'dash.test': 'host', 'api.test': 'path' },
  };
  const free = (gateway) =>
    inventory(book, [], [], null, gateway)
      .filter((r) => r.kind === 'free')
      .map((r) => r.host);
  assert.deepEqual(free(proxy), ['api.test', 'free.test']);
  assert(reservedNames(proxy, true).has('api.test'));
  const site = { id: landing, domains: ['vpn.test'], runtime: { running: true } };
  assert.equal(inventory(book, [site], [], null, proxy)[0].instance, landing);
  assert.deepEqual(free({ routes }), ['vpn.test', 'dash.test', 'api.test', 'free.test']);
  assert.deepEqual(free(null), book.names);
});

test('image and landing choices use project identities and private ports on this node only', () => {
  assert.deepEqual(
    routeTargets(view, 'reality').map((t) => [t.id, t.ports]),
    [
      ['app:' + managed, [9443]],
      ['grant:' + grant, [9443]],
    ],
  );
  assert.deepEqual(
    routeTargets(view, 'udp').map((t) => [t.id, t.ports]),
    [['app:' + landing, [9010]]],
  );
  assert.equal(routeDraft(view, reality).landing, landing);
  assert.equal(routeDraft(view, { ...reality, target: 'grant:' + grant }).target, 'grant:' + grant);
  for (const changed of [
    { port: 2053 },
    { port: 8080 },
    { target: 'app:' + landing },
    { target: 'grant:other' },
    { landing: managed },
    { landing: 'stopped:prod' },
    { target: '127.0.0.1:9443' },
    { target: 'systemd:x-ui.service' },
  ]) {
    assert.throws(() => routeDraft(view, { ...reality, ...changed }));
  }
  assert.throws(() =>
    routeDraft({ ...view, external_enabled: false }, { ...reality, target: 'grant:' + grant }),
  );
  for (const unsafe of [
    { xray: false },
    { target: 'docker:site' },
    { protocol: 'udp' },
    { reachable: false },
  ])
    assert.throws(() =>
      routeDraft(
        { ...view, grants: [{ ...view.grants[0], ...unsafe }] },
        { ...reality, target: 'grant:' + grant },
      ),
    );
});
test('HTTP path, redirect and approval fields are disjoint', () => {
  assert.deepEqual(routeDraft(view, web), {
    kind: 'http',
    host: 'app.example.org',
    path: '/api',
    priority: 100,
    strip: true,
    redirect: '',
    target: 'app:' + landing,
    port: 8080,
    listen: 0,
    landing: '',
    enabled: true,
  });
  const result = routeDraft(view, { ...web, effect: 'redirect', redirect: '/api-v2' });
  assert.equal(result.redirect, '/api-v2');
  assert.equal(result.target, '');
  assert.equal(result.port, 0);
  assert.equal(result.strip, false);
  assert.equal(routeDraft(view, { ...web, port: 8444 }).port, 8444);
  for (const change of [
    { host: 'localhost' },
    { host: 'example.org,other.example.org' },
    { host: '127.0.0.1' },
    { path: '/' },
    { path: '/a/' },
    { path: '/a/../b' },
    { path: '/a?b' },
    { path: '/' + 'a'.repeat(128) },
    { priority: '10001' },
    { priority: '1.2' },
  ]) {
    assert.throws(() => routeDraft(view, { ...web, ...change }));
  }
  for (const redirect of [
    'https://other.example.org',
    '//else',
    '/api',
    '/api/nested',
    '../b',
    '/new#item',
    '/%2F/',
  ])
    assert.throws(() => routeDraft(view, { ...web, effect: 'redirect', redirect }));
  assert.deepEqual(routeDraft(view, { ...web, kind: 'dashboard' }), {
    kind: 'dashboard',
    host: 'app.example.org',
    path: '',
    priority: 0,
    strip: false,
    redirect: '',
    target: '',
    port: 0,
    listen: 0,
    landing: '',
    enabled: true,
  });
});
test('dedicated protocols reject a listener collision and never forward to an undeclared port', () => {
  const dedicated = { ...web, kind: 'udp', port: 9010, listen: 8443 };
  assert.deepEqual(routeDraft(view, dedicated), {
    kind: 'udp',
    listen: 8443,
    target: 'app:' + landing,
    port: 9010,
    enabled: true,
    host: '',
    priority: 0,
    path: '',
    strip: false,
    redirect: '',
    landing: '',
  });
  for (const change of [
    { listen: 443 },
    { listen: 65536 },
    { listen: 514 },
    { listen: 30001 },
    { port: 8444 },
    { kind: 'tcp', port: 8080 },
  ])
    assert.throws(() => routeDraft(view, { ...dedicated, ...change }));
  const rule = routeDraft(
    view,
    { ...dedicated, kind: 'tcp', port: 8080 },
    { kind: 'tcp', listen: 8443 },
  );
  assert.equal(rule.listen, 8443);
});
test('grants bind to one service and protocol without management flags', () => {
  const data = { target: 'systemd:x-ui.service', protocol: 'tcp', port: '9443' };
  assert.deepEqual(grantChange({ ...data, manage: true, restart: true }), {
    ...data,
    port: 9443,
    op: 'grant',
  });
  assert.equal(
    grantChange({ ...data, target: 'docker:site-web-1', protocol: 'udp' }).protocol,
    'udp',
  );
  assert.equal(
    grantChange({ ...data, target: 'docker:site-web-1', protocol: 'udp', port: 9200 }).port,
    9200,
  );
  assert.equal(grantChange({ ...data, port: 1024 }).port, 1024);
  for (const change of [
    { target: 'systemd:example' },
    { target: '127.0.0.1' },
    { target: 'docker:../other' },
    { target: 'docker:' + 'a'.repeat(129) },
    { target: '/tmp/unit.service' },
    { protocol: 'udp' },
    { port: 0 },
    { port: 1023 },
    { port: 9200 },
    { target: 'docker:site-web-1', port: 9200 },
    { port: 2053 },
    { port: 65536 },
  ])
    assert.throws(() => grantChange({ ...data, ...change }));
});
test('a preview must match the submitted operation, revision and private HTTPS target', () => {
  const verify = (p) => checkedPlan(p, plan.revision, plan.change);
  assert.equal(
    verify({ ...plan, change: { rule: { ...plan.change.rule }, id: '', op: 'save' } }).plan,
    plan.plan,
  );
  for (const changed of [
    { expires: 1 },
    { plan: '' },
    { plan: 'z'.repeat(100) },
    { revision: 'v2' },
    { blocked: null },
    { restart: null },
    { target_address: '127.0.0.1:443' },
    { target_address: '127.0.0.1:31001' },
    { target_address: '1.2.3.4:31000' },
    { target_address: '172.31.0.999:31000' },
    { target_address: '' },
    { change: { ...plan.change, id: 'other' } },
    { change: { ...plan.change, op: 'delete' } },
    { change: save({ ...plan.change.rule, landing: 'other:prod' }) },
    { change: save({ ...plan.change.rule, target_address: '127.0.0.1:2053' }) },
  ])
    assert.throws(() => verify({ ...plan, ...changed }));
  assert.equal(verify({ ...plan, target_address: '', blocked: ['Conflict'] }).blocked.length, 1);
  const external = save(routeDraft(view, { ...reality, target: 'grant:' + grant }));
  const check = (change, target_address) =>
    checkedPlan({ ...plan, change, target_address }, plan.revision, change);
  assert.throws(() => check(save(routeDraft(view, web)), plan.target_address));
  assert.throws(() => check(external, plan.target_address));
  assert.equal(check(external, '127.0.0.1:31002').target_address, '127.0.0.1:31002');
});
