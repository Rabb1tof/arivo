import { number } from './format.js';
import { phrase, setText, MessageError, errorText } from './language.js';
import { $, html, paint, button, on, select, field, dialog, facts, bytes } from './components.js';
import { state, call, go } from './client.js';
import { hasGrant, explanation } from './access-rules.js';
import { accessIssue } from './server-access.js';

const upgrade = phrase('rotation.upgrade');
function supports(id) {
  if (id === 'local') return true;
  const version = state.nodes.find((n) => n.id === id)?.version || '';
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+[\w.-]+)?$/.exec(version);
  if (!match) return false;
  const [, major, minor, patch, pre] = match;
  return (
    +major > 0 ||
    +minor > 18 ||
    (+minor === 18 && (+patch > 0 || !pre || (/^rc\.\d+$/.test(pre) && +pre.slice(3) >= 2)))
  );
}

export function dockerStorage(targets) {
  const sources = targets.filter((t) => t.startsWith('docker:'));
  if (!sources.length) return '';
  return button('docker-storage', phrase('rotation.storage'), {
    id: sources.join('|'),
    symbol: 'disk',
  });
}

function panel(data, node) {
  const { driver, source, instance } = data;
  const here = state.nodes.find((n) => n.id === node);
  const rotating = ['json-file', 'local'].includes(driver);
  const controlled = ['arivo', 'compose'].includes(source) && !!instance;
  const owner = {
    arivo: phrase('rotation.arivo'),
    compose: phrase('rotation.compose'),
    'external-compose': phrase('rotation.external_compose'),
    external: phrase('rotation.external'),
    unverified: phrase('rotation.unverified'),
  }[source];
  const known = +data.size_bytes > 0 && +data.files > 0;
  return html`
    ${facts([
      ...(controlled ? [[phrase('common.instance'), instance]] : []),
      [phrase('rotation.managed_by'), owner || phrase('state.no_data')],
      [phrase('rotation.driver'), driver === 'other' ? phrase('rotation.other') : driver],
      ...(rotating
        ? [
            [
              phrase('rotation.size'),
              data.size_bytes ? bytes(data.size_bytes) : phrase('rotation.no_limit'),
            ],
            [
              phrase('rotation.files'),
              data.files ? number(data.files, 0) : phrase('rotation.unspecified'),
            ],
            ...(known ? [[phrase('rotation.estimate'), bytes(data.size_bytes * data.files)]] : []),
          ]
        : []),
    ])}
    ${
      driver === 'none'
        ? html`<p>${phrase('rotation.none')}</p>`
        : driver === 'journald'
          ? html`<p>${phrase('rotation.journal')}</p>
              ${here?.control === false ? '' : html`<div>${button('go', phrase('navigation.disks'), { id: 'cleanup', symbol: 'disk' })}</div>`}`
          : !rotating
            ? html`<p>${phrase('rotation.collector')}</p>`
            : known
              ? html`<small>${phrase('rotation.limits')}</small>`
              : html`<small>${phrase('rotation.no_limits')}</small>`
    }
    ${
      source === 'compose'
        ? html`<p>${phrase('rotation.compose_source', { setting: 'logging' })}</p>`
        : source === 'external-compose'
          ? html`<p>${phrase('rotation.external_source', { setting: 'logging' })}</p>`
          : source === 'external'
            ? html`<p>${phrase('rotation.external_owner', { flag: '--log-opt' })}</p>`
            : source === 'unverified'
              ? html`<p>${phrase('rotation.check')}</p>`
              : ''
    }
    <small>${phrase('rotation.manual_warning')}</small>
    ${here?.control === false ? html`<small>${phrase('rotation.observer')}</small>` : controlled ? html`<div>${button('edit-log-rotation', source === 'compose' ? phrase('rotation.launch_settings') : phrase('rotation.configure'), { id: instance, symbol: 'settings' })}</div>` : ''}
  `;
}

on('edit-log-rotation', (id) => go('edit-project', id, 'logs'));
on('docker-storage', (value) => {
  const node = state.node;
  const targets = value.split('|');
  dialog(
    phrase('rotation.docker'),
    html`<div class="col">
      ${
        targets.length > 1
          ? select(
              'log-container',
              phrase('common.container'),
              targets.map((t) => [t, t.slice(7)]),
              targets[0],
            )
          : html`<b class="break">${targets[0].slice(7)}</b>`
      }
      <div data-log-limits class="col" role="status"></div>
    </div>`,
  );
  const slot = $('#modal [data-log-limits]');
  const container = $('#modal [name=log-container]');
  let query;
  const load = async () => {
    query?.abort();
    query = new AbortController();
    const { signal } = query;
    const id = container?.value || targets[0];
    const current = () =>
      !signal.aborted && node === state.node && slot.isConnected && slot.closest('dialog[open]');
    setText(slot, phrase('rotation.reading'));
    try {
      if (!supports(node)) throw new MessageError(upgrade);
      const here = state.nodes.find((n) => n.id === node);
      if (!hasGrant(here, 'app-logs'))
        throw new MessageError(
          explanation(accessIssue('app-logs', { node: here, control: false })),
        );
      const result = await call('docker-logs', { id }, signal, node);
      if (!current()) return;
      if (result.id !== id) throw new MessageError(phrase('rotation.changed'));
      paint(slot, panel(result, node));
    } catch (error) {
      if (current()) setText(slot, errorText(error));
    }
  };
  container?.addEventListener('change', load);
  void load();
});

export function rotationFields(p, open) {
  const limits = p.log_rotation || { size_mib: 10, files: 3 };
  return html`<details data-methods="docker compose" data-rotation ${open ? 'open' : ''}>
    <summary>${phrase('rotation.docker')}</summary>
    <div class="col mt">
      <div class="grid2">
        ${field('log_size_mib', phrase('rotation.size_mib'), limits.size_mib, { type: 'number', min: 1, max: 1024, step: 1, required: true })}
        ${field('log_files', phrase('rotation.file_count'), limits.files, { type: 'number', min: 1, max: 100, step: 1, required: true })}
      </div>
      <small data-rotation-hint></small>
      <small data-methods="compose">${phrase('rotation.priority', { setting: 'logging' })}</small>
      <small>${phrase('rotation.warning')}</small>
    </div>
  </details>`;
}

export function syncRotation(form, method) {
  for (const input of form.querySelectorAll('[data-rotation] input'))
    input.disabled = method === 'systemd';
  const size = +form.elements.log_size_mib.value;
  const files = +form.elements.log_files.value;
  const target = form.elements.destination?.value || state.node;
  const hint = form.querySelector('[data-rotation-hint]');
  setText(
    hint,
    !supports(target)
      ? upgrade
      : size && files
        ? phrase('rotation.by_container', { size: bytes(size * files * 1024 ** 2) })
        : phrase('rotation.enter'),
  );
}

export function rotation(form, method, data) {
  if (method === 'systemd') return {};
  const size_mib = Number(data.log_size_mib),
    files = Number(data.log_files);
  if (!form.originalBinding?.log_rotation && size_mib === 10 && files === 3) return {};
  const targets = [
    form.elements.destination?.value || state.node,
    ...new FormData(form).getAll('additional'),
  ];
  if (targets.some((id) => !supports(id))) throw new MessageError(upgrade);
  return { log_rotation: { size_mib, files } };
}
