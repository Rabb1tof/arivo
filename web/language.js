// Locale data is static and contains no HTML or executable expressions.
// Each document owns its selection. A delivery preview uses a separate view.
const cached = new Map();
const formatters = new Map();
let manifest;
let active;
let failures = 0;
const unavailable = 'Message unavailable. Support code L-WEB-01.';
const code = 'L-WEB-01';

export function availableLocales(surface, registry = manifest) {
  return registry?.locales.filter((item) => item.surfaces.includes(surface)) || [];
}

function canonical(value) {
  return typeof value === 'string' && value.length <= 32 && /^[a-z0-9_-]+$/i.test(value)
    ? value.replaceAll('_', '-').toLowerCase()
    : '';
}

export function resolveLocale(surface, preference, registry = manifest) {
  const options = registry?.locales || [];
  const find = (tag) => {
    const key = canonical(tag);
    return options.find((entry) =>
      [entry.tag, ...(entry.aliases || [])].some((id) => canonical(id) === key),
    );
  };
  let match = find(preference);
  let reason = 'selected';
  for (let i = 0; match && i < options.length; i++) {
    if (match.surfaces.includes(surface))
      return { tag: match.tag, direction: match.direction, reason };
    match = match.parent && find(match.parent);
    reason = 'parent';
  }
  return { tag: 'en', direction: 'ltr', reason: preference ? 'unsupported' : 'default' };
}

export function currentLocale() {
  return active?.tag || 'en';
}

export function languageDiagnostics() {
  return { missing: failures, version: manifest?.version || '' };
}

function numbers(tag) {
  if (!formatters.has(tag)) {
    const options = { maximumFractionDigits: 3 };
    formatters.set(tag, {
      decimal: new Intl.NumberFormat(tag, options),
      plural: new Intl.PluralRules(tag, options),
    });
  }
  return formatters.get(tag);
}

// Only explicit server message arguments can contain a structured cause.
function render(catalog, tag, key, args, contracts, english = catalog, depth = 4) {
  const entry = Object.hasOwn(catalog, key) ? catalog[key] : undefined;
  if (entry == null || !args || typeof args !== 'object' || Array.isArray(args)) return null;
  const spec = Object.hasOwn(contracts, key) ? contracts[key] : null;
  const expected = spec?.args || {};
  if (Object.keys(expected).length !== Object.keys(args).length) return null;
  let pattern = entry;
  const formatted = Object.create(null);
  for (const [name, type] of Object.entries(expected)) {
    if (!Object.hasOwn(args, name)) return null;
    const value = args[name];
    if (type === 'text') {
      if (typeof value !== 'string' && !(value instanceof Phrase)) return null;
      formatted[name] = String(value);
    } else if (type === 'message') {
      if (
        !depth ||
        !value ||
        typeof value !== 'object' ||
        Array.isArray(value) ||
        Object.keys(value).length !== 2 ||
        !Object.hasOwn(value, 'key') ||
        !Object.hasOwn(value, 'args') ||
        typeof value.key !== 'string' ||
        value.key.length > 160 ||
        !value.key.startsWith('server.')
      )
        return null;
      const here = Object.hasOwn(catalog, value.key);
      const detail = render(
        here ? catalog : english,
        here ? tag : 'en',
        value.key,
        value.args,
        contracts,
        english,
        depth - 1,
      );
      if (detail === null) return null;
      formatted[name] = detail;
    } else if (type === 'number' || type === 'integer') {
      if (
        !Number.isFinite(value) ||
        Math.abs(value) > Number.MAX_SAFE_INTEGER ||
        (type === 'integer' && !Number.isSafeInteger(value))
      )
        return null;
      const formats = numbers(tag);
      if (name === spec.plural) pattern = entry[formats.plural.select(value)];
      formatted[name] = formats.decimal.format(value);
    } else return null;
  }
  if (typeof pattern !== 'string' || !pattern.trim()) return null;
  if (!pattern.includes('{') && !pattern.includes('}') && !spec?.args) return pattern;
  const [start, ...pieces] = pattern.split('{');
  if (start.includes('}')) return null;
  let result = start;
  const used = new Set();
  for (const piece of pieces) {
    const end = piece.indexOf('}');
    const name = piece.slice(0, end);
    if (end < 0 || !Object.hasOwn(formatted, name) || piece.slice(end + 1).includes('}'))
      return null;
    used.add(name);
    result += formatted[name] + piece.slice(end + 1);
  }
  return used.size === Object.keys(formatted).length ? result : null;
}

