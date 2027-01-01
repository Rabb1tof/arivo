import { phrase, setText, MessageError, currentLocale } from './language.js';
import { number } from './format.js';
// Ask for a point-in-time snapshot. The live log window is deliberately
// shorter and may be filtered, paused, or missing earlier chunks.
import { $, html, dialog, form, select, on, onForm, toast, close } from './components.js';
import { state, call } from './client.js';
import { nodeName } from './targets.js';

const label = (target) =>
  target === 'server:journal'
    ? phrase('log.system')
    : target === 'panel:arivo'
      ? phrase('release.panel')
      : target.startsWith('build:')
        ? phrase('log.last_build', { instance: target.slice(6) })
        : target;
const choices = new WeakMap();

export function downloadDialog(targets, preferred = '', node = state.node, containers = {}) {
  const server = state.nodes.find((n) => n.id === node);
  if (!server?.local && /^0\.(0|1)\.|^0\.2\.0$/.test(server?.version))
    throw new MessageError(phrase('log.upgrade_export'));
  if (!targets.length) throw new MessageError(phrase('log.no_download'));
  const list = targets.map((t) => [t, label(t)]);
  if (list.length > 1 && list.length <= 20 && window.DecompressionStream)
    list.unshift(['', phrase('log.selected_all')]);
  dialog(
    phrase('services.download'),
    form(
      'download-logs',
      html`
        <small>${phrase('log.server', { server: nodeName(server) })}</small>
        ${list.length === 1 ? html`<strong class="break">${label(targets[0])}</strong>` : select('source', phrase('traffic.source'), list, preferred)}
        ${select(
          'lines',
          phrase('log.last_lines'),
          [500, 2000, 10000].map((n) => [n, number(n, 0)]),
          2000,
          '',
          phrase('log.export_help'),
        )}
        <div class="auth-hint">${phrase('log.private')}</div>
      `,
      phrase('log.download'),
    ),
  );
  choices.set($('#modal [data-form=download-logs]'), {
    targets,
    containers,
    node,
    host: server?.snapshot?.host?.name || node,
  });
}
on('download-source', (id, b) =>
  downloadDialog([id], '', state.node, {
    [id]: b.closest('[data-container]')?.dataset.container || undefined,
  }),
);
onForm('download-logs', async (data, f) => {
  const { node, host, targets, containers } = choices.get(f);
  const selected = data.source ? [data.source] : targets;
  if (!selected.every((t) => targets.includes(t))) throw new MessageError(phrase('log.choose'));
  const submit = f.querySelector('button[type=submit]');
  submit.disabled = true;
  setText(submit, phrase('log.preparing'));
  try {
    // Freeze section labels when the download starts. A language change
    // during the second response must not mix languages in one export.
    const language = currentLocale();
    const headings = selected.map((t) => String(label(t)));
    const parts = [];
    let truncated = false;
    const gzip = !window.DecompressionStream;
    for (const [index, target] of selected.entries()) {
      const api =
        target.startsWith('systemd:') || target.startsWith('docker:')
          ? 'service-log-export'
          : 'log-export';
      const result = await call(
        api,
        {
          target,
          lines: Number(data.lines),
          container: target.startsWith('docker:') ? containers[target] : undefined,
        },
        undefined,
        node,
        false,
        language,
      );
      if (!f.isConnected) return;
      const bytes = Uint8Array.from(atob(result.gzip), (c) => c.charCodeAt(0));
      truncated ||= result.truncated;
      if (gzip) parts.push(bytes);
      else {
        if (selected.length > 1) parts.push('\n--- ' + headings[index] + ' ---\n');
        const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
        const reader = stream.getReader();
        let size = 0;
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          size += value.length;
          if (size > 4 * 1024 * 1024 + 256) {
            await reader.cancel();
            throw new MessageError(phrase('log.too_large'));
          }
          parts.push(value);
        }
      }
    }
    if (!f.isConnected) return;
    const blob = new Blob(parts, { type: gzip ? 'application/gzip' : 'text/plain;charset=utf-8' });
    const link = document.createElement('a');
    link.href = URL.createObjectURL(blob);
    const name = selected.length === 1 ? selected[0] : 'project';
    link.download =
      ('arivo-' + host + '-' + name + '-' + new Date().toISOString().slice(0, 19)).replace(
        /[^a-z0-9._-]/gi,
        '-',
      ) +
      '.log' +
      (gzip ? '.gz' : '');
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 3000);
    close();
    toast(truncated ? phrase('log.tail') : phrase('log.ready'));
  } finally {
    submit.disabled = false;
    setText(submit, phrase('log.download'));
  }
});
