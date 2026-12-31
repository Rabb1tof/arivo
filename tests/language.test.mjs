import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  availableLocales,
  resolveLocale,
  formatMessage,
  languageDiagnostics,
  phrase,
  MessageError,
  errorText,
} from '../web/language.js';

const load = (name) => JSON.parse(fs.readFileSync(new URL('../' + name, import.meta.url), 'utf8'));
const registry = load('i18n/registry.json');
const contracts = load('i18n/contracts.json');
const fixtures = load('tests/language_samples.json');
const en = load('i18n/locales/en/shared.json');
const view = (tag) => ({
  tag,
  contracts,
  english: en,
  messages: load('i18n/locales/' + tag + '/shared.json'),
});

test('locale choices use the requested surface and explicit aliases', () => {
  assert.deepEqual(
    availableLocales('panel', registry)
      .slice(0, 3)
      .map((i) => i.tag),
    ['en', 'ru', 'de'],
  );
  assert.deepEqual(availableLocales('docs', registry), []);
  assert.deepEqual(resolveLocale('panel', 'RU_ru', registry), {
    tag: 'ru',
    direction: 'ltr',
    reason: 'selected',
  });
  for (const tag of ['invalid', '../ru', 'ru-RU?lang=en', 'ru\u0000', 'ДЕ', null, 42]) {
    assert.equal(resolveLocale('panel', tag, registry).tag, 'en');
  }
  const expanded = {
    ...registry,
    locales: [
      ...registry.locales,
      { tag: 'de-LU', parent: 'de', direction: 'ltr', surfaces: ['telegram'] },
    ],
  };
  assert.equal(resolveLocale('panel', 'de-LU', expanded).reason, 'parent');
  assert.equal(resolveLocale('telegram', 'de-lu', expanded).tag, 'de-LU');
});

test('Rust and browser format the same counts, decimal marks and plural categories', () => {
  for (const { tag, variants } of fixtures.vectors) {
    const plural = new Intl.PluralRules(tag);
    assert.deepEqual(
      fixtures.counts.map((n) => plural.select(n)),
      variants,
    );
    const v = view(tag);
    for (const count of fixtures.counts) {
      const actual = formatMessage(v, 'updates.available.count', { count });
      const template = v.messages['updates.available.count'][plural.select(count)];
      assert.equal(actual, template.replace('{count}', new Intl.NumberFormat(tag).format(count)));
    }
  }
  for (const [name, count] of [
    ['isolated', 12345.5],
    ['rounded', 1.0005],
  ]) {
    for (const [tag, text] of fixtures[name])
      assert.equal(formatMessage(view(tag), 'updates.available.count', { count }), text);
  }
});

test('validation messages follow the reader while error details and external text stay intact', async () => {
  const { usePanelLanguage } = await import('./panel_locale.mjs');
  usePanelLanguage('en');
  const error = new MessageError(phrase('sshd.replace_required'));
  const original = error.message;
  const upstream = new Error(original);
  assert.match(original, /key requirement/);
  const label = errorText(error);
  for (const [tag, expected] of [
    ['ru', /Подтвердите замену/],
    ['de', /Schlüsselpflicht/],
    ['en', /key requirement/],
  ]) {
    usePanelLanguage(tag);
    assert.match(String(label), expected);
    assert.equal(error.message, original);
    assert.equal(errorText(upstream), original);
  }
});

test('fallback is per key and opaque diagnostics exclude parameters', () => {
  const v = view('de');
  delete v.messages['action.save'];
  assert.equal(formatMessage(v, 'action.save'), 'Save');
  assert.equal(formatMessage(v, 'action.cancel'), 'Abbrechen');
  v.messages['updates.available.count'].other = 'invalid {name}';
  assert.equal(formatMessage(v, 'updates.available.count', { count: 2 }), '2 updates available');
  const args = { language: '{language} <server> "name" & /path' };
  v.messages['language.saved'] = 'Language · {language}';
  assert.equal(formatMessage(v, 'language.saved', args), 'Language · ' + args.language);
  const marker = 'private-marker';
  for (const [key, params] of [
    ['unknown.name', { code: marker }],
    ['action.save', { name: marker }],
    ['updates.available.count', { count: marker }],
    ['updates.available.count', { count: Infinity }],
    ['updates.available.count', { count: 2 ** 53 }],
    ['constructor', {}],
  ]) {
    const message = formatMessage(v, key, params);
    assert.match(message, /L-WEB-01/);
    assert(!message.includes(key) && !message.includes(marker) && !message.includes('{'));
  }
  assert(languageDiagnostics().missing > 0);
  assert(!JSON.stringify(languageDiagnostics()).includes(marker));
});

test('only explicit message arguments carry bounded translated server details', () => {
  const withServer = (tag) => {
    const source = view(tag);
    return {
      ...source,
      english: { ...en, ...load('i18n/locales/en/server.json') },
      messages: { ...source.messages, ...load('i18n/locales/' + tag + '/server.json') },
    };
  };
  const entry = 'server.detail.release';
  const original = { key: 'server.detail.original', args: { text: 'public {target} <b>' } };
  for (const [tag, expected] of [
    ['en', 'The previous release was restored. Original message'],
    ['ru', 'Предыдущий релиз восстановлен. Исходное сообщение'],
    ['de', 'Die vorherige Version wurde wiederhergestellt. Originalmeldung'],
  ]) {
    const v = withServer(tag);
    assert.equal(formatMessage(v, entry, { error: original }), expected + ' · public {target} <b>');
    delete v.messages[original.key];
    assert.equal(
      formatMessage(v, entry, { error: original }),
      expected.split('. ')[0] + '. Original message · public {target} <b>',
    );
  }
  const v = withServer('de');
  const wrap = (error) => ({ key: entry, args: { error } });
  for (const error of [
    'text',
    null,
    { key: 'action.cancel', args: {} },
    { ...original, code: 'retry' },
    { key: original.key, args: { text: original } },
    { key: 'server.missing', args: {} },
    { key: entry, args: {} },
  ]) {
    assert.match(formatMessage(v, entry, { error }), /L-/);
  }
  let cause = original;
  for (let i = 0; i < 4; i++) {
    cause = wrap(cause);
    assert.match(formatMessage(v, entry, cause.args), /Originalmeldung/);
  }
  assert.match(formatMessage(v, entry, { error: cause }), /L-/);
});
