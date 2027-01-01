// A provider may manage a delegated sub-zone. Never guess the registrable
// domain by dropping the first label or taking the last two components.
export function providerName(host, zone) {
  const name = zone.trim().toLowerCase().replace(/\.$/, '');
  if (!name) return host + '.';
  if (name === host) return '@';
  if (!host.endsWith('.' + name)) return '';
  return host.slice(0, -name.length - 1);
}

export function ipLiteral(raw) {
  const value = raw.trim().toLowerCase();
  if (
    /^\d{1,3}(\.\d{1,3}){3}$/.test(value) &&
    value.split('.').every((part) => Number(part) <= 255 && String(Number(part)) === part)
  )
    return value;
  if (value.includes(':') && /^[\da-f:.]+$/.test(value)) {
    try {
      return new URL('https://[' + value + ']/').hostname.slice(1, -1);
    } catch {}
  }
  return '';
}
export function dnsComparison(result, value, proxy) {
  const target = ipLiteral(value);
  if (result?.status !== 'observed') return 'unknown';
  if (proxy) return 'proxy';
  if (!target) return 'no-target';
  const records = [...result.a, ...result.aaaa].map(ipLiteral);
  if (!records.includes(target)) return 'different';
  return records.some((r) => r !== target) ? 'additional' : 'match';
}
