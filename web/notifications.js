import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  icon,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  shownStamp,
  status,
  help,
} from './components.js';
import { state, panel, refresh, go } from './client.js';
import { periods } from './charts.js';
import { sourceManager } from './connections.js';
import { automationEntry } from './delegation.js';

import { phrase, joinText, availableLocales, prepareLanguage, formatMessage } from './language.js';

const names = {
  telegram: 'Telegram',
  discord: 'Discord',
  mail: phrase('channel.mail'),
  webhook: 'Webhook',
};
const visuals = {
  telegram: ['telegram', 'blue'],
  discord: ['discord', 'violet'],
  mail: ['mail', 'gold'],
  webhook: ['hook', 'green'],
};
const topics = {
  urgent: phrase('alerts.urgent'),
  load: phrase('navigation.load'),
  deploy: phrase('alerts.deploy'),
  updates: phrase('navigation.updates'),
  summary: phrase('alerts.summary'),
};
const channelHelp = {
  telegram: phrase('channel.telegram_help'),
  discord: phrase('channel.discord_help'),
  mail: phrase('channel.mail_help'),
  webhook: phrase('channel.webhook_help'),
};
const pad = (v) => String(v).padStart(2, '0');
let channels;
const drafts = new WeakMap();
let session = 0;
window.addEventListener('session-ended', () => {
  session++;
  channels = {};
});
const revision = (config) =>
  config.language_revision ? { language_revision: config.language_revision } : {};
function validTag(tag) {
  return typeof tag === 'string' && /^[a-zA-Z0-9-]{2,32}$/.test(tag) ? tag : 'und';
}
function nativeLanguage(id, tag = 'en') {
  const item = availableLocales(id).find((l) => l.tag === tag);
  return html`<bdi lang="${validTag(tag)}" dir="${item?.direction || 'auto'}"
    >${item?.nativeName || validTag(tag)}</bdi
  >`;
}
function languageInput(id, channel) {
  const zones = new Set([
    'UTC',
    Intl.DateTimeFormat().resolvedOptions().timeZone,
    'Europe/Moscow',
    channel.timezone,
    ...(Intl.supportedValuesOf?.('timeZone') || []),
  ]);
  return html`<div class="col message-choice">
    <label class="field"
      >${phrase('language.message')}
      <select
        name="message_language"
        aria-label="${phrase('language.message')}"
        data-change="message-language"
      >
        ${availableLocales(id).map((l) => html`<option lang="${l.tag}" dir="${l.direction}" value="${l.tag}" ${l.tag === (channel.language || 'en') ? 'selected' : ''}>${l.nativeName}</option>`)}
      </select>
    </label>
    ${select(
      'message_timezone',
      phrase('channel.zone'),
      [
        ['', phrase('channel.source_zone')],
        ...[...zones].filter(Boolean).map((zone) => [zone, zone]),
      ],
      channel.timezone || '',
      'message-language',
    )}
    <small>${phrase('channel.zone_scope')}</small>
    <div class="message-example">
      <small>${phrase('channel.unsaved')}</small>
      <div data-message-preview role="status" aria-live="polite"></div>
    </div>
  </div>`;
}
function exampleTime(view, zone) {
  const timeZone = zone || 'UTC';
  const formatter = new Intl.DateTimeFormat('en-GB', {
    timeZone,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
    timeZoneName: 'longOffset',
  });
  const data = Object.fromEntries(
    formatter.formatToParts(new Date()).map((p) => [p.type, p.value]),
  );
  const date = {
    year: data.year,
    month: data.month,
    day: data.day,
    clock: [data.hour, data.minute, data.second].join(':'),
  };
  if (timeZone === 'UTC') return formatMessage(view, 'server.ssh_watch.time', date);
  return formatMessage(view, 'server.report.zoned', {
    ...date,
    zone,
    offset: data.timeZoneName.replace(/^GMT/, '') || '+00:00',
  });
}
async function preview(target, id, tag, zone) {
  const generation = session;
  const node = state.node;
  const request = {};
  previews.set(target, request);
  const current = () =>
    generation === session &&
    state.node === node &&
    target.isConnected &&
    target.closest('dialog[open]') &&
    previews.get(target) === request;
  paint(target, html`${phrase('language.loading')}`);
  try {
    const view = await prepareLanguage(tag, id);
    if (!current()) return;
    const channel =
      id === 'mail'
        ? formatMessage(view, 'server.report.mail')
        : id === 'webhook'
          ? formatMessage(view, 'server.report.webhook')
          : names[id];
    const details = [
      formatMessage(view, 'delivery.channel', { value: channel }),
      formatMessage(view, 'delivery.when', { value: exampleTime(view, zone) }),
      '',
      formatMessage(view, 'delivery.check_hint'),
    ].join('\n');
    paint(
      target,
      html`<span class="message-sample" lang="${view.tag}" dir="${view.direction}">
        <b>${formatMessage(view, 'delivery.check')}</b>
        <span data-message-details>${details}</span>
      </span>`,
    );
  } catch {
    if (current()) paint(target, html`${phrase('channel.preview_failed')}`);
  }
}
const previews = new WeakMap();
onChange('message-language', (_, input) => {
  const f = input.form;
  void preview(
    f.querySelector('[data-message-preview]'),
    f.dataset.id,
    f.elements.message_language.value,
    f.elements.message_timezone.value,
  );
});

