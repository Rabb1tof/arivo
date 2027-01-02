import { phrase, translated, setText, separateText, MessageError, errorText } from './language.js';
// Isolate terminal output from panel markup. There is deliberately no shell
// history, clipboard bridge, clickable OSC link handler or reconnect replay.
import { $, html, dialog, button, on, select } from './components.js';
import { call, go, requestId } from './client.js';
import { current, open, secure, step, permitted, connection, sshBusy } from './ssh-screen.js';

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
        reject(new MessageError(phrase('terminal.styles')));
      };
      document.head.append(link);
    });
  return stylesheet;
}

function allowed(ctx) {
  if (!secure()) return phrase('terminal.https');
  if (!permitted(ctx, 'ssh-terminal'))
    return phrase('terminal.enable', { command: 'sudo arivo settings --enable ssh-terminal' });
  if (sshBusy(ctx))
    return (ctx.config?.protection_recovery && ctx.config.reason) || phrase('terminal.pending');
  return '';
}
on('ssh-terminal-picker', () => {
  const ctx = current();
  if (!ctx.owner) return;
  const reason = allowed(ctx);
  const candidates = ctx.directory.users.filter(
    (u) =>
      u.login &&
      u.uid >= 20000 &&
      u.uid < 60000 &&
      u.shell === '/bin/bash' &&
      !u.user.startsWith('arivo-'),
  );
  step(
    ctx,
    phrase('terminal.web'),
    html`
      <p>${phrase('terminal.requires')}</p>
      ${
        reason
          ? html`<p class="gold">${reason}</p>`
          : candidates.length
            ? select(
                'user',
                phrase('terminal.linux'),
                candidates.map((u) => [u.user, u.user]),
              )
            : html`<small>${phrase('terminal.empty')}</small>`
      }
      ${!reason && permitted(ctx, 'linux-users') ? html`<div>${button('ssh-create-linux', phrase('terminal.create'), { symbol: 'plus' })}</div>` : ''}
      ${!reason && candidates.length ? '' : button('close', phrase('action.close'))}
    `,
    !reason && candidates.length ? phrase('terminal.conditions') : '',
    (d) => {
      if (!reason && candidates.some((v) => v.user === d.user)) go('ssh-users', d.user, 'terminal');
    },
  );
});
function terminalHelp(ctx, reason, failed = false) {
  const settings = ctx.config?.settings;
  const account = ctx.config?.users?.find((v) => v.name === ctx.user);
  const canEdit = secure() && !sshBusy(ctx);
  const canPassword =
    canEdit &&
    ctx.info.terminal?.managed !== false &&
    permitted(ctx, 'ssh-password') &&
    permitted(ctx, 'linux-users');
  const policy =
    canEdit &&
    ctx.config?.editable &&
    account &&
    account.allowed &&
    !settings?.key_only &&
    !account.mfa &&
    !account.password;
  dialog(
    failed ? phrase('terminal.ended') : phrase('terminal.web'),
    html`<div class="col" data-terminal-help>
      <b class="break">${ctx.user} · ${ctx.server}</b>
      <p role="status" class="break">${reason}</p>
      <div class="actions">
        ${canPassword && ctx.info.terminal?.password === false ? button('ssh-password', phrase('terminal.password'), { kind: 'primary' }) : ''}
        ${policy ? button('ssh-user-policy', phrase('terminal.password_auth')) : ''}
        ${permitted(ctx, 'ssh-admin') ? button('ssh-diagnose', phrase('terminal.review'), { id: 'terminal' }) : ''}
        ${canEdit && ctx.info.terminal?.managed === false && permitted(ctx, 'linux-users') ? button('ssh-create-linux', phrase('terminal.create')) : ''}
      </div>
      <b>${phrase('terminal.client')}</b>
      <small>${phrase('terminal.key')}</small>
      ${connection(ctx)}
      <div class="actions">
        ${canEdit ? button('ssh-new-key', phrase('ssh.add_key'), { symbol: 'plus' }) : ''}
        ${button('close', phrase('action.close'))}
      </div>
    </div>`,
  );
}

