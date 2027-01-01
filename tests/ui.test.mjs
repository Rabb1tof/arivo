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
  assert.equal(String(unavailable(n)), 'Только наблюдение');
  assert.equal(unavailable({ ...n, local: true }), '');
  assert.equal(String(unavailable(null)), 'Нет связи');
});
import test from 'node:test';
import { addresses, suggestedPort } from '../web/publication.js';
import assert from 'node:assert/strict';
import { html, button, field, form, bytes, number, stamp, duration } from '../web/components.js';
import {
  dateTime,
  calendarDate,
  serverWallTime,
  percentage,
  searchKey,
  listText,
  relativeTime,
  compareLabels,
} from '../web/format.js';
import { usePanelLanguage } from './panel_locale.mjs';
import { phrase } from '../web/language.js';
usePanelLanguage('ru');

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
test('localized search ignores case and canonical differences without rewriting data', () => {
  usePanelLanguage('de');
  assert.equal(searchKey('Straße'), searchKey('STRASSE'));
  assert.equal(searchKey('Straße'), searchKey('STRAẞE'));
  assert.equal(searchKey('MU\u0308NCHEN'), searchKey('München'));
  usePanelLanguage('ru');
  assert.equal(searchKey('Ёлка'), searchKey('ёлка'));
  assert.notEqual(searchKey('ёлка'), searchKey('елка'));
});
test('lists and relative time follow the display language and preserve raw names', () => {
  const names = ['server-a', 'München', 'Резерв'];
  const list = listText(names);
  const later = relativeTime(30, 'day');
  const t = Date.UTC(2026, 0, 1, 7, 5) / 1000;
  const unknownZone = dateTime(t, {
    timeZone: 'Fixture/Unknown',
    hour: '2-digit',
    minute: '2-digit',
  });
  for (const tag of ['en', 'de', 'ru']) {
    usePanelLanguage(tag);
    assert.equal(String(list), new Intl.ListFormat(tag).format(names));
    assert.deepEqual(
      [...names].sort(compareLabels),
      [...names].sort(new Intl.Collator(tag).compare),
    );
    assert.equal(String(later), new Intl.RelativeTimeFormat(tag).format(30, 'day'));
    assert.equal(
      String(unknownZone),
      new Intl.DateTimeFormat(tag, { timeZone: 'UTC', hour: '2-digit', minute: '2-digit' }).format(
        t * 1000,
      ) + ' · UTC',
    );
  }
  assert.equal(relativeTime(NaN, 'day'), '—');
});
test('profile day and minute counts use each language’s plural forms', () => {
  const values = [1, 2, 5, 11, 21, 22, 25];
  const days = values.map((count) => phrase('profile.days', { count }));
  const minutes = values.map((count) => phrase('profile.minutes', { count }));
  for (const lang of ['en', 'de', 'ru']) {
    usePanelLanguage(lang);
    const one = lang === 'en' ? ['day', 'minute'] : ['Tag', 'Minute'];
    const other = lang === 'en' ? ['days', 'minutes'] : ['Tage', 'Minuten'];
    const russian = [
      ['день', 'минута'],
      ['дня', 'минуты'],
      ['дней', 'минут'],
      ['дней', 'минут'],
      ['день', 'минута'],
      ['дня', 'минуты'],
      ['дней', 'минут'],
    ];
    for (const [index, count] of values.entries()) {
      const words = lang === 'ru' ? russian[index] : count === 1 ? one : other;
      assert.ok(String(days[index]).includes(count + ' ' + words[0]));
      assert.ok(String(minutes[index]).endsWith(count + ' ' + words[1]));
    }
  }
});
test('Fail2ban reports retain the exact server clock even during a local DST gap', () => {
  const time = serverWallTime('2026-03-29 02:05:07');
  for (const tag of ['de', 'ru', 'en']) {
    usePanelLanguage(tag);
    assert.equal(
      String(time),
      new Intl.DateTimeFormat(tag, {
        dateStyle: 'medium',
        timeStyle: 'medium',
        timeZone: 'UTC',
      }).format(Date.UTC(2026, 2, 29, 2, 5, 7)),
    );
  }
  for (const original of ['2026-02-29 02:05:07', '2026-02-20 24:00:00', 'upstream value'])
    assert.equal(serverWallTime(original), original);
});