export async function integrations(signal) {
  const res = await panel('channels', { node: state.node }, signal);
  channels = res.channels;
  return {
    view: html` <section>
        ${heading(phrase('channel.list'), html`<small>${phrase('channel.connections', { count: Object.keys(channels).length, total: Object.keys(names).length })}</small>`)}
        <div class="connectorgrid">
          ${Object.entries(names).map(([id, name]) => {
            const enabled = channels[id]?.enabled;
            return html`<article class="card pad channel">
              <div class="spread wrap">
                <div class="row">
                  ${badge(...visuals[id])}
                  <h2>${name}</h2>
                  ${help(channelHelp[id], joinText(phrase('action.hint'), ' · ', name))}
                </div>
                ${status(enabled, phrase('channel.connected'), phrase('channel.disconnected'))}
              </div>
              ${enabled ? html`<small class="break" data-message-language="${id}">${phrase('language.message')} · ${nativeLanguage(id, channels[id].language)} · ${channels[id].timezone || phrase('channel.source_zone')}</small>` : ''}
              <div class="actions">
                ${button('channel', enabled ? phrase('channel.configure') : phrase('channel.connect'), { id, symbol: enabled ? 'settings' : 'plus' })}
                ${enabled ? button('test-channel', phrase('channel.test'), { id, symbol: 'check' }) : ''}
              </div>
            </article>`;
          })}
        </div>
      </section>
      <div class="card pad spread wrap">
        <h2>${phrase('channel.rules', { host: state.snapshot?.host?.name || state.node })}</h2>
        ${primary('go', phrase('channel.alerts'), 'alerts', 'alerts')}
      </div>
      ${sourceManager()}${automationEntry()}`,
  };
}
on('channel', (id) => {
  const c = channels[id] || {};
  dialog(
    names[id],
    form(
      'channel',
      html`
        ${id === 'telegram' ? field('address', phrase('channel.chat_id'), c.address, { required: true, placeholder: phrase('channel.numeric_id') }) : ''}
        ${
          id === 'mail'
            ? html` <div class="grid2">
                  ${field('server', phrase('channel.server'), c.server, { required: true })}${select(
                    'port',
                    phrase('channel.port'),
                    [
                      [465, '465 · TLS'],
                      [587, '587 · STARTTLS'],
                    ],
                    c.port || 465,
                  )}
                </div>
                ${field('user', phrase('auth.login_name'), c.user, { required: true })}
                ${field('from', phrase('channel.sender'), c.from, { type: 'email', required: true })}
                ${field('address', phrase('channel.recipient'), c.address, { type: 'email', required: true })}`
            : ''
        }
        ${field('secret', { telegram: phrase('channel.bot_token'), mail: phrase('auth.password'), discord: phrase('channel.webhook_url'), webhook: phrase('channel.url') }[id], '', { type: 'password', maxLength: 2048, autocomplete: 'new-password', required: !c.has_secret })}
        ${c.has_secret ? html`<small id="channel-keep-secret">${phrase('channel.keep_secret')}</small>` : ''}
        ${
          id === 'telegram'
            ? html`<div class="col telegram-settings">
                <div class="row">
                  ${toggle('delete_commands', phrase('channel.clean_commands'), c.delete_commands !== false)}
                  ${help(phrase('channel.clean_help'), phrase('channel.clean_title'))}
                </div>
                <div class="row">
                  ${toggle('charts', phrase('channel.charts'), !!c.charts)}
                  ${help(phrase('channel.telegram_charts_help'), phrase('channel.telegram_charts'))}
                </div>
              </div>`
            : ''
        }
        ${
          id === 'discord'
            ? html`<div class="col telegram-settings">
                <div class="row">
                  ${toggle('charts', phrase('channel.charts'), !!c.charts)}
                  ${help(phrase('channel.discord_charts_help'), phrase('channel.discord_charts'))}
                </div>
              </div>`
            : ''
        }
        ${
          ['telegram', 'discord'].includes(id)
            ? html`<div class="col">
                ${select(
                  'chart_hours',
                  id === 'telegram'
                    ? phrase('channel.chart_period')
                    : phrase('channel.report_period'),
                  periods.map(([seconds, title]) => [seconds / 3600, title]),
                  c.chart_hours || 6,
                  '',
                  phrase('channel.period_help'),
                )}
              </div>`
            : ''
        }
        ${languageInput(id, c)}
        ${c.enabled ? html`<div>${button('disconnect', phrase('channel.disconnect'), { kind: 'danger', id })}</div>` : ''}
      `,
      c.enabled ? phrase('action.save') : phrase('channel.connect'),
      id,
    ),
  );
  const editor = $('#modal [data-form="channel"]');
  if (c.has_secret) editor.elements.secret.setAttribute('aria-describedby', 'channel-keep-secret');
  drafts.set(editor, {
    original: c,
    baseline: fields(editor, id),
    session,
    node: state.node,
  });
  void preview(
    editor.querySelector('[data-message-preview]'),
    id,
    editor.elements.message_language.value,
    editor.elements.message_timezone.value,
  );
});

