import { totals, unavailable } from '../web/targets.js';

test('fleet totals weight CPU by cores and skip stale, missing and disconnected samples', () => {
  const snapshot = {
    ts: 200,
    host: { cores: 1, total: 16, capacity: 40 },
    cpu: 10,
    ram: 4,
    disk: 20,
    rx: 10,
    tx: 0,
  };
  const n = { online: true, snapshot };
  assert.deepEqual(
    totals(
      [
        n,
        { ...n, snapshot: { ...snapshot, cpu: 50, host: { cores: 3, total: 32, capacity: 80 } } },
        { ...n, online: false },
        { ...n, snapshot: { ...snapshot, ts: 150 } },
        { ...n, snapshot: null },
      ],
      210,
    ),
    {
      online: 2,
      cpu: 40,
      cores: 4,
      ram: 8,
      total: 48,
      disk: 40,
      capacity: 120,
      rx: 20,
      tx: 0,
    },
  );
  assert.equal(totals([], 210).cpu, null);
  assert.equal(totals([{ online: true, snapshot: { ts: 200, host: {} } }], 210).ram, null);
  assert.equal(totals([n], 260).disk, null);
  assert.equal(unavailable(n), 'Только наблюдение');
  assert.equal(unavailable({ ...n, local: true }), '');
  assert.equal(unavailable(null), 'Нет связи');
});
import test from 'node:test';
import { addresses, suggestedPort } from '../web/publication.js';
import assert from 'node:assert/strict';
import { html, button, field, form, bytes, stamp } from '../web/components.js';

test('dynamic service labels and form values are always rendered as text', () => {
  const name = '<b title="a&b">user</b>';
  const formResult = form(
    'test',
    html`${button('select', name, { id: name })}${field('name', 'Node', name)}`,
  ).content;
  assert.ok(!formResult.includes('<b title='));
  assert.ok(formResult.includes('&lt;b title=&quot;a&amp;b&quot;&gt;user&lt;/b&gt;'));
  assert.ok(formResult.includes('data-id="&lt;b'));
  assert.ok(formResult.includes('<button'));
  assert.ok(!formResult.includes('onclick='));
});
test('missing counters do not display as zero', () => {
  assert.equal(bytes(null), '—');
  assert.equal(bytes(undefined), '—');
  assert.equal(bytes(0), '0 Б');
  assert.equal(bytes(1048576), '1 МиБ');
});

test('application links never use Docker bridge or local panel address for an agent', () => {
  const app = { domains: [], runtime: { endpoint: '172.19.0.2:8080' } };
  assert.deepEqual(addresses(app, 'localhost', true), []);
  app.bind = 19000;
  assert.deepEqual(addresses(app, 'localhost', true), ['http://127.0.0.1:19000']);
  assert.deepEqual(addresses(app, '192.168.10.2', true), []);
  app.publish = 18081;
  assert.deepEqual(addresses(app, 'localhost', false), []);
  app.server_ip = '192.168.10.2';
  assert.deepEqual(addresses(app, 'localhost', false), ['http://192.168.10.2:18081']);
  assert.deepEqual(addresses(app, 'localhost', true), [
    'http://192.168.10.2:18081',
    'http://localhost:18081',
  ]);
  assert.deepEqual(addresses(app, '192.168.10.2', true), ['http://192.168.10.2:18081']);
  assert.equal(addresses(app, '[2001:db8::1]', true)[0], 'http://[2001:db8::1]:18081');
  app.domains = ['project.test'];
  assert.equal(addresses(app, 'localhost', true)[0], 'https://project.test');
});

test('suggested public port avoids privileged ports, native binds and local forwarding', () => {
  assert.equal(suggestedPort(8080, 'compose', 0), 8080);
  assert.equal(suggestedPort(80, 'docker', 0), 8080);
  assert.equal(suggestedPort(8080, 'docker', 8080), 8081);
  assert.equal(suggestedPort(8080, 'systemd', 0), 8081);
  assert.equal(suggestedPort(8731, 'docker', 0), 8080);
});
