import { phrase, MessageError, joinText } from './language.js';
import { html, field, select, toggle, button, on, paint } from './components.js';

export function bindingLabel(p) {
  return joinText(
    p.public ? phrase('ufw.all_v4') : '127.0.0.1',
    ':',
    p.host,
    ' → ',
    p.target,
    '/',
    p.protocol.toUpperCase(),
  );
}

function row(p = {}) {
  const options = { type: 'number', required: true, min: 1, max: 65535 };
  return html`<div class="col container-binding">
    <div class="grid2">
      ${field('bind-host', phrase('ufw.host'), p.host, { ...options, min: 1024 })}
      ${field('bind-target', phrase('ufw.target'), p.target, options)}
    </div>
    <div class="row wrap">
      ${select(
        'bind-protocol',
        phrase('ufw.protocol'),
        [
          ['tcp', 'TCP'],
          ['udp', 'UDP'],
        ],
        p.protocol || 'tcp',
      )}
      ${toggle('bind-public', phrase('ufw.all_v4'), p.public)}
      ${button('remove-binding', phrase('batch.remove'), { title: phrase('ufw.remove') })}
    </div>
  </div>`;
}

export function containerPorts(ports = []) {
  return html`<details
    data-methods="docker compose"
    id="container-ports"
    ${ports.length ? 'open' : ''}
  >
    <summary>${phrase('ufw.direct')}</summary>
    <div class="col">
      <small>${phrase('ufw.warning')}</small>
      <div class="col" data-bindings>${ports.map(row)}</div>
      <div>${button('add-binding', phrase('ufw.add'), { symbol: 'plus' })}</div>
    </div>
  </details>`;
}

export function readPorts(f) {
  return Array.from(f.querySelectorAll('.container-binding'), (r) => ({
    host: Number(r.querySelector('[name=bind-host]').value),
    target: Number(r.querySelector('[name=bind-target]').value),
    protocol: r.querySelector('[name=bind-protocol]').value,
    public: r.querySelector('[name=bind-public]').checked,
  }));
}

on('add-binding', (_, b) => {
  const list = b.form.querySelector('[data-bindings]');
  if (list.children.length >= 16) throw new MessageError(phrase('ufw.maximum'));
  const fragment = document.createElement('div');
  paint(fragment, row());
  list.append(fragment.firstElementChild);
  const input = list.lastElementChild.querySelector('input');
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});
on('remove-binding', (_, b) => {
  const list = b.closest('[data-bindings]');
  b.closest('.container-binding').remove();
  list.dispatchEvent(new Event('input', { bubbles: true }));
});
