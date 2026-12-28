// Isolate terminal output from panel markup. There is deliberately no shell
// history, clipboard bridge, clickable OSC link handler or reconnect replay.
import { $, html, dialog, button, on } from './components.js';
import { call, requestId } from './client.js';
import { current, open, requireHttps, step } from './ssh-screen.js';

let stylesheet;
function styles() {
  if (!stylesheet)
    stylesheet = new Promise((resolve, reject) => {
      const link = document.createElement('link');
      link.rel = 'stylesheet';
      link.href = '/vendor/xterm/terminal.css';
      link.onload = resolve;
      link.onerror = () => {
        link.remove();
        stylesheet = null;
        reject(Error('Не удалось загрузить оформление терминала. Попробуйте ещё раз.'));
      };
      document.head.append(link);
    });
  return stylesheet;
}

on('ssh-terminal', () => {
  const ctx = current();
  requireHttps();
  step(
    ctx,
    'Открыть терминал SSH',
    html`
      <p>
        Подключение к этому серверу от имени <b>${ctx.user}</b>. Введите пароль Linux только в
        приглашении OpenSSH. Ввод и вывод проходят через панель и не пишутся в её журнал.
      </p>
      <p>
        Подходит для обычной записи, созданной в Arivo, с разрешённым входом по паролю. При входе по
        ключу или с дополнительным фактором используйте свой SSH-клиент.
      </p>
      <small
        >Пять минут без ввода или 20 минут с начала работы закроют сеанс. Закрытие окна также
        прервёт работу. Сохраните изменения перед выходом.</small
      >
      <label class="row ssh-check"
        ><input type="checkbox" required name="confirmed" />Проверил пользователя и сервер</label
      >
    `,
    'Подключиться',
    async (d, f, status) => {
      if (!d.confirmed) return;
      status.textContent = 'Подготавливаем терминал…';
      const [{ Terminal }] = await Promise.all([import('./vendor/xterm/terminal.js'), styles()]);
      if (open(ctx, f)) await connect(ctx, Terminal);
    },
  );
});

async function connect(ctx, Terminal) {
  dialog(
    'SSH · ' + ctx.user + ' · ' + ctx.server,
    html`<div class="col" id="ssh-console">
      <div id="ssh-console-output" aria-label="Терминал SSH"></div>
      <div class="spread wrap">
        <small role="status">Подключаемся…</small>
        <div class="actions">
          <button type="button" class="btn" data-control="3">Ctrl+C</button>
          <button type="button" class="btn" data-control="9">Tab</button>
          <button type="button" class="btn" data-control="27">Esc</button>
          ${button('close', 'Завершить сеанс', { kind: 'danger' })}
        </div>
      </div>
    </div>`,
  );
  const el = $('#ssh-console'),
    modal = $('#modal'),
    output = $('#ssh-console-output');
  const status = el.querySelector('[role=status]');
  const session = requestId();
  const term = new Terminal({
    cursorBlink: true,
    allowTransparency: false,
    scrollback: 300,
    disableStdin: true,
    screenReaderMode: true,
    fontSize: 14,
    fontFamily: 'monospace',
    theme: { background: '#0f1117', foreground: '#e7edf7', cursor: '#fc9a66' },
    linkHandler: { activate: () => {} },
    logLevel: 'off',
  });
  // Never service remote clipboard, hyperlink or notification requests.
  for (const num of [8, 9, 52, 777]) term.parser.registerOscHandler(num, () => true);
  term.open(output);
  let live = true,
    opened = false,
    seq = 0,
    pending = '';
  const encoder = new TextEncoder();
  const controller = new AbortController();
  const visible = () => live && open(ctx, el);
  const fit = () => {
    if (!visible()) return;
    const screen = output.querySelector('.xterm-screen')?.getBoundingClientRect();
    if (!screen?.width || !screen.height) return;
    const cols = Math.max(
      20,
      Math.min(360, Math.floor(((output.clientWidth - 16) * term.cols) / screen.width)),
    );
    const rows = Math.max(
      4,
      Math.min(120, Math.floor(((output.clientHeight - 2) * term.rows) / screen.height)),
    );
    if (term.cols !== cols || term.rows !== rows) term.resize(cols, rows);
  };
  const observer = new ResizeObserver(fit);
  observer.observe(output);
  fit();
  const detach = () => {
    if (!live) return;
    live = false;
    pending = '';
    controller.abort();
    observer.disconnect();
    modal.removeEventListener('close', detach);
    ctx.signal.removeEventListener('abort', detach);
    window.removeEventListener('pagehide', detach);
    if (opened)
      void call('ssh-terminal-close', { session }, undefined, ctx.node, true).catch(() => {});
    term.dispose();
    el.querySelectorAll('[data-control]').forEach((b) => (b.disabled = true));
  };
  const end = (message) => {
    if (!live) return;
    status.textContent = message;
    el.querySelector('[data-action=close]').textContent = 'Закрыть';
    detach();
    output.replaceChildren();
    output.hidden = true;
  };
  modal.addEventListener('close', detach, { once: true });
  ctx.signal.addEventListener('abort', detach, { once: true });
  window.addEventListener('pagehide', detach, { once: true });
  const queue = (data) => {
    if (!visible() || !opened) return;
    if (encoder.encode(pending + data).length > 8192) {
      status.textContent = 'Слишком большой объём ввода. Вставляйте не более 8 КиБ за раз.';
      return;
    }
    pending += data;
  };
  term.onData(queue);
  el.querySelectorAll('[data-control]').forEach(
    (b) =>
      (b.onclick = () => {
        queue(String.fromCharCode(Number(b.dataset.control)));
        if (live) term.focus();
      }),
  );
  output.addEventListener(
    'paste',
    (e) => {
      if (/[\r\n]/.test(e.clipboardData?.getData('text') || '')) {
        e.preventDefault();
        e.stopImmediatePropagation();
        status.textContent =
          'Вставляйте по одной строке без переноса. Перед отправкой проверьте команду.';
      }
    },
    true,
  );
  const dimensions = () => ({ cols: term.cols, rows: term.rows });
  try {
    await call(
      'ssh-terminal-open',
      { session, user: ctx.user, uid: ctx.info.uid, confirm: true, ...dimensions() },
      undefined,
      ctx.node,
    );
    if (!visible()) {
      await call('ssh-terminal-close', { session }, undefined, ctx.node, true).catch(() => {});
      return;
    }
    opened = true;
    term.options.disableStdin = false;
    term.focus();
    status.textContent = 'Сеанс SSH · до 20 минут';
    while (visible()) {
      const input = btoa(String.fromCharCode(...encoder.encode(pending)));
      pending = '';
      const frame = await call(
        'ssh-terminal-io',
        { session, seq: seq++, input, ...dimensions() },
        controller.signal,
        ctx.node,
      );
      if (!visible()) return;
      if (frame.output)
        await new Promise((resolve) =>
          term.write(
            Uint8Array.from(atob(frame.output), (s) => s.charCodeAt(0)),
            resolve,
          ),
        );
      if (frame.closed) {
        end('Сеанс SSH завершён. Если вход не состоялся, проверьте правила и журнал SSH.');
        return;
      }
    }
  } catch (e) {
    if (live) end(e.message || 'Связь прервалась. Проверьте подключения перед повторным входом.');
  } finally {
    detach();
  }
}
