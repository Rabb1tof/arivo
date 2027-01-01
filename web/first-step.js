import { phrase, MessageError, joinText } from './language.js';
import { listText } from './format.js';
import { html, button, on, dialog, field, toast, $ } from './components.js';
import { state, call } from './client.js';
import { instanceState } from './instance-state.js';
import { clientButton } from './client-access.js';
import { openDns } from './dns-check.js';
import { readCatalog } from './catalog.js';
import { serverTitle } from './sources.js';
import { unavailable } from './targets.js';

const instructions = {
  gitea: phrase('first.gitea'),
  wordpress: phrase('first.wordpress'),
  n8n: phrase('first.n8n'),
  immich: phrase('first.immich'),
  'open-webui': phrase('first.open_webui'),
  'uptime-kuma': phrase('first.kuma'),
  'it-tools': phrase('first.it_tools'),
  postgres: phrase('first.postgres'),
  mariadb: phrase('first.mariadb'),
  redis: phrase('first.redis'),
  'wg-easy': phrase('first.wireguard'),
  amneziawg: phrase('first.awg'),
  '3x-ui': phrase('first.xui'),
  'adguard-home': phrase('first.adguard'),
  nextcloud: phrase('first.nextcloud'),
  filebrowser: phrase('first.files'),
  outline: phrase('first.outline'),
  headscale: phrase('first.headscale'),
  telemt: phrase('first.telemt'),
  gost: phrase('first.gost'),
  vaultwarden: phrase('first.vaultwarden'),
  umami: phrase('first.umami'),
  plainstats: phrase('first.plainstats'),
  adminer: phrase('first.adminer'),
};
const databases = new Set(['postgres', 'mariadb', 'redis']);
const browsers = new Set([
  'wordpress',
  'n8n',
  'nextcloud',
  'vaultwarden',
  'uptime-kuma',
  'umami',
  'gitea',
  'it-tools',
  'immich',
  'filebrowser',
  'open-webui',
  'plainstats',
  'adminer',
  '3x-ui',
  'wg-easy',
  'amneziawg',
  'adguard-home',
]);
export async function installedDetails(p, signal) {
  if (state.accessVersion < 7 || !p.template || (state.member && state.access?.role !== 'owner'))
    return null;
  const view = await call('installed-recipe', { id: p.id }, signal, state.node).catch(() => null);
  return view?.id === p.template &&
    p.template_hash &&
    view.hash === p.template_hash &&
    view.release === p.runtime.release
    ? view
    : null;
}

export function firstStep(p, meta, busy) {
  if (
    state.accessVersion < 7 ||
    (state.member && state.access?.role !== 'owner') ||
    (!p.template &&
      p.port &&
      !p.variables?.some((k) => k === 'BOT_TOKEN' || k === 'TELEGRAM_BOT_TOKEN'))
  )
    return '';
  const status = instanceState(p),
    kind = p.template;
  const local = p.bind || p.local_port;
  const active = state.nodes.find((n) => n.id === state.node);
  const canEdit = !unavailable(active) && p.ports?.[0]?.host;
  let step = button('diagnose', p.port ? phrase('first.app') : phrase('first.process'), {
    id: p.id,
    symbol: 'monitor',
  });
  let note = instructions[kind] || (!kind ? phrase('first.worker') : phrase('first.first_owner'));
  if (busy || status !== 'running' || !active?.online) {
    note = busy
      ? phrase('first.wait')
      : status === 'stopped'
        ? phrase('first.stopped')
        : phrase('first.unconfirmed');
    step = button('reload-project', phrase('services.refresh'), { symbol: 'rotate' });
  } else if (['outline', 'headscale'].includes(kind)) {
    step = clientButton(p, phrase('first.clients')) || step;
  } else if (kind === 'telemt' || databases.has(kind)) {
    if (canEdit && (kind !== 'telemt' || p.ports?.[0]?.public))
      step = button('first-export', phrase('first.connect'), { id: kind });
    else note = joinText(note, ' ', phrase('first.unavailable'));
  } else if (browsers.has(kind) && kind !== 'adguard-home' && p.domains?.length) {
    step = button('first-publication', phrase('first.website'), { id: p.id });
  } else if (browsers.has(kind) && Number.isSafeInteger(local) && local > 0 && local <= 65535) {
    step = button('first-local', phrase('first.local'), { id: String(local) });
    note = joinText(note, ' ', phrase('first.server'));
  } else if (kind && (browsers.has(kind) || !instructions[kind])) {
    note = joinText(
      phrase('first.no_address'),
      instructions[kind] ? joinText(' ', instructions[kind]) : '',
    );
  }
  const volumes = meta?.data_volumes;
  return html`<section
    class="card pad col first-step"
    data-first-step
    data-release="${p.runtime.release}"
    data-domain="${p.domains?.[0] || ''}"
  >
    <div class="spread wrap">
      <h2>${phrase('first.title', { title: meta?.name || p.id })}</h2>
      <small>${serverTitle(state.node)}</small>
    </div>
    <div class="actions">${step}</div>
    <div>${note}</div>
    <details>
      <summary>${phrase('first.updates')}</summary>
      <div class="col tight break">
        <small
          >${volumes?.length ? phrase('first.volumes', { names: listText(volumes) }) : Array.isArray(volumes) ? phrase('first.no_volumes') : kind ? phrase('first.storage') : phrase('first.review_storage')}</small
        >
        <small
          >${meta?.version ? joinText(phrase('first.installed', { version: String(meta.version) }), ' ') : ''}${p.template_images?.enabled ? phrase('template_tag.inspect') : kind && kind !== 'plainstats' ? phrase('first.compare') : phrase('first.review')}
          ${phrase('first.no_restart')}</small
        >
        <small>${phrase('first.history')}</small>
      </div>
    </details>
  </section>`;
}
on('first-local', (port) => {
  const cmd = 'ssh -N -L 127.0.0.1:' + port + ':127.0.0.1:' + port + ' user@server';
  dialog(
    phrase('first.console', { server: serverTitle(state.node) }),
    html`<div class="col">
      <p>${phrase('first.tunnel')}</p>
      <code class="break">${cmd}</code>
      ${field('first_address', phrase('first.address'), 'http://127.0.0.1:' + port, { readonly: true })}
      ${button('copy-local-login', phrase('first.copy'))}
    </div>`,
  );
});
on('copy-local-login', async () => {
  const input = $('#modal [name=first_address]');
  input.select();
  if (!navigator.clipboard) throw new MessageError(phrase('first.manual'));
  await navigator.clipboard.writeText(input.value);
  toast(phrase('first.copied'));
});
on('first-export', (kind) => {
  const box = $('#view details[data-access="' + CSS.escape(kind) + '"]');
  if (!box) throw new MessageError(phrase('first.changed'));
  box.open = true;
  box.querySelector('[name=secret]').focus();
});
on('first-publication', async (id, b) => {
  const node = state.node;
  const [apps, book] = await Promise.all([
    call('projects', {}, undefined, node),
    readCatalog(undefined, node).catch(() => null),
  ]);
  if (!b.isConnected || state.node !== node) return;
  const app = apps.find((p) => p.id === id);
  const source = b.closest('[data-first-step]').dataset;
  if (
    !app?.domains?.[0] ||
    app.runtime.release !== source.release ||
    app.domains[0] !== source.domain ||
    instanceState(app) !== 'running'
  )
    throw new MessageError(phrase('first.stale'));
  return openDns(app, app.domains[0], book?.zones || []);
});