test('who session timestamps retain minute precision and the original server time', () => {
  const time = serverWallTime('2026-03-29 02:05');
  for (const tag of ['de', 'ru', 'en']) {
    usePanelLanguage(tag);
    assert.equal(
      String(time),
      new Intl.DateTimeFormat(tag, {
        dateStyle: 'medium',
        timeStyle: 'short',
        timeZone: 'UTC',
      }).format(Date.UTC(2026, 2, 29, 2, 5)),
    );
  }
  assert.equal(serverWallTime('2026-02-29 02:05'), '2026-02-29 02:05');
});

test('support deadlines keep the exact calendar day across language and zone changes', () => {
  const day = calendarDate('2028-02-29');
  for (const tag of ['de', 'en', 'ru']) {
    usePanelLanguage(tag);
    assert.equal(
      String(day),
      new Intl.DateTimeFormat(tag, { dateStyle: 'medium', timeZone: 'UTC' }).format(
        Date.UTC(2028, 1, 29),
      ),
    );
  }
  assert.equal(calendarDate('2029-02-29'), '2029-02-29');
  assert.equal(calendarDate('2028-02'), '2028-02');
});
test('missing counters do not display as zero', () => {
  assert.equal(bytes(null), '—');
  assert.equal(bytes(undefined), '—');
  assert.equal(String(bytes(0)), '0 Б');
  assert.equal(String(bytes(1048576)), '1 МиБ');
});

test('measurements keep numeric values and follow the active language, with a fixed job zone', () => {
  const count = number(1234.125, 3);
  const size = bytes(1.5 * 1024 ** 3);
  const durationText = duration(86400 + 7200 + 15);
  const portion = percentage(123.45, 2);
  const sample = stamp(Date.UTC(2026, 0, 2, 16, 37, 5) / 1000);
  const instant = Date.UTC(2026, 5, 14, 14, 47, 0);
  const options = { timeZone: 'Europe/Moscow', hour: '2-digit', minute: '2-digit' };
  const when = dateTime(instant / 1000, options);
  for (const [tag, unit] of [
    ['en', 'GiB'],
    ['ru', 'ГиБ'],
    ['de', 'GiB'],
  ]) {
    usePanelLanguage(tag);
    assert.equal(
      String(count),
      new Intl.NumberFormat(tag, { maximumFractionDigits: 3 }).format(1234.125),
    );
    assert.equal(String(size), new Intl.NumberFormat(tag).format(1.5) + ' ' + unit);
    assert.equal(
      String(portion),
      new Intl.NumberFormat(tag, { style: 'percent', maximumFractionDigits: 2 }).format(1.2345),
    );
    assert.equal(String(when), new Intl.DateTimeFormat(tag, options).format(instant));
    assert.equal(
      String(durationText),
      [
        ['day', 1],
        ['hour', 2],
      ]
        .map(([unit, n]) =>
          new Intl.NumberFormat(tag, { style: 'unit', unit, unitDisplay: 'short' }).format(n),
        )
        .join(' '),
    );
    assert.equal(
      String(sample),
      new Date(Date.UTC(2026, 0, 2, 16, 37, 5)).toLocaleString(tag, {
        day: '2-digit',
        month: 'short',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      }),
    );
  }
  assert.equal(String(bytes(0)), '0 B');
  assert.equal(String(bytes(1023)), '1.023 B');
  assert.equal(String(bytes(1024)), '1 KiB');
  assert.equal(String(bytes(-1048576)), '-1 MiB');
  assert.equal(String(bytes(1024 ** 6)), '1 EiB');
  for (const n of [null, undefined, '', NaN, Infinity]) {
    assert.equal(bytes(n), '—');
    assert.equal(number(n), '—');
    assert.equal(percentage(n), '—');
    assert.equal(duration(n), '—');
    assert.equal(stamp(n), '—');
  }
  assert.equal(stamp(Number.MAX_SAFE_INTEGER), '—');
  assert.equal(duration(-1), '—');
  assert.match(String(duration(0)), /^0/);
  assert.match(String(duration(59)), /^59/);
  usePanelLanguage('ru');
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
