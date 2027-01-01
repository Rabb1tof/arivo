import { I, $, esc } from './icons.js';
import {
  Phrase,
  materialize,
  setText,
  availableLocales,
  phrase,
  joinText,
  errorText,
} from './language.js';
export { $ };
export { number, bytes, stamp, shownStamp, duration } from './format.js';

// Only literals, other templates and the built-in icon library can add markup.
// Everything else, including log lines, hostnames and errors, is plain text.
class Fragment {
  constructor(parts, values = []) {
    this.parts = parts;
    this.values = values;
  }
  render(slot) {
    return this.parts.reduce((s, p, i) => s + p + interpolate(this.values[i], slot), '');
  }
  get content() {
    return this.render(esc);
  }
}
function interpolate(value, slot) {
  if (value instanceof Fragment) return value.render(slot);
  if (value instanceof Phrase) return slot(value);
  if (value == null || value === false) return '';
  if (Array.isArray(value)) return value.map((part) => interpolate(part, slot)).join('');
  return esc(value);
}
export function html(parts, ...values) {
  return new Fragment(parts, values);
}
export function paint(target, fragment) {
  const root = typeof target === 'string' ? $(target) : target;
  if (!root) return;
  if (tip && root.contains(tip.button)) hideHelp();
  if (!(fragment instanceof Fragment)) throw new TypeError('Expected an HTML template');
  const template = document.createElement('template');
  const svg = root.namespaceURI === 'http://www.w3.org/2000/svg';
  materialize(template, (slot) => {
    const rendered = fragment.render(slot);
    return svg ? '<svg>' + rendered + '</svg>' : rendered;
  });
  if (svg) root.replaceChildren(...template.content.firstElementChild.childNodes);
  else root.replaceChildren(template.content);
}
// Keep the original label in the document so a language change refreshes
// both the pending state and the label restored after the reply.
export function pendingContent(button, content) {
  const prior = document.createElement('span');
  prior.hidden = true;
  prior.append(...button.childNodes);
  paint(button, html`${content}`);
  button.append(prior);
  return () => {
    if (prior.parentNode === button) button.replaceChildren(...prior.childNodes);
  };
}
export function icon(name, size = 18) {
  if (!name) return '';
  if (!/^[a-zA-Z0-9]+$/.test(name) || !Number.isInteger(size)) throw new TypeError('Unknown icon');
  return new Fragment([I(name, size)]);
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
export const help = (text, label = phrase('action.hint')) =>
  text
    ? html`<button
        type="button"
        class="contextHelp"
        aria-label="${label}"
        data-action="help"
        data-id="${text}"
      >
        ?
      </button>`
    : '';
// A tap on help must never activate the adjacent form control.
function withHint(control, hint, label) {
  return hint
    ? html`<div class="field-help">
        ${control}${help(hint, (typeof label === 'string' || label instanceof Phrase) && label ? joinText(phrase('action.hint'), ' · ', label) : undefined)}
      </div>`
    : control;
}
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
export const status = (ok, on = phrase('status.running'), off = phrase('status.stopped')) =>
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
  return withHint(
    html`<label class="field"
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
    </label>`,
    hint,
    label,
  );
}
export const area = (name, label, value = '', placeholder = '', rows = 4, hint = '') =>
  withHint(
    html`<label class="field"
      ><span>${label}</span
      ><textarea
        spellcheck="false"
        name="${name}"
        rows="${rows}"
        maxlength="16384"
        placeholder="${placeholder}"
      >
${value}</textarea>
    </label>`,
    hint,
    label,
  );
