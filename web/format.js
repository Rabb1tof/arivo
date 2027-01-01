// Display values are bound to their source numbers. Do not feed localized
// strings back into form values, URLs, sorting keys or scheduled timestamps.
import { Phrase, currentLocale, joinText, phrase } from './language.js';

const formats = new Map();
function formatter(Type, options) {
  const language = currentLocale();
  const key = JSON.stringify([Type.name, language, options]);
  if (!formats.has(key)) {
    const value = new Type(language, options);
    // Time zones are configurable per job. Bound the cache even when a
    // session visits many servers or previews several different schedules.
    if (formats.size >= 64) formats.delete(formats.keys().next().value);
    formats.set(key, value);
  }
  return formats.get(key);
}

const measured = (value) => value != null && value !== '' && Number.isFinite(Number(value));
// Normalize only the comparison key. The source string and submitted option
// value remain byte-for-byte unchanged.
export function searchKey(value) {
  const language = currentLocale();
  return String(value ?? '')
    .normalize('NFC')
    .toLocaleLowerCase(language)
    .toLocaleUpperCase(language)
    .toLocaleLowerCase(language)
    .normalize('NFC');
}

export const compareLabels = (a, b) => formatter(Intl.Collator).compare(a, b);

export function listText(values, type = 'conjunction') {
  return new Phrase(() =>
    formatter(Intl.ListFormat, { style: 'long', type }).format(values.map(String)),
  );
}

export function relativeTime(value, unit) {
  if (!measured(value)) return '—';
  return new Phrase(() =>
    formatter(Intl.RelativeTimeFormat, { numeric: 'always' }).format(Number(value), unit),
  );
}

export function number(value, digits = 1) {
  if (!measured(value)) return '—';
  return new Phrase(() =>
    formatter(Intl.NumberFormat, { maximumFractionDigits: digits }).format(Number(value)),
  );
}

// Input already represents percentage points, including values above 100.
export function percentage(value, digits = 1) {
  if (!measured(value)) return '—';
  return new Phrase(() =>
    formatter(Intl.NumberFormat, {
      style: 'percent',
      maximumFractionDigits: digits,
    }).format(Number(value) / 100),
  );
}
const binaryUnits = [
  'unit.byte',
  'unit.kib',
  'unit.mib',
  'unit.gib',
  'unit.tib',
  'unit.pib',
  'unit.eib',
];
export function bytes(value, digits = 1) {
  if (!measured(value)) return '—';
  let unit = 0;
  let quantity = Number(value);
  while (Math.abs(quantity) >= 1024 && unit < binaryUnits.length - 1) {
    quantity /= 1024;
    unit++;
  }
  return joinText(number(quantity, digits), ' ', phrase(binaryUnits[unit]));
}

export function dateTime(seconds, options) {
  if (!measured(seconds)) return '—';
  const date = new Date(Number(seconds) * 1000);
  if (!Number.isFinite(date.getTime())) return '—';
  return new Phrase(() => {
    try {
      return formatter(Intl.DateTimeFormat, options).format(date);
    } catch (e) {
      // The server can have newer time-zone data than the browser. Always
      // name the fallback zone and leave the actual schedule untouched.
      if (!(e instanceof RangeError) || !options?.timeZone) throw e;
      return (
        formatter(Intl.DateTimeFormat, { ...options, timeZone: 'UTC' }).format(date) + ' · UTC'
      );
    }
  });
}

// Calendar dates are civil days, not instants in the browser's zone.
export function calendarDate(value) {
  if (typeof value !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return value || '—';
  const date = new Date(value + 'T00:00:00Z');
  if (!Number.isFinite(date.getTime()) || date.toISOString().slice(0, 10) !== value) return value;
  return dateTime(date.getTime() / 1000, { dateStyle: 'medium', timeZone: 'UTC' });
}

// Fail2ban and who report the server's wall clock without a zone. Use UTC for
// parsing and formatting so the viewer's time zone cannot shift the fields.
export function serverWallTime(value) {
  if (typeof value !== 'string' || !/^\d{4}-\d\d-\d\d \d\d:\d\d(?::\d\d)?$/.test(value))
    return String(value ?? '—');
  const iso = value.replace(' ', 'T');
  const date = new Date(iso + 'Z');
  if (!Number.isFinite(date.getTime()) || date.toISOString().slice(0, iso.length) !== iso)
    return value;
  return dateTime(date.getTime() / 1000, {
    dateStyle: 'medium',
    timeStyle: iso.length === 16 ? 'short' : 'medium',
    timeZone: 'UTC',
  });
}

export const stamp = (sec, full = true, seconds = true) =>
  dateTime(sec, {
    ...(full ? { day: '2-digit', month: 'short' } : {}),
    hour: '2-digit',
    minute: '2-digit',
    ...(seconds ? { second: '2-digit' } : {}),
  });
export const shownStamp = (sec, seconds = true) => stamp(sec, true, seconds);

export function duration(seconds) {
  if (!measured(seconds) || seconds < 0) return '—';
  const values = [
    ['day', Math.floor(seconds / 86400)],
    ['hour', Math.floor((seconds % 86400) / 3600)],
    ['minute', Math.floor((seconds % 3600) / 60)],
    ['second', Math.floor(seconds % 60)],
  ]
    .filter(([, n], index) => n > 0 || (index === 3 && seconds < 1))
    .slice(0, 2);
  return new Phrase(() =>
    values
      .map(([unit, n]) =>
        formatter(Intl.NumberFormat, { unit, style: 'unit', unitDisplay: 'short' }).format(n),
      )
      .join(' '),
  );
}
