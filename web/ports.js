import {
  phrase,
  MessageError,
  translated,
  setText,
  joinText,
  displayFields,
  eventCaption,
  separateText,
} from './language.js';
import { searchKey } from './format.js';
import {
  $,
  html,
  help,
  paint,
  form,
  field,
  select,
  on,
  onChange,
  onForm,
  button,
  primary,
  iconButton,
  dialog,
  close,
  toast,
  empty,
  stamp,
  tabs,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { nodeName } from './targets.js';
import { dnsRules } from './network-templates.js';
import { accessIssue, accessNote } from './server-access.js';

const protocols = [
  ['tcp', 'TCP'],
  ['udp', 'UDP'],
];
const policies = [
  ['allow', phrase('action.allow')],
  ['deny', phrase('sshd.deny')],
  ['reject', phrase('ufw.reject')],
  ['limit', phrase('ufw.limit')],
];
const verdict = {
  allow: phrase('access.granted'),
  deny: phrase('sshd.forbidden'),
  reject: phrase('ufw.rejected'),
  limit: phrase('ufw.limited'),
  unknown: phrase('ufw.unknown'),
};
const proto = (value) => (value === 'any' ? phrase('ufw.both') : value.toUpperCase());
const family = (r) => (r.family ? 'IPv6' : 'IPv4');
const port = (r) => (r.port === 'any' ? phrase('ufw.any_port') : r.port.replaceAll(':', '-'));
const origin = (r) => (r.source.endsWith('/0') ? phrase('ufw.any_address') : r.source);
const labeled = (items, labels) =>
  items.map((original, i) => eventCaption({ presentation: labels?.[i] }) || original);
const notes = (row) =>
  labeled(row.warnings, row.warnings_labels).map(
    (text) => html`<small class="gold break">${text}</small>`,
  );
const color = (value) => (value === 'allow' ? 'good' : value === 'limit' ? 'gold' : 'bad');
let current;

function active() {
  if (!current || current.node !== state.node || state.route !== 'ports' || current.signal.aborted)
    throw new DOMException(translated('ufw.changed'), 'AbortError');
  return current;
}
function access(r) {
  return html`<span class="${color(r.policy)}">${verdict[r.policy] || r.policy}</span> ·
    ${origin(r)}
    ${r.source_port !== 'any' ? html` · ${phrase('ufw.from_port', { port: r.source_port })}` : ''}
    ${!r.destination.endsWith('/0') ? html` → ${r.destination}` : ''}
    ${r.direction.startsWith('in_') ? html` · ${r.direction.slice(3)}` : ''}`;
}
function detail(r) {
  const direction = r.direction.startsWith('route ')
    ? phrase('ufw.forwarded')
    : r.direction.startsWith('out')
      ? phrase('ufw.outbound')
      : phrase('ufw.inbound');
  return html`<div class="port-detail">
    <strong>${port(r)} · ${proto(r.protocol)} · ${family(r)}</strong>
    <div>${access(r)}</div>
    <small
      >${direction}${!r.direction.startsWith('in') && r.direction !== 'out' ? ' · ' + r.direction : ''}
      ${r.profile ? ' · ' + r.profile : ''}${r.source_profile ? ' · ' + r.source_profile : ''}${r.logging ? ' · ' + r.logging : ''}
      ${r.comment ? ' · ' + r.comment : ''}</small
    >
  </div>`;
}
function matchesPort(rule, value) {
  if (rule.port === 'any') return Number.isInteger(value) && value > 0 && value <= 65535;
  return rule.port.split(',').some((item) => {
    const [low, high = low] = item.split(':').map(Number);
    return value >= low && value <= high;
  });
}
function list(ctx, query) {
  const { data, mode, write } = ctx;
  const term = searchKey(query.trim());
  const matches = (text) => !term || searchKey(text).includes(term);
  const items = [];
  if (mode === 'rules') {
    for (const r of data.rules) {
      const affected = data.listeners.filter((l) => l.rules.includes(r.id));
      const names = new Set(
        affected.flatMap((l) => [l.container, l.service, l.process]).filter(Boolean),
      );
      if (r.protocol !== 'udp' && r.direction.startsWith('in')) {
        for (const [p, apps] of Object.entries(data.apps))
          if (matchesPort(r, +p)) for (const app of apps) names.add(app);
      }
      if (r.protocol !== 'tcp' && r.direction.startsWith('in')) {
        for (const [p, apps] of Object.entries(data.udp_apps || {}))
          if (matchesPort(r, +p)) for (const app of apps) names.add(app);
      }
      if (
        !matches(
          [
            port(r),
            r.protocol,
            r.source,
            r.destination,
            r.profile,
            r.comment,
            r.owner,
            r.policy,
            verdict[r.policy],
            ...names,
          ].join(' '),
        ) &&
        !matchesPort(r, Number(term))
      )
        continue;
      items.push(
        html`<article class="port-row">
          ${detail(r)}
          <div class="port-detail">
            <span>${r.owner}</span><small>${separateText([...names])}</small>
            ${r.family && !data.ipv6 ? html`<small>${phrase('ufw.ipv6_off')}</small>` : ''}
          </div>
          ${
            write && r.editable
              ? html`<div class="actions">
                  ${button('port-edit', phrase('action.edit'), { id: r.id, title: joinText(phrase('trigger.edit'), ' ', port(r), ' ', family(r)) })}
                  ${button('port-delete', phrase('action.delete'), { id: r.id, kind: 'danger', title: joinText(phrase('jobs.delete_rule'), ' ', port(r), ' ', family(r)) })}
                </div>`
              : write
                ? html`<small>${phrase('ufw.read_only')}</small>`
                : ''
          }
        </article>`,
      );
    }
    for (const raw of data.unknown)
      if (matches(raw))
        items.push(
          html`<div class="list-row break">
            ${raw}<small>${phrase('ufw.unrecognized')}</small>
          </div>`,
        );
  } else {
    for (const [index, l] of data.listeners.entries()) {
      if (ctx.pin) {
        const [hash, protocol, address, host, port] = ctx.pin;
        if (
          l.container_id !== hash ||
          l.protocol !== protocol ||
          l.address !== address ||
          l.port !== Number(host) ||
          l.target !== Number(port)
        )
          continue;
      }
      const rules = l.rules.map((id) => ctx.rules.get(id)).filter(Boolean);
      const apps = (l.protocol === 'tcp' ? data.apps : data.udp_apps)?.[l.port] || [];
      const owner = l.container
        ? 'Docker · ' + l.container + ' → ' + l.target
        : l.process || l.service || phrase('ufw.process');
      if (
        !matches(
          [
            l.port,
            l.protocol,
            l.address,
            owner,
            l.service,
            ...apps,
            ...rules.map((r) => r.source),
          ].join(' '),
        )
      )
        continue;
      items.push(
        html`<article class="port-row">
          <div class="port-detail">
            <strong>${l.port} · ${l.protocol.toUpperCase()}</strong>
            <span>${owner}</span>
            <small>${separateText([l.process && l.service, ...apps].filter(Boolean))}</small>
            <small
              >${family(l)} ·
              <code>${l.address}</code>${l.local ? joinText(' · ', phrase('ufw.local')) : ''}</small
            >
          </div>
          <div class="port-detail">
            ${l.container ? html`<small class="gold">${phrase('ufw.docker')}</small>` : ''}
            ${
              !data.active || data.reason
                ? html`<small>${phrase('ufw.unavailable')}</small>`
                : l.family && !data.ipv6
                  ? html`<small>${phrase('ufw.disabled')}</small>`
                  : rules.length
                    ? rules.map((r) => html`<div>${access(r)}<small>${r.owner}</small></div>`)
                    : html`<span
                        >${phrase('ufw.default_rule', { policy: verdict[data.default] || verdict.unknown })}</span
                      >`
            }
          </div>
          <div class="actions">
            ${l.protocol === 'tcp' && ctx.control ? button('incoming-port', phrase('navigation.requests'), { id: l.port }) : ''}
            ${write && (!l.family || data.ipv6) ? button('port-bind', phrase('ssh_key.configure'), { id: String(index), title: phrase('ufw.configure', { port: String(l.port), family: family(l) }) }) : ''}
          </div>
        </article>`,
      );
    }
  }
  return items.length
    ? html`<div>${items}</div>`
    : empty(
        term
          ? phrase('ufw.not_found')
          : mode === 'rules'
            ? phrase('ufw.no_rules')
            : phrase('ufw.no_ports'),
      );
}
function changeTab() {
  const ctx = active();
  paint(
    '#port-tabs',
    html`${tabs(
      phrase('ufw.tabs'),
      [
        ['listeners', phrase('ufw.listeners', { count: ctx.data.listeners.length })],
        ['rules', phrase('ufw.rules', { count: ctx.data.rules.length + ctx.data.unknown.length })],
      ],
      ctx.mode,
      'ports-tab',
    )}`,
  );
  paint('#port-rows', list(ctx, $('#port-query').value));
}
on('ports-tab', (id) => {
  active().mode = id;
  changeTab();
});
on('ports-reload', refresh);

function awaiting(ctx) {
  const pending = ctx.data.pending;
  if (!pending) return '';
  if (pending.kind !== 'ports') return html`<p class="gold">${phrase('ufw.proxy')}</p>`;
  return html`<section class="card pad col port-pending">
    <h2>${phrase('ufw.verification')}</h2>
    <div class="break">${displayFields(pending, 'summary').summary}</div>
    <p>${phrase('ufw.verify')}</p>
    <b id="port-deadline"></b>
    ${ctx.control ? html`<div class="actions">${button('ports-cancel', phrase('ufw.undo'))}${button('ports-confirm', phrase('ufw.confirm'), { kind: 'primary', symbol: 'check', disabled: !!ctx.limit })}</div>` : ''}
  </section>`;
}

export async function ports(signal) {
  const node = state.node,
    server = state.nodes.find((n) => n.id === node);
  const data = await call('ports', {}, signal, node);
  data.rules = data.rules.map((rule) => displayFields(rule, 'owner'));
  for (const [number, apps] of Object.entries(data.apps)) {
    if (data.app_labels?.[number]) data.apps[number] = labeled(apps, data.app_labels[number]);
  }
  const control = !!(server?.local || server?.control);
  const limit = accessIssue('firewall', { node: server });
  const previous = current?.node === node ? current : null;
  const pin =
    state.id.startsWith('docker:') && /^[a-f0-9]{64}~/.test(state.tab)
      ? state.tab.split('~')
      : null;
  const ctx = {
    node,
    signal,
    data,
    control,
    limit,
    write: control && !limit && data.active && !data.reason && !data.pending,
    name: nodeName(server),
    rules: new Map(data.rules.map((r) => [r.id, r])),
    pin,
    mode: pin ? 'listeners' : previous?.mode || 'listeners',
    query: pin ? pin[3] : previous?.query || '',
  };
  const outcome = data.outcome;
  let timer;
  return {
    view: html`${awaiting(ctx)}
      ${
        pin
          ? html`<div class="spread wrap">
                <b class="break">${state.id} · ${pin[2]} · ${pin[3]}/${pin[1]}</b
                >${button('docker-return', phrase('disk.back'))}
              </div>
              <small>${phrase('ufw.binding')}</small>`
          : ''
      }
      <section class="card pad col port-panel">
        <div class="spread wrap">
          <div class="port-detail">
            <div class="row">
              <h2>${data.active ? phrase('ufw.enabled') : phrase('ufw.firewall')}</h2>
              ${help(phrase('ufw.external'), phrase('ufw.help'))}
            </div>
            ${data.active && verdict[data.default] ? html`<small>${phrase('ufw.in_default', { policy: verdict[data.default] })} · ${data.ipv6 ? phrase('ufw.families') : 'IPv4'}</small>` : ''}
          </div>
          <div class="actions">
            ${iconButton('ports-reload', phrase('action.refresh'), 'rotate')}
            ${data.active && !data.reason ? button('port-check', phrase('ufw.check_ip')) : ''}
            ${ctx.write ? html`${button('port-deny', phrase('ufw.close'))}${primary('port-open', phrase('ufw.open'), 'plus')}` : ''}
          </div>
        </div>
        ${!control ? html`<b>${phrase('ufw.observe')}</b>` : ''}
        ${data.reason ? html`<p class="break">${ctx.name} · ${displayFields(data, 'reason').reason} ${phrase('ufw.admin')}</p>` : ''}
        ${data.pending || (data.active && !data.reason) ? accessNote(limit, { open: !!data.pending }) : ''}
        ${notes(data)} ${dnsRules(data.dns, control)}
        <div class="spread wrap">
          <div id="port-tabs"></div>
          <input
            type="search"
            aria-label="${phrase('ufw.search')}"
            id="port-query"
            placeholder="${phrase('ufw.query')}"
            value="${ctx.query}"
          />
        </div>
        <div id="port-rows"></div>
      </section>
      ${outcome?.kind === 'ports' ? html`<small class="break">${stamp(outcome.time)} · ${displayFields(outcome, 'summary').summary}</small>` : ''}`,
    mount() {
      current = ctx;
      changeTab();
      $('#port-query').oninput = (e) => {
        ctx.pin = null;
        ctx.query = e.target.value;
        paint('#port-rows', list(ctx, ctx.query));
      };
      if (data.pending?.kind === 'ports') {
        const deadline = Date.now() + 1000 * (data.pending.deadline - data.time);
        const tick = () => {
          const seconds = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
          setText(
            $('#port-deadline'),
            seconds ? phrase('ufw.countdown', { seconds }) : phrase('ufw.expired'),
          );
          const confirm = $('[data-action="ports-confirm"]');
          if (confirm) confirm.disabled = !seconds || !!ctx.limit;
          if (!seconds) clearInterval(timer);
        };
        timer = setInterval(tick, 1000);
        tick();
      }
    },
    dispose() {
      clearInterval(timer);
      ctx.review = null;
      ctx.rules.clear();
      current = { node, mode: ctx.mode, query: ctx.query, signal };
    },
  };
}

function editor(rule, policy = 'allow', binding) {
  const ctx = active();
  if (!ctx.write) return;
  const any = !rule || rule.source.endsWith('/0');
  dialog(
    rule ? phrase('trigger.edit') : policy === 'allow' ? phrase('ufw.open') : phrase('ufw.close'),
    form(
      'port-editor',
      html`
        <strong>${ctx.name}${rule ? ' · ' + family(rule) : ''}</strong>
        <div class="grid2">
          ${field('port', phrase('ufw.range'), rule ? rule.port.replaceAll(':', '-') : binding?.port || '', { required: true, maxLength: 96, placeholder: phrase('ufw.placeholder'), hint: rule ? phrase('ufw.single') : phrase('ufw.first') })}
          ${select('protocol', phrase('ufw.protocol'), [...protocols, ['both', phrase('ufw.both')]], rule?.protocol === 'any' ? 'both' : rule?.protocol || binding?.protocol || 'tcp')}
        </div>
        ${select('policy', phrase('common.action'), policies, rule?.policy || policy)}
        ${select(
          'scope',
          phrase('ufw.scope'),
          [
            [
              'any',
              rule
                ? phrase('ufw.family', { family: family(rule) })
                : ctx.data.ipv6
                  ? phrase('ufw.both_addresses')
                  : phrase('ufw.v4'),
            ],
            ['network', phrase('ufw.network')],
          ],
          any ? 'any' : 'network',
          'port-scope',
        )}
        <div id="port-network" ${any ? 'hidden' : ''}>
          ${field('source', phrase('ufw.source'), any ? '' : rule.source, { maxLength: 48, placeholder: phrase('ufw.source_hint') })}
        </div>
        ${rule ? html`<small class="break">${phrase('ufw.current')}</small>${detail(rule)}` : ''}
      `,
      phrase('unit.review'),
      rule?.id || '',
    ),
  );
}
onChange('port-scope', (scope) => {
  $('#port-network').hidden = scope === 'any';
});
on('port-open', () => editor());
on('port-deny', () => editor(null, 'deny'));
on('port-bind', (id) => {
  const ctx = active();
  const binding = ctx.data.listeners[Number(id)];
  if (!binding.rules.length) return editor(null, 'allow', binding);
  const match = ctx.rules.get(binding.rules[0]);
  // Never prefill unrestricted access over a manually restricted listener.
  if (
    binding.rules.length === 1 &&
    match?.editable &&
    match.port === String(binding.port) &&
    match.protocol === binding.protocol
  )
    return editor(match);
  ctx.mode = 'rules';
  ctx.query = String(binding.port);
  $('#port-query').value = ctx.query;
  changeTab();
  $('#port-tabs').scrollIntoView({ block: 'nearest' });
});
on('port-edit', (id) => editor(active().rules.get(id)));
on('port-delete', (id) => preview({ action: 'delete', rule: id }));
onForm('port-editor', ({ policy, port, protocol, scope, source }, form, rule) => {
  if (scope === 'network' && (!source.trim() || source.trim() === 'any'))
    throw new MessageError(phrase('ufw.cidr'));
  return preview(
    {
      action: rule ? 'edit' : 'add',
      rule,
      policy,
      port: port.trim(),
      protocol,
      source: scope === 'any' ? 'any' : source.trim(),
    },
    form,
  );
});

async function preview(change, formElement) {
  const ctx = active();
  if (!ctx.write) return;
  const plan = await mutate('ports-preview', { change }, ctx.node);
  if (ctx !== active() || (formElement && !formElement.isConnected)) return;
  ctx.review = { change, key: plan.key };
  dialog(
    phrase('dependency.review'),
    form(
      'port-apply',
      html`
        <strong>${ctx.name}</strong>
        ${plan.before ? html`<div class="port-detail"><small>${plan.after.length ? phrase('unit.current') : phrase('ufw.deleting')}</small>${detail(plan.before)}</div>` : ''}
        ${
          plan.after.length
            ? html`<div class="port-detail">
                <small>${plan.before ? phrase('ufw.after') : phrase('ufw.before')}</small
                >${plan.after.map(detail)}
              </div>`
            : html`<p>
                ${phrase('ufw.delete_effect', { policy: verdict[plan.default] || verdict.unknown })}
              </p>`
        }
        ${plan.affected.length ? html`<div class="port-detail"><b>${phrase('ufw.affected')}</b>${labeled(plan.affected, plan.affected_labels).map((item) => html`<small>${item}</small>`)}</div>` : ''}
        ${
          plan.overlap.length
            ? html`<details>
                <summary>${phrase('ufw.overlap', { count: plan.overlap.length })}</summary>
                ${labeled(plan.overlap, plan.overlap_labels).map((item) => html`<small class="break">${item}</small>`)}
              </details>`
            : ''
        }
        ${notes(plan)}
        <div class="port-warning">
          <b>${phrase('ufw.risk')}</b>
          <p>${phrase('ufw.recovery')}</p>
          <label class="row"
            ><input
              type="checkbox"
              name="acknowledged"
              required
              data-change="port-consent"
            />${phrase('ufw.consent')}</label
          >
        </div>
        <div class="actions end">
          ${button('close', phrase('action.cancel'))}<button
            id="port-commit"
            type="submit"
            class="btn primary"
            disabled
          >
            ${phrase('ufw.temporary')}
          </button>
        </div>
      `,
      '',
    ),
  );
}
onChange('port-consent', (_, el) => {
  $('#port-commit').disabled = !el.checked;
});
onForm('port-apply', async (data) => {
  const ctx = active();
  if (!ctx.write || !ctx.review || !data.acknowledged) return;
  try {
    await mutate('ports-apply', { ...ctx.review, acknowledged: true }, ctx.node);
  } catch (e) {
    if (e instanceof TypeError) throw new MessageError(phrase('ufw.lost'));
    throw e;
  }
  if (ctx !== active()) return;
  close();
  refresh();
});
async function finish(op) {
  const ctx = active();
  const ticket = ctx.data.pending?.ticket;
  if (!ticket || !ctx.control || (op === 'ports-confirm' && ctx.limit)) return;
  const fresh = await call('ports', {}, ctx.signal, ctx.node);
  if (ctx !== active() || fresh.pending?.ticket !== ticket || fresh.pending.kind !== 'ports')
    return refresh();
  if (op === 'ports-confirm' && (!fresh.active || fresh.reason))
    throw new MessageError(phrase('ufw.failed'));
  await mutate(op, { ticket }, ctx.node);
  if (ctx !== active()) return;
  toast(op === 'ports-confirm' ? phrase('alerts.saved') : phrase('ufw.restored'));
  refresh();
}
on('ports-confirm', () => finish('ports-confirm'));
on('ports-cancel', () => finish('ports-cancel'));
on('port-check', () =>
  dialog(
    phrase('ufw.check'),
    form(
      'port-check',
      html`
        ${field('source', phrase('ufw.client'), '', { required: true, placeholder: '192.0.2.7', maxLength: 45, hint: phrase('ufw.local_check') })}
        <div class="grid2">
          ${field('port', phrase('channel.port'), '', { type: 'number', min: 1, max: 65535, required: true })}${select('protocol', phrase('ufw.protocol'), protocols, 'tcp')}
        </div>
        ${field('destination', phrase('ssh.ip'), '', { maxLength: 45, hint: phrase('ufw.specific') })}
        <div class="port-detail" id="port-result" role="status"></div>
      `,
      phrase('action.check'),
    ),
  ),
);
onForm('port-check', async ({ source, port, protocol, destination }, form) => {
  const ctx = active();
  $('#port-result').replaceChildren();
  const check = {
    source: source.trim(),
    port: Number(port),
    protocol,
    destination: destination.trim() || null,
  };
  const result = await call('ports', { check }, ctx.signal, ctx.node);
  if (ctx !== active() || !form.isConnected) return;
  const rule = ctx.rules.get(result.rule);
  paint(
    '#port-result',
    html`<b>${verdict[result.decision] || verdict.unknown}</b>
      ${rule ? detail(rule) : !result.rule && result.decision !== 'unknown' ? html`<small>${phrase('ufw.default')}</small>` : ''}
      ${notes(result)}`,
  );
});
