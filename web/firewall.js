import { phrase, MessageError, errorText, setText, setLabel } from './language.js';
import { html, on, paint, toast, button, dialogLanguageButton } from './components.js';
import { mutate, signedIn, state } from './client.js';
import { nodeName } from './targets.js';

const states = {
  inactive: phrase('ufw.inactive'),
  permissive: phrase('ufw.permissive'),
  unmanaged: phrase('ufw.unmanaged'),
  private: phrase('ufw.private'),
  active: phrase('ufw.active'),
};

// A late preview or result must stay with its original account and view.
let generation = 0;
function invalidate() {
  generation++;
  for (const dialog of document.querySelectorAll('dialog.firewall-review[open]')) dialog.close();
}
for (const event of ['session-ended', 'server-changing'])
  globalThis.addEventListener?.(event, invalidate);

// A separate dialog keeps the current editor (and domain handoff code) intact.
function ask(plan, target, node) {
  const d = document.createElement('dialog');
  d.className = 'firewall-review';
  setLabel(d, 'aria-label', phrase('ufw.server_ports'));
  const name = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
  const toOpen = plan.ports.length > 0;
  paint(
    d,
    html`<div class="col">
      <div class="spread wrap">
        <h2>${toOpen ? phrase('ufw.question') : phrase('ufw.review')}</h2>
        ${dialogLanguageButton()}
      </div>
      <div data-dialog-languages hidden></div>
      <div class="break">
        <b>${name}</b> · <code>${plan.ip}</code
        ><small>${target === '@panel' ? phrase('address.domains') : target}</small>
      </div>
      ${
        toOpen
          ? html`<p>${phrase('ufw.allow_public', { ports: plan.ports.join(', ') })}</p>
              <div class="col tight">
                ${plan.ports.map((port) => html`<span><b>${port}</b> · ${port === 80 ? phrase('ufw.redirect') : port === 443 ? phrase('ufw.sites') : phrase('ufw.unencrypted')}</span>`)}
              </div>`
          : ''
      }
      ${plan.manual.length ? html`<p>${phrase('ufw.manual', { ports: plan.manual.join(', ') })}</p>` : ''}
      <small>${phrase('ufw.saved_address')}</small>
      <div role="alert" class="error"></div>
      <div class="actions end">
        <button type="button" class="btn" data-firewall-skip autofocus>
          ${toOpen ? phrase('ufw.skip') : phrase('ufw.understood')}
        </button>
        ${toOpen ? html`<button type="button" class="btn primary" data-firewall-apply>${phrase('ufw.open_ports')}</button>` : ''}
      </div>
    </div>`,
  );
  const skip = d.querySelector('[data-firewall-skip]'),
    yes = d.querySelector('[data-firewall-apply]');
  skip.onclick = () => d.close();
  if (yes)
    yes.onclick = async () => {
      if (!d.open || !signedIn() || yes.disabled) return;
      skip.disabled = yes.disabled = true;
      setText(yes, phrase('ufw.opening'));
      try {
        const change = await mutate('route-firewall', { target, confirmation: plan.key }, node);
        if (!d.open) return;
        if (!change.applied) throw new MessageError(phrase('ufw.stale'));
        const result = document.createElement('strong');
        result.setAttribute('role', 'status');
        setText(result, phrase('ufw.result', { ports: change.ports.join(', '), address: plan.ip }));
        d.querySelector('[role=alert]').replaceWith(result);
      } catch (e) {
        if (!d.open) return;
        setText(d.querySelector('[role=alert]'), errorText(e));
      }
      yes.remove();
      skip.disabled = false;
      setText(skip, phrase('release.done'));
      skip.focus();
    };
  d.oncancel = (e) => {
    if (skip.disabled) e.preventDefault();
  };
  return new Promise((resolve) => {
    d.onclose = () => {
      d.remove();
      resolve();
    };
    document.body.append(d);
    d.showModal();
  });
}

export function portButton(target) {
  return button('review-ports', phrase('ufw.review_ports'), { id: target, symbol: 'security' });
}
export async function reviewPorts(target, node, automatic = true) {
  const ticket = generation;
  const server = state.nodes.find((n) => n.id === node);
  if (automatic && server && !server.local && /^0\.(?:[01]\.|2\.0$)/.test(server.version)) return;
  try {
    const result = await mutate('route-firewall', { target }, node);
    if (!signedIn() || ticket !== generation) return;
    if (result.ports?.length || result.manual?.length) await ask(result, target, node);
    else if (!automatic) toast(states[result.state] || phrase('ufw.version'));
  } catch (e) {
    if (ticket === generation && signedIn() && e.name !== 'AbortError')
      toast(phrase('ufw.error', { message: errorText(e) }));
  }
}
export async function checkPublication(app, node) {
  if (app?.direct_public && app.method !== 'systemd') return;
  if (app?.runtime?.running && (app.publish || app.domains?.some((d) => !d.endsWith('.test'))))
    await reviewPorts(app.id, node);
}
on('review-ports', (id) => reviewPorts(id, id === '@panel' ? 'local' : state.node, false));
