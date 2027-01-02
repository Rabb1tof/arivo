// The original select remains the form control and the source of truth.
// Only the open list is drawn by Arivo, including inside modal dialogs.
import { searchKey } from './format.js';
import { html, paint, icon } from './components.js';

let active;
function dismiss(restore = true) {
  if (!active) return;
  const { select, list, abort } = active;
  active = null;
  abort.abort();
  list.remove();
  select.removeAttribute('aria-expanded');
  select.removeAttribute('aria-controls');
  if (restore && select.isConnected) {
    const box = select.getBoundingClientRect();
    select.focus({ preventScroll: box.top >= 0 && box.bottom <= innerHeight });
  }
}
function focusOption(index, scroll = true) {
  const { list, options } = active;
  if (!options[index] || options[index].disabled) return;
  list.children[active.index]?.classList.remove('focused');
  active.index = index;
  const current = list.children[index];
  current.classList.add('focused');
  list.setAttribute('aria-activedescendant', current.id);
  if (scroll) current.scrollIntoView({ block: 'nearest' });
}
function choose(index) {
  const { select, options } = active;
  const option = options[index];
  if (!option || option.disabled || option.hidden || select.options[option.index] !== option)
    return;
  dismiss();
  // Hidden native options have no row in this list. Use the actual DOM
  // index for the submitted value, including after reopening the menu.
  if (select.selectedIndex === option.index || !select.isConnected) return;
  select.selectedIndex = option.index;
  select.dispatchEvent(new Event('input', { bubbles: true }));
  select.dispatchEvent(new Event('change', { bubbles: true }));
}
function open(select) {
  dismiss(false);
  const options = Array.from(select.options).filter((o) => !o.hidden);
  const enabled = options.map((o, i) => (o.disabled ? -1 : i)).filter((i) => i >= 0);
  if (!enabled.length) return;
  const list = document.createElement('div');
  list.className = 'choice-list';
  list.id = 'arivo-choices';
  list.tabIndex = -1;
  list.setAttribute('role', 'listbox');
  list.setAttribute('aria-label', select.getAttribute('aria-label') || select.name);
  select.setAttribute('aria-expanded', 'true');
  select.setAttribute('aria-controls', list.id);
  paint(
    list,
    html`${options.map(
      (o, i) =>
        html`<div
          ${o.lang ? html`lang="${o.lang}" dir="${o.dir || 'auto'}"` : ''}
          id="choice-${i}"
          role="option"
          data-index="${i}"
          aria-disabled="${String(o.disabled)}"
          aria-selected="${String(o.selected)}"
        >
          ${o.dataset.connection ? html`<span class="break node-choice">${o.label}<small>${o.dataset.connection}</small></span>` : html`<span class="break">${o.label}</span>`}${o.selected ? icon('check', 16) : ''}
        </div>`,
    )}`,
  );
  if (list.showPopover) list.setAttribute('popover', 'manual');
  (select.closest('dialog') || document.body).append(list);
  list.showPopover?.();
  const box = select.getBoundingClientRect();
  const width = Math.min(
    innerWidth - 20,
    Math.max(box.width, Math.min(380, list.scrollWidth + 18)),
  );
  const above = box.top - 14,
    below = innerHeight - box.bottom - 14;
  const up = below < Math.min(250, list.scrollHeight) && above > below;
  list.style.width = width + 'px';
  list.style.left = Math.max(10, Math.min(box.left, innerWidth - width - 10)) + 'px';
  // The keyboard can reopen a still-focused select after it has scrolled off screen.
  const offset = Math.max(10, up ? innerHeight - box.top + 6 : box.bottom + 6);
  list.style.maxHeight = Math.max(44, Math.min(320, innerHeight - offset - 8)) + 'px';
  list.style[up ? 'bottom' : 'top'] = offset + 'px';
  const abort = new AbortController();
  active = { select, list, options, enabled, abort, prefix: '', typed: 0 };
  list.focus({ preventScroll: true });
  const selected = options.findIndex((o) => o.selected);
  focusOption(enabled.includes(selected) ? selected : enabled[0]);
  list.onpointermove = (e) => {
    const row = e.target.closest('[role=option]');
    if (row && e.pointerType !== 'touch') focusOption(Number(row.dataset.index), false);
  };
  list.onclick = (e) => {
    const row = e.target.closest('[role=option]');
    if (row) choose(Number(row.dataset.index));
  };
  const handlers = { signal: abort.signal, capture: true };
  window.addEventListener('resize', () => dismiss(false), handlers);
  document.addEventListener(
    'scroll',
    (e) => {
      if (!list.contains(e.target)) dismiss(false);
    },
    handlers,
  );
  document.addEventListener(
    'focusin',
    (e) => {
      if (!list.contains(e.target)) dismiss(false);
    },
    handlers,
  );
  const observer = new MutationObserver(() => {
    if (!select.isConnected || select.disabled) dismiss(false);
  });
  observer.observe(document.body, { childList: true, subtree: true });
  abort.signal.addEventListener('abort', () => observer.disconnect(), { once: true });
}
const eligible = (el) =>
  el instanceof HTMLSelectElement && !el.disabled && !el.multiple && el.size <= 1;
export function initChoices() {
  document.addEventListener(
    'pointerdown',
    (e) => {
      if (active?.list.contains(e.target)) return;
      if (eligible(e.target) && e.button === 0) {
        e.preventDefault();
        if (active?.select === e.target) dismiss();
        else open(e.target);
      } else dismiss(false);
    },
    true,
  );
  document.addEventListener(
    'keydown',
    (e) => {
      if (!active) {
        if (!eligible(e.target) || !['ArrowDown', 'ArrowUp', 'Enter', ' ', 'F4'].includes(e.key))
          return;
        e.preventDefault();
        open(e.target);
        return;
      }
      const { index, enabled, options } = active;
      if (e.key === 'Tab') {
        dismiss();
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      const pos = enabled.indexOf(index);
      if (e.key === 'Escape') dismiss();
      else if (e.key === 'Enter' || e.key === ' ') choose(index);
      else if (e.key === 'Home') focusOption(enabled[0]);
      else if (e.key === 'End') focusOption(enabled.at(-1));
      else if (e.key === 'ArrowDown' || e.key === 'ArrowUp')
        focusOption(
          enabled[(pos + (e.key === 'ArrowDown' ? 1 : -1) + enabled.length) % enabled.length],
        );
      else if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) {
        const now = performance.now();
        active.prefix = (now - active.typed < 750 ? active.prefix : '') + searchKey(e.key);
        active.typed = now;
        const match = enabled.find((i) =>
          searchKey(options[i].label).startsWith(searchKey(active.prefix)),
        );
        if (match !== undefined) focusOption(match);
      }
    },
    true,
  );
}