function fields(f, channel) {
  const config = Object.fromEntries(new FormData(f));
  delete config.message_language;
  delete config.message_timezone;
  config.enabled = true;
  config.port = Number(config.port || 0);
  if (channel === 'telegram') {
    config.delete_commands = f.elements.delete_commands.checked;
  }
  if (channel === 'telegram' || channel === 'discord') {
    config.charts = f.elements.charts.checked;
    config.chart_hours = Number(config.chart_hours);
  }
  return config;
}
onForm(
  'channel',
  async ({ message_language: language, message_timezone: timezone }, f, channel) => {
    const draft = drafts.get(f);
    if (!draft || draft.session !== session || draft.node !== state.node) return;
    const { original, baseline } = draft;
    const values = fields(f, channel);
    const changed = (key) => values[key] !== baseline[key];
    const preferencesOnly =
      original.enabled && original.language_revision && !Object.keys(values).some(changed);
    const newTarget =
      !original.enabled || ['address', 'secret', 'server', 'user', 'port'].some(changed);
    const zoneChanged = timezone !== (original.timezone || '');
    if (preferencesOnly && language === original.language && !zoneChanged) {
      close();
      return;
    }
    const config = preferencesOnly ? revision(original) : { ...values, ...revision(original) };
    // A temporarily unsupported preference can still be restored after an upgrade.
    if (newTarget || language !== (original.language || 'en')) config.language = language;
    if (zoneChanged || (newTarget && timezone)) config.timezone = timezone;
    await panel('channel-set', { channel, config });
    if (f.isConnected && draft.session === session && draft.node === state.node) {
      close();
      refresh();
    }
  },
);
on('disconnect', (channel, button) => {
  const draft = drafts.get(button.closest('form'));
  if (!draft || draft.session !== session || draft.node !== state.node) return;
  confirmAction(
    phrase('channel.disconnect_title', { name: names[channel] }),
    phrase('channel.disconnect_effect'),
    phrase('channel.disconnect'),
    async () => {
      if (draft.session !== session || draft.node !== state.node) return;
      await panel('channel-set', {
        channel,
        config: { enabled: false, ...revision(draft.original) },
      });
      refresh();
    },
  );
});
on('test-channel', (channel) => {
  const saved = channels[channel];
  if (!saved?.enabled) return;
  const node = state.node;
  const generation = session;
  confirmAction(
    phrase('channel.test_title', { name: names[channel] }),
    html`<span class="col break">
      <span
        >${phrase('channel.saved_target')} ·
        ${names[channel]}${saved.address ? html` · <bdi>${saved.address}</bdi>` : ''}</span
      >
      <span>${phrase('language.message')} · ${nativeLanguage(channel, saved.language)}</span>
      <span>${phrase('channel.zone')} · ${saved.timezone || phrase('channel.source_zone')}</span>
      <span data-message-preview role="status" aria-live="polite"></span>
    </span>`,
    phrase('channel.send'),
    async () => {
      if (generation !== session || state.node !== node) return;
      await panel('test-channel', { channel, node, ...revision(saved) });
      if (generation === session && state.node === node) go('deliveries');
    },
    'primary',
  );
  void preview($('#modal [data-message-preview]'), channel, saved.language || 'en', saved.timezone);
});
export async function deliveries(signal) {
  const items = await panel('deliveries', {}, signal);
  const labels = {
    waiting: phrase('delivery.waiting'),
    deferred: phrase('delivery.deferred'),
    sent: phrase('delivery.sent'),
    failed: phrase('state.failed'),
    cancelled: phrase('delivery.cancelled'),
  };
  return {
    view: html`${card(
      phrase('delivery.history'),
      items.length
        ? html`<div>
            ${items.map(
              (item) =>
                html`<div class="deliveryrow" data-delivery="${item.id}">
                  ${badge(...visuals[item.channel])}
                  <div class="grow break">
                    <div class="delivery-summary">
                      <b>${names[item.channel]}</b>
                      ${item.language ? html`<small>${phrase('language.message')} · ${nativeLanguage(item.channel, item.language)}</small>` : ''}
                    </div>
                    <small
                      >${phrase(item.state === 'sent' ? 'delivery.content' : item.state === 'waiting' || item.state === 'deferred' ? 'delivery.queued_text' : 'delivery.stored_text')}</small
                    >
                    <div class="delivery-verbatim" lang="${validTag(item.language)}" dir="auto">
                      ${
                        item.message.includes('\n')
                          ? html`<details class="delivery-body">
                              <summary>${item.message.split('\n')[0]}</summary>
                              <div>${item.message.slice(item.message.indexOf('\n') + 1)}</div>
                            </details>`
                          : html`<bdi>${item.message}</bdi>`
                      }
                    </div>
                    <div class="subtle">
                      ${shownStamp(item.ts)} · ${phrase('delivery.attempts', { count: item.tries })}
                    </div>
                  </div>
                  <span
                    class="${item.state === 'sent' ? 'good' : item.state === 'failed' ? 'bad' : 'muted'}"
                    >${labels[item.state]}</span
                  >
                  ${item.state === 'failed' ? button('retry-delivery', phrase('delivery.retry'), { id: item.channel + ':' + item.id }) : ''}
                </div>`,
            )}
          </div>`
        : empty(phrase('delivery.empty')),
      button('retry', phrase('action.refresh'), { symbol: 'rotate' }),
      phrase('delivery.explanation'),
    )}`,
  };
}
on('retry-delivery', async (key) => {
  const [channel, id] = key.split(':');
  await panel('retry-delivery', { id: Number(id), channel });
  refresh();
});
export async function alerts(signal) {
  const { channels, rules: r } = await panel('channels', { node: state.node }, signal);
  const active = Object.keys(channels);
  const thresholds = ['CPU', phrase('common.ram'), phrase('chart.disk')].map((name, i) =>
    field('value-' + i, phrase('alerts.percent', { metric: name }), r.thresholds[i], {
      type: 'number',
      min: 0,
      max: 100,
      required: true,
    }),
  );
  const route = ([topic, label]) =>
    html`<section class="col routeLine">
      <h3>${label}</h3>
      <div class="row wrap">
        ${active.map((k) => toggle(topic + '-' + k, names[k], (r.routes[topic] || []).includes(k), topic === 'summary' ? 'summary-route' : ''))}
      </div>
    </section>`;
  return {
    view: html`${heading(phrase('alerts.rules_for', { host: state.snapshot?.host.name || phrase('common.node') }))}
    ${form(
      'rules',
      html`<div class="split setup">
        <div class="col">
          ${card(
            phrase('alerts.thresholds'),
            html`<div class="grid2">
                ${thresholds}
                ${field('minutes', phrase('alerts.minutes'), r.minutes, { type: 'number', min: 1, max: 1440, required: true })}
              </div>
              ${field('traffic_gb', phrase('alerts.traffic'), r.traffic_gb, { type: 'number', min: 0, max: 1000000 })} `,
            '',
            phrase('alerts.threshold_help'),
          )}
          ${card(
            phrase('alerts.daily'),
            html`${toggle('daily', phrase('alerts.schedule'), r.daily, 'daily-toggle')}
              <small id="summary-reason" class="row"
                >${active.length ? phrase('alerts.no_destination') : phrase('alerts.no_channels')}
                ${help(active.length ? phrase('alerts.pick') : phrase('alerts.connect'), phrase('alerts.help'))}
              </small>
              ${field('at', phrase('alerts.time'), pad(r.hour) + ':' + pad(r.minute), { type: 'time', required: true })}`,
          )}
        </div>
        ${card(phrase('alerts.recipients'), active.length ? html`<div>${Object.entries(topics).map(route)}</div>` : empty(phrase('alerts.first'), button('go', phrase('channel.connect'), { id: 'integrations', symbol: 'plus' })))}
      </div>`,
      phrase('alerts.save'),
    )}`,
    mount: syncSchedule,
  };
}
function syncSchedule() {
  const form = $('[data-form=rules]');
  const enabled = !!form.querySelector('[data-change=summary-route]:checked');
  const toggle = form.elements.daily;
  toggle.disabled = !enabled;
  if (!enabled) toggle.checked = false;
  form.elements.at.disabled = !toggle.checked;
  $('#summary-reason').hidden = enabled;
}
onChange('summary-route', syncSchedule);
onChange('daily-toggle', syncSchedule);
onForm('rules', async (data, f) => {
  const [hour, minute] = f.elements.at.value.split(':').map(Number);
  const routes = Object.fromEntries(
    Object.keys(topics).map((t) => [t, Object.keys(names).filter((k) => data[t + '-' + k])]),
  );
  await panel('rules-set', {
    node: state.node,
    rules: {
      routes,
      thresholds: [0, 1, 2].map((i) => Number(data['value-' + i])),
      minutes: Number(data.minutes),
      traffic_gb: Number(data.traffic_gb),
      daily: !!data.daily,
      hour,
      minute,
    },
  });
  toast(phrase('alerts.saved'));
});
