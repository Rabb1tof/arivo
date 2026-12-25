import { I, $, esc } from './icons.js';
export { $ };

// Only literals, other templates and the built-in icon library can add markup.
// Everything else, including log lines, hostnames and errors, is plain text.
class Fragment {
  constructor(value) {
    this.content = value;
  }
}
function interpolate(value) {
  if (value instanceof Fragment) return value.content;
  if (value == null || value === false) return '';
  if (Array.isArray(value)) return value.map(interpolate).join('');
  return esc(value);
}
export function html(parts, ...values) {
  return new Fragment(parts.reduce((s, p, i) => s + p + interpolate(values[i]), ''));
}
export function paint(target, fragment) {
  const root = typeof target === 'string' ? $(target) : target;
  if (!root) return;
  if (!(fragment instanceof Fragment)) throw new TypeError('Expected an HTML template');
  const template = document.createElement('template');
  if (root.namespaceURI === 'http://www.w3.org/2000/svg') {
    template.innerHTML = '<svg>' + fragment.content + '</svg>';
    root.replaceChildren(...template.content.firstElementChild.childNodes);
  } else {
    template.innerHTML = fragment.content;
    root.replaceChildren(template.content);
  }
}
export function icon(name, size = 18) {
  if (!name) return '';
  if (!/^[a-zA-Z0-9]+$/.test(name) || !Number.isInteger(size)) throw new TypeError('Unknown icon');
  return new Fragment(I(name, size));
}
export function button(
  action,
  label,
  { id = '', symbol, kind = '', disabled = false, title = label } = {},
) {
  return html`<button
    type="button"
    class="btn ${kind}"
    data-action="${action}"
    data-id="${id}"
    aria-label="${title}"
    ${disabled ? 'disabled' : ''}
  >
    ${icon(symbol, 17)}${label}
  </button>`;
}
export const primary = (action, label, symbol, id = '') =>
  button(action, label, { symbol, id, kind: 'primary' });
export const iconButton = (action, label, symbol, id = '', kind = 'icon') =>
  html`<button
    type="button"
    class="${kind}"
    title="${label}"
    aria-label="${label}"
    data-action="${action}"
    data-id="${id}"
  >
    ${icon(symbol, 19)}
  </button>`;
export const submit = (label, kind = 'primary') =>
  html`<button type="submit" class="btn ${kind}">${label}</button>`;
export const help = (text) =>
  text
    ? html`<button
        type="button"
        class="contextHelp"
        aria-label="Подсказка"
        data-action="help"
        data-id="${text}"
      >
        ?
      </button>`
    : '';
export const heading = (label, actions = '', hint = '') =>
  html`<div class="section-head">
    <div class="row">
      <h2>${label}</h2>
      ${help(hint)}
    </div>
    ${actions}
  </div>`;
export const card = (title, body, actions = '', hint = '') =>
  html`<section class="card pad col">${heading(title, actions, hint)}${body}</section>`;
export const empty = (text, action = '') =>
  html`<div class="empty">
    <p>${text}</p>
    ${action}
  </div>`;
export const status = (ok, on = 'Работает', off = 'Остановлен') =>
  html`<span class="status ${ok ? '' : 'off'}"><i class="dot"></i>${ok ? on : off}</span>`;
export const badge = (symbol = 'projects', co = 'blue') =>
  html`<span class="badge" style="--color:var(--${co})">${icon(symbol, 21)}</span>`;
export function field(
  name,
  label,
  value = '',
  {
    type = 'text',
    required = false,
    placeholder = '',
    min = '',
    max = '',
    step = '',
    maxLength = 512,
    autocomplete = 'off',
    pattern = '',
    hint = '',
    readonly = false,
  } = {},
) {
  return html`<label class="field"
    ><span>${label}</span>
    <input
      name="${name}"
      type="${type}"
      value="${value}"
      placeholder="${placeholder}"
      min="${min}"
      max="${max}"
      step="${step}"
      maxlength="${maxLength}"
      autocomplete="${autocomplete}"
      ${pattern ? html`pattern="${pattern}"` : ''}
      ${required ? 'required' : ''}
      ${readonly ? 'readonly' : ''}
    />
    ${hint ? html`<small>${hint}</small>` : ''}</label
  >`;
}
export const area = (name, label, value = '', placeholder = '', rows = 4) =>
  html`<label class="field"
    >${label}<textarea
      spellcheck="false"
      name="${name}"
      rows="${rows}"
      maxlength="16384"
      placeholder="${placeholder}"
    >
${value}</textarea>
  </label>`;
export function select(name, label, options, selected, change = '') {
  return html`<label class="field"
    >${label}<select name="${name}" data-change="${change}" aria-label="${label || name}">
      ${options.map(([value, caption]) => html`<option value="${value}" ${String(value) === String(selected) ? 'selected' : ''}>${caption}</option>`)}
    </select></label
  >`;
}
export function toggle(name, label, checked, change = '', id = '', disabled = false) {
  return html`<label class="row"
    ><input
      type="checkbox"
      class="switch"
      name="${name}"
      data-change="${change}"
      data-id="${id}"
      ${checked ? 'checked' : ''}
      ${disabled ? 'disabled' : ''}
    />${label}</label
  >`;
}
export const facts = (pairs) =>
  html`<dl>
    ${pairs.map(
      ([label, value]) =>
        html`<div>
          <dt>${label}</dt>
          <dd class="break">${value ?? '—'}</dd>
        </div>`,
    )}
  </dl>`;
