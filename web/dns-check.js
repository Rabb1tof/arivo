import { phrase, MessageError, joinText, displayFields } from './language.js';
import {
  $,
  html,
  paint,
  button,
  field,
  toggle,
  stamp,
  dialog,
  on,
  toast,
  close,
} from './components.js';
import { state, call, mutate, go, signedIn } from './client.js';
import { serverTitle } from './sources.js';
import { dnsComparison, providerName, ipLiteral } from './dns-records.js';

const screens = new WeakMap(),
  drafts = new Map();
for (const name of ['session-ended', 'server-changing'])
  window.addEventListener(name, () => drafts.clear());
const current = (v) =>
  v.root.isConnected && v.root.closest('dialog[open]') && state.node === v.node && signedIn();
const notes = {
  unknown: phrase('dns.unknown'),
  proxy: phrase('dns.proxy'),
  'no-target': phrase('dns.target'),
  different: phrase('dns.different'),
  additional: phrase('dns.extra'),
  match: phrase('dns.match'),
};

export function openDns(app, host, zones = [], external = false) {
  if (!app?.domains?.includes(host) || !/^[a-z0-9.-]+$/.test(host))
    throw new MessageError(phrase('dns.binding'));
  const node = state.node,
    key = JSON.stringify([node, app.id, app.runtime.release, host]);
  const saved = drafts.get(key);
  const best =
    zones
      .filter((zone) => host === zone || host.endsWith('.' + zone))
      .sort((a, b) => b.length - a.length)[0] || '';
  dialog(
    phrase('dns.check'),
    html`<div class="col" id="dns-review">
      <b class="break">${host} · ${serverTitle(node)} · ${app.id}</b>
      <div class="grid2">
        ${field('dns_zone', phrase('dns.zone'), saved?.zone ?? best, { placeholder: 'example.org', autocomplete: 'off' })}
        ${field('dns_target', phrase('probe.ip'), saved?.target || '', { placeholder: phrase('dns.provider'), autocomplete: 'off' })}
      </div>
      ${toggle('dns_proxy', phrase('dns.proxied'), external || saved?.proxy)}
      <div class="col tight" data-dns-result aria-live="polite"></div>
      <div class="actions">
        ${button('dns-refresh', phrase('ssh_key.again'), { symbol: 'rotate' })}
        ${button('dns-https', phrase('dns.https'), { symbol: 'lock', disabled: true })}
        ${button('dns-application', phrase('dns.app'), { id: app.id })}
      </div>
    </div>`,
  );
  const root = $('#dns-review');
  const view = {
    node,
    root,
    key,
    host,
    id: app.id,
    release: app.runtime.release,
    external,
    zone: root.querySelector('[name=dns_zone]'),
    target: root.querySelector('[name=dns_target]'),
    proxy: root.querySelector('[name=dns_proxy]'),
    manual: !!saved?.manual,
    generation: 0,
  };
  screens.set(root, view);
  root.addEventListener('input', ({ target }) => {
    if (target === view.target) view.manual = true;
    if (target === view.proxy && !view.manual)
      view.target.value =
        view.proxy.checked || view.external || view.result?.external
          ? ''
          : ipLiteral(view.result?.expected || '');
    drafts.set(key, {
      zone: view.zone.value,
      manual: view.manual,
      target: view.manual ? view.target.value : '',
      proxy: view.proxy.checked,
    });
    render(view);
  });
  return read(view);
}

