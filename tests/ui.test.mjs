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