export function segmented(label, action, options, selected, kind = '') {
  return html`<div class="seg ${kind}" aria-label="${label}">
    ${options.map(([id, text, sym]) => html`<button type="button" data-action="${action}" data-id="${id}" aria-pressed="${String(id === selected)}" class="${id === selected ? 'on' : ''}">${icon(sym, 15)}${text}</button>`)}
  </div>`;
}
export function tabs(label, options, current, action = 'go') {
  return html`<nav class="switchView" aria-label="${label}">
    ${options.map(([id, text]) => html`<button type="button" data-action="${action}" data-id="${id}" aria-pressed="${String(id === current)}">${text}</button>`)}
  </nav>`;
}
export const form = (name, body, buttonText = 'Сохранить', id = '') =>
  html`<form class="col" data-form="${name}" data-id="${id}">
    ${body}
    <div class="error" role="alert"></div>
    ${buttonText ? html`<div class="actions end">${submit(buttonText)}</div>` : ''}
  </form>`;
let toastTimer;
export function toast(text) {
  const box = $('#toast');
  clearTimeout(toastTimer);
  box.textContent = text;
  box.classList.add('show', 'visible');
  toastTimer = setTimeout(() => box.classList.remove('show', 'visible'), 4400);
}
export function dialog(title, content) {
  const d = $('#modal');
  paint(
    d,
    html`<div class="spread mb">
        <h2 id="modal-title">${title}</h2>
        ${iconButton('close', 'Закрыть', 'close', '', 'ghost')}
      </div>
      ${content}`,
  );
  if (!d.open) d.showModal();
}
export const close = () => $('#modal').close();
let confirmed;
export function confirmAction(title, message, label, execute, kind = 'danger') {
  confirmed = execute;
  dialog(
    title,
    html`<div class="col">
      <p>${message}</p>
      <div class="actions end">
        ${button('close', 'Отмена')}${button('confirm', label, { kind })}
      </div>
    </div>`,
  );
}
const commands = new Map(),
  forms = new Map(),
  changes = new Map();
export const on = (key, fn) => commands.set(key, fn);
export const onForm = (key, fn) => forms.set(key, fn);
export const onChange = (key, fn) => changes.set(key, fn);
export function initActions() {
  async function invoke(fn, el, ...args) {
    if (!fn || el.dataset.pending) return;
    const message = el.querySelector('[role=alert]');
    if (message) message.textContent = '';
    el.dataset.pending = 'true';
    try {
      await fn(...args);
    } catch (e) {
      if (e.name === 'AbortError') return;
      if (message && el.isConnected) message.textContent = e.message;
      else if ($('#modal').open) {
        let box = $('#modal [role=alert]');
        if (!box) {
          box = document.createElement('div');
          box.className = 'error';
          box.setAttribute('role', 'alert');
          $('#modal').append(box);
        }
        box.textContent = e.message;
      } else toast(e.message);
    } finally {
      delete el.dataset.pending;
    }
  }
  document.addEventListener('click', (e) => {
    if (e.target.closest('a[href]')) return;
    const b = e.target.closest('[data-action]');
    if (!b || b.disabled) return;
    invoke(commands.get(b.dataset.action), b, b.dataset.id, b, e);
  });
  document.addEventListener('submit', (e) => {
    e.preventDefault();
    const f = e.target;
    invoke(forms.get(f.dataset.form), f, Object.fromEntries(new FormData(f)), f, f.dataset.id);
  });
  document.addEventListener('change', (e) => {
    const el = e.target;
    if (el.dataset.change) invoke(changes.get(el.dataset.change), el, el.value, el, el.dataset.id);
  });
  on('close', close);
  on('confirm', async () => {
    if (confirmed) await confirmed();
    close();
  });
  on('help', (text) => {
    if ($('#modal').open) {
      const pop = document.createElement('dialog');
      pop.className = 'help-popup';
      paint(
        pop,
        html`<p>${text}</p>
          <div class="actions end mt">${button('close-help', 'Понятно')}</div>`,
      );
      document.body.append(pop);
      pop.addEventListener('close', () => pop.remove());
      pop.showModal();
    } else dialog('Подсказка', html`<p>${text}</p>`);
  });
  on('close-help', (_, el) => el.closest('dialog').close());
  $('#modal').addEventListener('close', () => {
    confirmed = undefined;
    $('#modal').replaceChildren();
  });
}
export function number(v, digits = 1) {
  return v == null || !Number.isFinite(Number(v))
    ? '—'
    : Number(v).toLocaleString('ru-RU', { maximumFractionDigits: digits });
}
export function bytes(n, digits = 1) {
  if (n == null) return '—';
  const i = Math.max(0, Math.min(4, Math.floor(Math.log(Math.abs(n) || 1) / Math.log(1024))));
  return number(n / 1024 ** i, digits) + ' ' + ['Б', 'КиБ', 'МиБ', 'ГиБ', 'ТиБ'][i];
}
export const stamp = (sec, full = true) =>
  new Date(sec * 1000).toLocaleString('ru-RU', {
    ...(full ? { day: '2-digit', month: 'short' } : {}),
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
export const duration = (seconds) =>
  [
    Math.floor(seconds / 86400) + ' д',
    Math.floor((seconds % 86400) / 3600) + ' ч',
    Math.floor((seconds % 3600) / 60) + ' мин',
  ]
    .filter((s, i) => !s.startsWith('0 ') || i === 2)
    .slice(0, 2)
    .join(' ');