export function formatMessage(view, key, args = {}) {
  if (!view) return unavailable;
  const { messages, english, contracts, tag } = view;
  let text = render(messages, tag, key, args, contracts, english);
  if (text !== null) return text;
  failures++;
  if (tag !== 'en') {
    text = render(english, 'en', key, args, contracts);
    if (text !== null) return text;
  }
  return (
    render(messages, tag, 'status.cannot_display', { code }, contracts) ||
    render(english, 'en', 'status.cannot_display', { code }, contracts) ||
    unavailable
  );
}

async function read(path) {
  const res = await fetch(path, {
    credentials: 'omit',
    cache: 'no-cache',
    signal: AbortSignal.timeout(12000),
  });
  if (!res.ok || !res.headers.get('content-type')?.includes('application/json'))
    throw Error(unavailable);
  const data = await res.json();
  if (!data || typeof data !== 'object' || Array.isArray(data)) throw Error(unavailable);
  return Object.freeze(data);
}
function resource(path) {
  if (!cached.has(path)) {
    const loading = read(path).catch((err) => {
      cached.delete(path);
      throw err;
    });
    cached.set(path, loading);
  }
  return cached.get(path);
}

export async function prepareLanguage(tag, surface = 'panel') {
  if (!manifest) {
    const registry = await resource('/i18n/registry.json');
    if (
      registry.schema !== 1 ||
      !/^[a-f0-9]{24}$/.test(registry.version) ||
      registry.defaultLocale !== 'en' ||
      !Array.isArray(registry.locales)
    ) {
      cached.delete('/i18n/registry.json');
      throw Error(unavailable);
    }
    manifest = registry;
  }
  if (!Object.hasOwn(manifest.surfaces, surface)) throw Error(unavailable);
  const locale = resolveLocale(surface, tag);
  const prefix = '/i18n/' + manifest.version + '/';
  async function load(id) {
    if (!/^[a-zA-Z0-9-]+$/.test(id)) throw Error(unavailable);
    const groups = await Promise.all(
      manifest.surfaces[surface].map((group) => {
        if (!/^[a-z][a-z0-9_]*$/.test(group)) throw Error(unavailable);
        return resource(prefix + 'locales/' + id + '/' + group + '.json');
      }),
    );
    return Object.freeze(Object.assign(Object.create(null), ...groups));
  }
  const en = load('en');
  const [contracts, english, messages] = await Promise.all([
    resource(prefix + 'contracts.json'),
    en,
    locale.tag === 'en' ? en : load(locale.tag),
  ]);
  return Object.freeze({ ...locale, surface, contracts, english, messages });
}

export function activateLanguage(view) {
  if (view.surface !== 'panel') throw Error(unavailable);
  active = view;
  if (typeof document !== 'undefined') {
    document.documentElement.lang = view.tag;
    document.documentElement.dir = view.direction;
    refreshBindings();
    window.dispatchEvent(new Event('language-changed'));
  }
}

// A Phrase is an explicit, lazy reference. Server names, log lines, paths
// and other strings never acquire this identity by matching displayed text.
export class Phrase {
  constructor(render) {
    this.render = render;
  }
  toString() {
    return this.render();
  }
}

export const phrase = (key, args) => new Phrase(() => formatMessage(active, key, args));
export const translated = (key, args) => formatMessage(active, key, args);
// Keep an ordinary string for callers that inspect Error.message. An
// on-screen validation error also retains its original message binding.
export class MessageError extends Error {
  constructor(label) {
    super(String(label));
    this.label = label;
  }
}
export const errorText = (error) => (error instanceof MessageError ? error.label : error.message);

// A structured event carries the same key and arguments for all readers.
// Older records only have their original plain text.
export function eventCaption(row) {
  const text = row.presentation;
  if (
    typeof text?.key !== 'string' ||
    !text.args ||
    typeof text.args !== 'object' ||
    Array.isArray(text.args)
  )
    return null;
  return phrase(text.key, text.args);
}