export function terminal() {
  const ctx = current();
  if (!ctx.owner || !ctx.info) return;
  const account = ctx.config?.users?.find((a) => a.name === ctx.user);
  const hint = ctx.info.terminal;
  const problems = [];
  if (allowed(ctx)) problems.push(allowed(ctx));
  else if (
    hint?.managed === false ||
    ctx.info.uid < 20000 ||
    !ctx.info.login ||
    ctx.info.shell !== '/bin/bash'
  )
    problems.push(phrase('terminal.regular'));
  else {
    if (hint?.password === false) problems.push(phrase('terminal.no_password'));
    if (ctx.config?.settings?.key_only || account?.mfa) problems.push(phrase('terminal.second'));
    else if (account?.allowed === false) problems.push(phrase('terminal.restricted'));
    else if (account?.password === false) problems.push(phrase('terminal.disabled'));
  }
  if (problems.length) return terminalHelp(ctx, separateText(problems, ' '));
  step(
    ctx,
    phrase('terminal.open'),
    html`
      <p><b>${phrase('terminal.as_user', { user: ctx.user })}</b> ${phrase('terminal.prompt')}</p>
      <p>${phrase('terminal.use')}</p>
      <small>${phrase('terminal.timeout')}</small>
      <label class="row ssh-check"
        ><input type="checkbox" required name="confirmed" />${phrase('terminal.verified')}</label
      >
    `,
    phrase('terminal.connect'),
    async (d, f, status) => {
      if (!d.confirmed) return;
      setText(status, phrase('terminal.preparing'));
      const [{ Terminal }] = await Promise.all([import('./vendor/xterm/terminal.js'), styles()]);
      if (open(ctx, f)) await connect(ctx, Terminal);
    },
  );
}
on('ssh-terminal', terminal);

async function connect(ctx, Terminal) {
  dialog(
    'SSH · ' + ctx.user + ' · ' + ctx.server,
    html`<div class="col" id="ssh-console">
      <div id="ssh-console-output" aria-label="${phrase('grant.ssh_terminal')}"></div>
      <div class="spread wrap">
        <small role="status">${phrase('terminal.connecting')}</small>
        <div class="actions">
          <button type="button" class="btn" data-control="3">Ctrl+C</button>
          <button type="button" class="btn" data-control="9">Tab</button>
          <button type="button" class="btn" data-control="27">Esc</button>
          ${button('close', phrase('terminal.end'), { kind: 'danger' })}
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
  // xterm reads the prompt label only when the textarea is created.
  // Refresh it on the existing input without touching the terminal buffer.
  function labels() {
    const strings = Terminal.strings;
    strings.promptLabel = translated('terminal.input');
    strings.tooMuchOutput = translated('terminal.overflow');
    term.textarea?.setAttribute('aria-label', strings.promptLabel);
  }
  labels();
  term.open(output);
  let live = true,
    opened = false,
    seq = 0,
    pending = '';
  const encoder = new TextEncoder();
  const controller = new AbortController();
  window.addEventListener('language-changed', labels, { signal: controller.signal });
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
    const show = visible();
    detach();
    if (show) terminalHelp(ctx, message, opened);
  };
  modal.addEventListener('close', detach, { once: true });
  ctx.signal.addEventListener('abort', detach, { once: true });
  window.addEventListener('pagehide', detach, { once: true });
  const queue = (data) => {
    if (!visible() || !opened) return;
    if (encoder.encode(pending + data).length > 8192) {
      setText(status, phrase('terminal.size'));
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
        setText(status, phrase('terminal.paste'));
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
    setText(status, phrase('terminal.active'));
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
        end(phrase('terminal.closed'));
        return;
      }
    }
  } catch (e) {
    if (live) end(errorText(e) || phrase('terminal.lost'));
  } finally {
    detach();
  }
}