function render(v) {
  const r = v.result,
    live = v.https;
  const name = providerName(v.host, v.zone.value),
    ip = ipLiteral(v.target.value);
  const proxied = v.proxy.checked || v.external || r?.external;
  const mode = dnsComparison(r, ip, proxied);
  const fieldRow = (label, value, type) =>
    html`<div class="spread wrap">
      <div class="col tight grow break"><small>${label}</small><code>${value || '—'}</code></div>
      ${button('copy-dns', type === 'name' ? phrase('dns.copy_name') : phrase('dns.copy_value'), { id: type, disabled: !value })}
    </div>`;
  const route = r?.enabled === true && !r.pending;
  const open =
    route &&
    live?.tls &&
    live.http_status >= 200 &&
    live.http_status < 400 &&
    mode === 'match' &&
    ipLiteral(live.connected || '') === ip &&
    !live.local;
  paint(
    v.root.querySelector('[data-dns-result]'),
    html` ${fieldRow(phrase('dns.record_name'), name, 'name')}
      <small
        >${!name ? phrase('dns.zone_bad') : name === '@' ? phrase('dns.apex') : v.zone.value ? phrase('dns.part') : phrase('dns.fqdn')}</small
      >
      ${fieldRow(ip ? phrase('dns.kind', { kind: ip.includes(':') ? 'AAAA' : 'A' }) : phrase('dns.value'), ip, 'value')}
      ${v.target.value && !ip ? html`<small class="bad">${phrase('dns.ip')}</small>` : ''}
      <small
        >${ip && !v.manual && ip === r?.expected ? phrase('dns.interface') : ip ? phrase('dns.comparison') : ''}</small
      >
      <div class="box col tight break">
        <b>${phrase('dns.answer')}</b>
        <small
          >${r ? dateAndSource(r) : v.loading ? phrase('release.checking') : phrase('dns.unavailable')}</small
        >
        <span>A · ${r?.a?.join(', ') || '—'}</span><span>AAAA · ${r?.aaaa?.join(', ') || '—'}</span>
        <small class="${mode === 'match' ? 'good' : 'gold'}">${notes[mode]}</small>
      </div>
      <div class="col tight">
        <span
          >${phrase('dns.published')}
          ${r?.pending ? phrase('dns.pending') : route ? (r.external ? phrase('dns.external') : phrase('dns.on')) : r?.enabled === false ? phrase('dns.off') : phrase('dns.unconfirmed')}</span
        >
        <span>HTTP · ${live?.http_status || phrase('dns.no_reply')}</span>
        <span
          >TLS ·
          ${live?.tls ? phrase('dns.tls') : live?.failed ? phrase('dns.tls_failed') : phrase('dns.unchecked')}</span
        >
        ${live?.checked ? html`<small>${phrase('trigger.checked')} ${stamp(live.checked)}${live.local ? joinText(' · ', phrase('dns.local')) : live.connected ? ' · ' + live.connected : ''}</small>` : ''}
        ${
          open
            ? html`<a
                class="btn primary"
                href="https://${v.host}/"
                rel="noopener noreferrer"
                target="_blank"
                >${phrase('dns.visit')}</a
              >`
            : live?.failed
              ? html`<small>${phrase('dns.failed')}</small>`
              : live?.http_status >= 400
                ? html`<small>${phrase('dns.http')}</small>`
                : ''
        }
      </div>`,
  );
  v.root.querySelector('[data-action=dns-https]').disabled = !route || v.loading || v.probing;
}
const dateAndSource = (r) =>
  joinText(stamp(r.observed), ' · ', displayFields(r, 'resolver').resolver);
async function read(v) {
  const ticket = ++v.generation;
  v.loading = true;
  v.https = v.result = null;
  if (!v.manual) v.target.value = '';
  v.probing = false;
  render(v);
  const data = await call(
    'domain-dns',
    { domain: v.host, id: v.id, release: v.release },
    undefined,
    v.node,
  ).catch(() => null);
  if (!current(v) || ticket !== v.generation) return;
  v.loading = false;
  if (
    data?.domain === v.host &&
    data.id === v.id &&
    data.release === v.release &&
    Array.isArray(data.a) &&
    Array.isArray(data.aaaa)
  ) {
    v.result = data;
    if (data.external) v.proxy.checked = true;
    if (!v.manual && !v.proxy.checked && !v.external && typeof data.expected === 'string')
      v.target.value = ipLiteral(data.expected);
  }
  render(v);
}
const context = (b) => screens.get(b.closest('#dns-review'));
on('dns-refresh', (_, b) => read(context(b)));
on('dns-application', (id) => {
  close();
  go('project', id);
});
on('dns-https', async (_, b) => {
  const v = context(b),
    ticket = ++v.generation;
  v.probing = true;
  render(v);
  const reply = await mutate(
    'domain-check',
    { domain: v.host, id: v.id, release: v.release, report: true },
    v.node,
  ).catch(() => ({ failed: true }));
  if (!current(v) || ticket !== v.generation) return;
  v.probing = false;
  v.https = { ...reply, checked: Math.floor(Date.now() / 1000) };
  render(v);
});
on('copy-dns', async (which, b) => {
  const v = context(b);
  const value = which === 'name' ? providerName(v.host, v.zone.value) : ipLiteral(v.target.value);
  if (!value || !current(v)) return;
  if (!navigator.clipboard) throw new MessageError(phrase('dns.select'));
  await navigator.clipboard.writeText(value);
  toast(phrase('dns.copied'));
});
