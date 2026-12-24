import test from 'node:test';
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