export function select(name, label, options, selected, change = '', hint = '') {
  return withHint(
    html`<label class="field"
      >${hint ? html`<span>${label}</span>` : label}<select
        name="${name}"
        data-change="${change}"
        aria-label="${label || name}"
      >
        ${options.map(([value, caption]) => html`<option value="${value}" ${String(value) === String(selected) ? 'selected' : ''}>${caption}</option>`)}
      </select></label
    >`,
    hint,
    label,
  );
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
export function tabs(label, options, current, action = 'go', group = '') {
  return html`<nav class="switchView" data-tabs="${group}" aria-label="${label}">
    ${options.map(([id, text]) => html`<button type="button" data-action="${action}" data-id="${id}" aria-pressed="${String(id === current)}">${text}</button>`)}
  </nav>`;
}
export const form = (name, body, buttonText = phrase('action.save'), id = '') =>
  html`<form class="col" data-form="${name}" data-id="${id}">
    ${body}
    <div class="error" role="alert"></div>
    ${buttonText ? html`<div class="actions end">${submit(buttonText)}</div>` : ''}
  </form>`;
let toastTimer;
export function toast(text) {
  const box = $('#toast');
  clearTimeout(toastTimer);
  setText(box, text);
  box.classList.remove('above-focus');
  box.classList.add('show', 'visible');
  const focus = document.activeElement;
  if (focus && focus !== document.body && focus.matches(':focus-visible')) {
    const bounds = focus.getBoundingClientRect();
    const notice = box.getBoundingClientRect();
    if (
      bounds.bottom + 5 > notice.top &&
      bounds.left < notice.right &&
      bounds.right > notice.left
    ) {
      // Prefer the side with room for the whole message and the focus ring.
      if (bounds.top > innerHeight - bounds.bottom) box.classList.add('above-focus');
    }
  }
  toastTimer = setTimeout(() => box.classList.remove('show', 'visible'), 4400);
}
export function dialogLanguageButton() {
  return availableLocales('panel').length > 1 && !document.body.classList.contains('first-run')
    ? html`<button
        type="button"
        class="btn ghost icon"
        data-action="dialog-language"
        aria-expanded="false"
        aria-label="${phrase('language.display')}"
        title="${phrase('language.display')}"
      >
        ${icon('language', 18)}
      </button>`
    : '';
}
export function dialog(title, content, hint = '') {
  const d = $('#modal');
  hideHelp();
  const dismiss = iconButton('close', phrase('action.close'), 'close', '', 'ghost');
  const languages = dialogLanguageButton();
  paint(
    d,
    html`<div class="spread mb">
        <h2 id="modal-title">${title}</h2>
        ${
          hint || languages
            ? html`<div class="modal-tools">${dismiss}${hint ? help(hint) : ''} ${languages}</div>`
            : dismiss
        }
      </div>
      ${languages ? html`<div data-dialog-languages hidden></div>` : ''} ${content}`,
  );
  if (d.querySelector('[data-language-picker]'))
    d.querySelector('[data-action="dialog-language"]')?.remove();
  // showModal focuses the first control only when opening a new dialog.
  if (d.open) d.querySelector('[data-action="close"]').focus({ preventScroll: true });
  else d.showModal();
  d.scrollTop = 0;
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
        ${button('close', phrase('action.cancel'))}${button('confirm', label, { kind })}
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
let tip, leaveTimer;
const hintSelector = '[data-action="help"],button[data-help]';

function hideHelp() {
  clearTimeout(leaveTimer);
  if (!tip) return;
  const { button, bubble, description } = tip;
  tip = null;
  if (description) button.setAttribute('aria-describedby', description);
  else button.removeAttribute('aria-describedby');
  bubble.remove();
}

function showHelp(button, pin = false) {
  clearTimeout(leaveTimer);
  if (tip?.button === button) {
    if (pin && tip.pinned) hideHelp();
    else if (pin) tip.pinned = true;
    return;
  }
  hideHelp();
  const bubble = document.createElement('div');
  bubble.id = 'arivo-tooltip';
  bubble.className = 'help-popup';
  bubble.setAttribute('role', 'tooltip');
  bubble.textContent = button.dataset.help || button.dataset.id;
  // Popovers escape scroll containers and stack above the active dialog.
  if (bubble.showPopover) bubble.setAttribute('popover', 'manual');
  (button.closest('dialog[open]') || document.body).append(bubble);
  bubble.showPopover?.();
  const description = button.getAttribute('aria-describedby');
  button.setAttribute('aria-describedby', [description, bubble.id].filter(Boolean).join(' '));
  tip = { button, bubble, description, pinned: pin };
  positionHelp();
}

function positionHelp() {
  if (!tip) return;
  const { button, bubble } = tip;
  const box = button.getBoundingClientRect();
  // A wrapped toggle label may be taller than its question mark.
  const row = button.parentElement;
  if (!row || !button.isConnected) return hideHelp();
  const line =
    row.matches('.row') && row.querySelector(':scope > label') ? row.getBoundingClientRect() : box;
  const view = window.visualViewport;
  const left = (view?.offsetLeft || 0) + 10,
    top = (view?.offsetTop || 0) + 10;
  const right = left + (view?.width || document.documentElement.clientWidth) - 20;
  const bottom = top + (view?.height || innerHeight) - 20;
  if (!box.width || box.bottom <= top - 10 || box.top >= bottom + 10) return hideHelp();
  bubble.style.maxWidth = 'min(23rem, ' + Math.max(1, right - left) + 'px)';
  bubble.style.maxHeight = 'none';
  const above = line.top - top - 6,
    below = bottom - line.bottom - 6;
  const up = below < bubble.offsetHeight && above > below;
  bubble.style.maxHeight = Math.max(1, up ? above : below) + 'px';
  const x = box.left + (box.width - bubble.offsetWidth) / 2;
  bubble.style.left = Math.max(left, Math.min(x, right - bubble.offsetWidth)) + 'px';
  bubble.style.top = (up ? line.top - 6 - bubble.offsetHeight : line.bottom + 6) + 'px';
}

function initHelp() {
  // Opening a dialog under a stationary mouse can emit pointerover.
  // Show help only on a real move, keyboard focus or an explicit tap.
  document.addEventListener('pointermove', (e) => {
    if (e.pointerType === 'touch') return;
    if (tip?.bubble.contains(e.target)) return clearTimeout(leaveTimer);
    const b = e.target.closest(hintSelector);
    if (b) showHelp(b);
  });
  document.addEventListener('pointerout', (e) => {
    if (
      !tip ||
      tip.pinned ||
      e.pointerType === 'touch' ||
      !(tip.button.contains(e.target) || tip.bubble.contains(e.target))
    )
      return;
    // Let the pointer cross the gap to a long, scrollable tooltip.
    clearTimeout(leaveTimer);
    leaveTimer = setTimeout(() => {
      if (tip && !tip.pinned && !tip.button.matches(':focus-visible')) hideHelp();
    }, 160);
  });
  document.addEventListener('focusin', (e) => {
    const b = e.target.closest(hintSelector);
    if (b) showHelp(b);
    else if (!tip?.bubble.contains(e.target)) hideHelp();
  });
  document.addEventListener('focusout', (e) => {
    if (tip?.button === e.target && !tip.pinned && !tip.bubble.matches(':hover')) hideHelp();
  });
  document.addEventListener(
    'pointerdown',
    (e) => {
      if (tip && !tip.button.contains(e.target) && !tip.bubble.contains(e.target)) hideHelp();
    },
    true,
  );
  document.addEventListener(
    'keydown',
    (e) => {
      if (tip && e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        hideHelp();
      }
    },
    true,
  );
  document.addEventListener(
    'scroll',
    (e) => {
      if (tip && e.target !== tip.bubble) positionHelp();
    },
    true,
  );
  document.addEventListener('close', hideHelp, true);
  for (const event of ['hashchange', 'refresh', 'signed-out', 'blur'])
    window.addEventListener(event, hideHelp);
  window.addEventListener('language-changed', () => {
    if (!tip) return;
    const { button, bubble } = tip;
    bubble.textContent = button.dataset.help || button.dataset.id;
    positionHelp();
  });
  window.addEventListener('resize', positionHelp);
  window.visualViewport?.addEventListener('resize', positionHelp);
}
// A native dialog reports backdrop clicks on the dialog itself. Compare
// both ends of a press so selecting text or dragging outside never cancels.
function backdrop(e) {
  const d = e.target;
  if (e.button !== 0 || !d.matches?.('dialog[open]')) return;
  const r = d.getBoundingClientRect();
  if (e.clientX < r.left || e.clientX >= r.right || e.clientY < r.top || e.clientY >= r.bottom)
    return d;
}
export function initActions() {
  initHelp();
  let pressed;
  document.addEventListener(
    'pointerdown',
    (e) => {
      pressed = backdrop(e)?.firstElementChild;
    },
    true,
  );
  document.addEventListener(
    'pointercancel',
    () => {
      pressed = undefined;
    },
    true,
  );
  document.addEventListener('click', (e) => {
    const d = backdrop(e);
    const start = pressed;
    pressed = undefined;
    if (!d || !start || start !== d.firstElementChild) return;
    if (d.requestClose) d.requestClose();
    else if (d.dispatchEvent(new Event('cancel', { cancelable: true }))) d.close();
  });
  async function invoke(fn, el, ...args) {
    if (!fn || el.dataset.pending) return;
    const message = el.querySelector('[role=alert]');
    if (message) message.textContent = '';
    el.dataset.pending = 'true';
    const announce = el.matches('button,form') && !el.hasAttribute('aria-busy');
    if (announce) el.setAttribute('aria-busy', 'true');
    try {
      await fn(...args);
    } catch (e) {
      if (e.name === 'AbortError') return;
      const label = errorText(e);
      if (message && el.isConnected) setText(message, label);
      else if (el.isConnected && $('#modal').open) {
        let box = $('#modal [role=alert]');
        if (!box) {
          box = document.createElement('div');
          box.className = 'error';
          box.setAttribute('role', 'alert');
          $('#modal').append(box);
        }
        setText(box, label);
      } else toast(label);
    } finally {
      delete el.dataset.pending;
      if (announce) el.removeAttribute('aria-busy');
    }
  }
  document.addEventListener('click', (e) => {
    if (e.target.closest('a[href]')) return;
    const hint = e.target.closest(hintSelector);
    if (hint) return showHelp(hint, true);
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
  on('confirm', async (_, button) => {
    if (confirmed) await confirmed();
    // A replacement dialog has a different button, even on the same page.
    if (button.isConnected) close();
  });
  $('#modal').addEventListener('close', () => {
    if ($('#modal').open) return;
    confirmed = undefined;
    $('#modal').replaceChildren();
  });
}
export const shortReference = (value) =>
  String(value ?? '').replace(/\b([0-9a-f]{12})(?:[0-9a-f]{28}|[0-9a-f]{52})\b/gi, '$1…');
export function reference(value) {
  const brief = shortReference(value);
  return value && brief !== String(value)
    ? html`<details class="revision-detail">
        <summary
          class="break"
          aria-label="${phrase('action.full_reference', { reference: brief })}"
        >
          ${brief}
        </summary>
        <code class="break">${value}</code>
      </details>`
    : value;
}
