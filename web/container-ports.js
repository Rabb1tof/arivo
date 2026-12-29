import { html, field, select, toggle, button, on, paint } from './components.js';

export function bindingLabel(p) {
  return (
    (p.public ? 'Все IPv4' : '127.0.0.1') +
    ':' +
    p.host +
    ' → ' +
    p.target +
    '/' +
    p.protocol.toUpperCase()
  );
}

function row(p = {}) {
  const options = { type: 'number', required: true, min: 1, max: 65535 };
  return html`<div class="col container-binding">
    <div class="grid2">
      ${field('bind-host', 'Порт сервера', p.host, { ...options, min: 1024 })}
      ${field('bind-target', 'Внутри контейнера', p.target, options)}
    </div>
    <div class="row wrap">
      ${select(
        'bind-protocol',
        'Протокол',
        [
          ['tcp', 'TCP'],
          ['udp', 'UDP'],
        ],
        p.protocol || 'tcp',
      )}
      ${toggle('bind-public', 'Все IPv4', p.public)}
      ${button('remove-binding', 'Убрать', { title: 'Убрать привязку порта' })}
    </div>
  </div>`;
}

export function containerPorts(ports = []) {
  return html`<details
    data-methods="docker compose"
    id="container-ports"
    ${ports.length ? 'open' : ''}
  >
    <summary>Прямые порты TCP и UDP</summary>
    <div class="col">
      <small
        >Для основного контейнера. По умолчанию доступ только с сервера. Привязка ко всем IPv4
        открывает порт напрямую, без HTTPS панели. Docker может обходить UFW.</small
      >
      <div class="col" data-bindings>${ports.map(row)}</div>
      <div>${button('add-binding', 'Добавить порт', { symbol: 'plus' })}</div>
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
  if (list.children.length >= 16) throw Error('Можно добавить до 16 портов.');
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
