import { phrase, MessageError } from './language.js';
import {
  html,
  help,
  field,
  onChange,
  on,
  paint,
  button,
  iconButton,
  toggle,
} from './components.js';
import { state } from './client.js';
import { nameLimit, parseNames } from './catalog.js';
// Both the deploy form and the route dialog keep the first name as the
// canonical URL. Comma-separated input still works for pasted lists.
function aliasField(value, fixed) {
  return html`<div class="alias-row">
    ${field('alias', phrase('domain.alias'), value, { placeholder: 'www.example.org', maxLength: 253 })}
    <div class="actions">
      ${fixed ? '' : button('primary-name', phrase('domain.make_primary'), { kind: 'small' })}
      ${iconButton('drop-name', phrase('domain.remove_name'), 'close')}
    </div>
  </div>`;
}
export function domainEditor(name, names, redirect = false, external = false, rules = {}) {
  const fixed = name === 'host' && rules.fixed;
  const single = !!rules.single;
  const agent = state.nodes.find((n) => n.id === state.node);
  const oldAgent = state.node !== 'local' && /^0\.1\.[0-4](?:$|[-+])/.test(agent?.version);
  return html`<div
    class="domain-editor"
    data-fixed="${fixed ? 'yes' : ''}"
    data-single="${single ? 'yes' : ''}"
  >
    ${field(name, phrase('domain.primary'), names[0] || '', {
      placeholder: name === 'host' ? 'example.org' : phrase('domain.none'),
      required: name === 'host',
      readonly: fixed,
      hint: fixed ? phrase('domain.fixed') : single ? phrase('domain.headscale') : '',
    })}
    <div class="alias-fields">${names.slice(1).map((value) => aliasField(value, fixed))}</div>
    <div class="actions" ${single ? 'hidden' : ''}>
      ${button('add-name', phrase('domain.add'), { symbol: 'plus', disabled: names.length >= nameLimit })}
    </div>
    <div class="domain-redirect" ${names.length < 2 ? 'hidden' : ''}>
      ${
        oldAgent
          ? html`<small>${phrase('domain.old')}</small>`
          : external
            ? html`<small>${phrase('domain.external_redirect')}</small>`
            : html`<div class="row">
                ${toggle('redirect_aliases', phrase('domain.redirect'), redirect)}${help(phrase('domain.redirect_hint'), phrase('domain.redirect_help'))}
              </div>`
      }
    </div>
  </div>`;
}
function namesIn(root) {
  return Array.from(root.querySelectorAll('input[type=text]')).flatMap((input) =>
    input.value
      .split(',')
      .map((name) => name.trim().toLowerCase())
      .filter(Boolean),
  );
}
export function domainValues(f) {
  const root = f.querySelector('.domain-editor');
  const domains = namesIn(root).map((value) => {
    const names = parseNames(value);
    if (names.length !== 1) throw new MessageError(phrase('domain.separator'));
    return names[0];
  });
  if (root.dataset.single && domains.length > 1) throw new MessageError(phrase('domain.one_https'));
  if (new Set(domains).size !== domains.length) throw new MessageError(phrase('domain.duplicate'));
  if (domains.length > nameLimit) throw new MessageError(phrase('domain.max_domains'));
  if (domains.length && !root.querySelector('input').value.trim())
    throw new MessageError(phrase('domain.need_primary'));
  return {
    domains,
    redirect_aliases: domains.length > 1 && !!f.elements.redirect_aliases?.checked,
  };
}
function syncNames(root) {
  const inputs = root.querySelectorAll('input[type=text]');
  const multiple = !root.dataset.single && (inputs.length > 1 || namesIn(root).length > 1);
  root.querySelector('[data-action=add-name]').disabled = inputs.length >= nameLimit;
  root.querySelector('.domain-redirect').hidden = !multiple;
  if (!multiple && root.querySelector('.switch')) root.querySelector('.switch').checked = false;
  inputs[0].required =
    !!root.dataset.single || inputs[0].name === 'host' || namesIn(root).length > 0;
}
document.addEventListener('input', (e) => {
  const root = e.target.closest('.domain-editor');
  if (root) {
    syncNames(root);
    const error = root.closest('form[data-form=bind-domain]')?.querySelector('[role=alert]');
    if (error) error.textContent = '';
  }
});
function addAlias(root) {
  const row = document.createElement('div');
  paint(row, aliasField('', !!root.dataset.fixed));
  root.querySelector('.alias-fields').append(row.firstElementChild);
  syncNames(root);
  return root.querySelector('.alias-row:last-child input');
}
on('add-name', (_, b) => addAlias(b.closest('.domain-editor')).focus());
on('drop-name', (_, b) => {
  const root = b.closest('.domain-editor');
  b.closest('.alias-row').remove();
  root.querySelector('input').dispatchEvent(new Event('input', { bubbles: true }));
  root.querySelector('[data-action=add-name]').focus();
});
on('primary-name', (_, b) => {
  const first = b.closest('.domain-editor').querySelector('input');
  const alias = b.closest('.alias-row').querySelector('input');
  if (!alias.value.trim()) return alias.focus();
  [first.value, alias.value] = [alias.value.trim().toLowerCase(), first.value.trim().toLowerCase()];
  first.dispatchEvent(new Event('input', { bubbles: true }));
  first.focus();
});
onChange('use-saved-name', (name, el) => {
  if (!name) return;
  const form = el.form;
  const primary = form.elements.domain || form.elements.domains || form.elements.host;
  const root = form.querySelector('.domain-editor');
  el.value = '';
  el.dispatchEvent(new Event('change', { bubbles: true }));
  let input = primary;
  if (
    root &&
    !root.dataset.single &&
    primary.value.trim() &&
    (form.existing || primary.value !== primary.dataset.suggestion)
  ) {
    const names = namesIn(root);
    if (names.includes(name)) throw new MessageError(phrase('domain.taken'));
    if (names.length >= nameLimit) throw new MessageError(phrase('domain.max_domains'));
    input =
      Array.from(root.querySelectorAll('.alias-fields input')).find(
        (field) => !field.value.trim(),
      ) || addAlias(root);
  }
  input.value = name;
  delete input.dataset.suggestion;
  input.dispatchEvent(new Event('input', { bubbles: true }));
});