// Give a viewer reactive labels while keeping the original object available
// for command arguments, audit evidence and legacy nodes.
export function displayFields(row, ...names) {
  if (!row?.labels) return row;
  const result = { ...row };
  for (const name of names) {
    const label = row.labels[name];
    if (typeof label?.key === 'string' && label.key.startsWith('server.')) {
      result[name] = eventCaption({ presentation: label }) || row[name];
    }
  }
  return result;
}

export const joinText = (...parts) => new Phrase(() => parts.join(''));
export const separateText = (values, separator = ' · ') => new Phrase(() => values.join(separator));

// Retain bindings only while the original nodes are reachable. A controller
// that replaced its own status text after paint owns that text from then on.
const bindings = new WeakMap();
const presentation = new Set([
  'lang',
  'title',
  'alt',
  'aria-label',
  'aria-description',
  'aria-valuetext',
  'placeholder',
  'data-rail',
  'data-connection',
  'data-help',
  'data-empty',
]);
function bind(node, attr, parts) {
  const value = parts.join('');
  if (attr) node.setAttribute(attr, value);
  else node.data = value;
  let fields = bindings.get(node);
  if (!fields) bindings.set(node, (fields = new Map()));
  fields.set(attr, { value, parts });
}

export function setText(el, value) {
  if (!(value instanceof Phrase)) {
    el.textContent = value;
    return;
  }
  const node = document.createTextNode('');
  bind(node, '', [value]);
  el.replaceChildren(node);
}

export function setLabel(el, attr, value) {
  if (!presentation.has(attr)) throw TypeError('Expected a presentation attribute');
  if (value instanceof Phrase) bind(el, attr, [value]);
  else {
    bindings.get(el)?.delete(attr);
    el.setAttribute(attr, value);
  }
}

// Only trusted template substitutions can create a binding. The renderer
// never inserts a translation as HTML or permits an action ID to be localized.
export function materialize(template, render) {
  let mark;
  const slots = [];
  template.innerHTML = render((value) => {
    mark ??= '~arivo' + crypto.getRandomValues(new Uint32Array(4)).join('_') + '~';
    slots.push(value);
    return mark + slots.length + '~';
  });
  if (!mark) return;
  const remaining = new Set(slots.keys());
  function locate(node, attr, content) {
    if (!content.includes(mark)) return;
    if (attr && !presentation.has(attr) && !(attr === 'data-id' && node.dataset.action === 'help'))
      throw TypeError('Unexpected translation in ' + attr);
    if (!attr && node.parentElement?.matches('script,style,textarea,option:not([value])'))
      throw TypeError('Unexpected translation in ' + node.parentElement.localName);
    const [first, ...rest] = content.split(mark),
      parts = [first];
    for (const piece of rest) {
      const end = piece.indexOf('~');
      const index = Number(piece.slice(0, end)) - 1;
      if (end < 0 || !remaining.delete(index)) throw TypeError('Unexpected message binding');
      parts.push(slots[index], piece.slice(end + 1));
    }
    bind(node, attr, parts);
  }
  const walker = document.createTreeWalker(
    template.content,
    NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
  );
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeType === Node.TEXT_NODE) locate(n, '', n.data);
    else for (const attr of n.attributes) locate(n, attr.name, attr.value);
  }
  if (remaining.size) throw TypeError('Missing message binding');
}

function refreshBindings() {
  const positions = [
    document.scrollingElement,
    ...document.querySelectorAll('#side,#modal,#notice-list,[data-preserve-scroll]'),
  ]
    .filter(Boolean)
    .map((el) => [el, el.scrollLeft, el.scrollTop]);
  const walker = document.createTreeWalker(
    document.documentElement,
    NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
  );
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const fields = bindings.get(n);
    if (!fields) continue;
    for (const [attr, binding] of fields) {
      const current = attr ? n.getAttribute(attr) : n.data;
      if (current !== binding.value) {
        fields.delete(attr);
        continue;
      }
      const next = binding.parts.join('');
      if (next === current) continue;
      if (attr) n.setAttribute(attr, next);
      else n.data = next;
      binding.value = next;
    }
  }
  for (const [el, x, y] of positions) if (x || y) el.scrollTo(x, y);
}
