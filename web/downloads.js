// Ask for a point-in-time snapshot. The live log window is deliberately
// shorter and may be filtered, paused, or missing earlier chunks.
import { $, html, dialog, form, select, on, onForm, toast, close } from './components.js';
import { state, call } from './client.js';
import { nodeName } from './targets.js';

const label = (target) =>
  target === 'server:journal'
    ? 'Системный журнал'
    : target === 'panel:arivo'
      ? 'Панель Arivo'
      : target.startsWith('build:')
        ? 'Последняя сборка · ' + target.slice(6)
        : target;
const choices = new WeakMap();

export function downloadDialog(targets, preferred = '', node = state.node, containers = {}) {
  const server = state.nodes.find((n) => n.id === node);
  if (!server?.local && /^0\.(0|1)\.|^0\.2\.0$/.test(server?.version))
    throw Error('Для выгрузки обновите агент до 0.2.1 или новее.');
  if (!targets.length) throw Error('Нет доступных источников.');
  const list = targets.map((t) => [t, label(t)]);
  if (list.length > 1 && list.length <= 20 && window.DecompressionStream)
    list.unshift(['', 'Все выбранные источники']);
  dialog(
    'Скачать логи',
    form(
      'download-logs',
      html`
        <small>Сервер · ${nodeName(server)}</small>
        ${list.length === 1 ? html`<strong class="break">${label(targets[0])}</strong>` : select('source', 'Источник', list, preferred)}
        ${select(
          'lines',
          'Последние строки',
          [
            [500, '500'],
            [2000, '2 000'],
            [10000, '10 000'],
          ],
          2000,
          '',
          'Файл содержит последние строки без фильтров экрана, до 4 МиБ на источник. Если начало не поместится, это будет отмечено в файле.',
        )}
        <div class="auth-hint">
          Проверьте содержимое перед отправкой. В журналах могут остаться адреса и секретные данные.
        </div>
      `,
      'Скачать файл',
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
  downloadDialog([id], '', state.node, { [id]: b.closest('[data-container]')?.dataset.container }),
);
onForm('download-logs', async (data, f) => {
  const { node, host, targets, containers } = choices.get(f);
  const selected = data.source ? [data.source] : targets;
  if (!selected.every((t) => targets.includes(t))) throw Error('Выберите источник из списка.');
  const submit = f.querySelector('button[type=submit]');
  submit.disabled = true;
  submit.textContent = 'Готовим файл…';
  try {
    const parts = [];
    let truncated = false;
    const gzip = !window.DecompressionStream;
    for (const target of selected) {
      const api =
        target.startsWith('systemd:') || target.startsWith('docker:')
          ? 'service-log-export'
          : 'log-export';
      const result = await call(
        api,
        { target, lines: Number(data.lines), container: containers[target] },
        undefined,
        node,
      );
      if (!f.isConnected) return;
      const bytes = Uint8Array.from(atob(result.gzip), (c) => c.charCodeAt(0));
      truncated ||= result.truncated;
      if (gzip) parts.push(bytes);
      else {
        if (selected.length > 1) parts.push('\n--- ' + label(target) + ' ---\n');
        const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
        const reader = stream.getReader();
        let size = 0;
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          size += value.length;
          if (size > 4 * 1024 * 1024 + 256) {
            await reader.cancel();
            throw Error('Слишком большой журнал.');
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
    toast(truncated ? 'Скачан конец журнала. Начало не поместилось.' : 'Файл журнала подготовлен');
  } finally {
    submit.disabled = false;
    submit.textContent = 'Скачать файл';
  }
});
