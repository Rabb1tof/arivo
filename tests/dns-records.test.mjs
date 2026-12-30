import { test } from 'node:test';
import assert from 'node:assert/strict';
import { providerName, ipLiteral, dnsComparison } from '../web/dns-records.js';

test('a provider zone is explicit and the root is not the first label of a public suffix', () => {
  assert.equal(providerName('shop.example.org', 'shop.example.org'), '@');
  assert.equal(providerName('api.shop.example.org', 'Example.ORG.'), 'api.shop');
  assert.equal(providerName('shop.example.org', 'example.org'), 'shop');
  assert.equal(providerName('shop.example.org', 'wrong.org'), '');
  assert.equal(providerName('shop.example.org', ''), 'shop.example.org.');
});
test('compare every observed family, with separate uncertainty for DNS and external proxies', () => {
  const row = { status: 'observed', a: ['192.0.2.10'], aaaa: [] };
  const mixed = { ...row, aaaa: ['2001:db8::20'] };
  assert.equal(dnsComparison(row, '192.0.2.10', false), 'match');
  assert.equal(dnsComparison(mixed, '192.0.2.10', false), 'additional');
  assert.equal(dnsComparison(mixed, '2001:0db8:0::20', false), 'additional');
  assert.equal(dnsComparison(row, '192.0.2.11', false), 'different');
  assert.equal(dnsComparison(row, '192.0.2.11', true), 'proxy');
  assert.equal(dnsComparison(row, '', false), 'no-target');
  assert.equal(dnsComparison({ ...row, status: 'partial' }, '192.0.2.10', false), 'unknown');
  for (const bad of [
    'example.org',
    '127.1',
    '001.2.3.4',
    '999.0.0.1',
    '::1/test',
    '[::1]:443',
    '::no',
  ])
    assert.equal(ipLiteral(bad), '');
});
