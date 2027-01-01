import { phrase, MessageError, displayFields } from './language.js';
// Presets only populate the normal editor. They never start a deployment.
import { $, button, html, paint, segmented, toggle } from './components.js';

// These are the detector's built-in IDs. Keep unknown profiles from newer agents intact.
function profileLabel(item) {
  if (item.labels?.label) return displayFields(item, 'label').label;
  switch (item.id) {
    case 'python-bot':
      return phrase('build.bot', { runtime: 'Python' });
    case 'node-bot':
      return phrase('build.bot', { runtime: 'Node.js' });
    case 'python-worker':
      return phrase('build.handler', { runtime: 'Python' });
    case 'node-worker':
      return phrase('build.handler', { runtime: 'Node.js' });
    case 'dotnet':
      if (item.mode === 'worker') return phrase('build.handler', { runtime: '.NET' });
      break;
    case 'static':
      return phrase('build.static');
  }
  return item.label;
}
export function offerProfiles(f, result) {
  f.codeChoices = Array.isArray(result.profiles) ? result.profiles : [];
  if (f.elements.method.disabled && f.elements.method.value !== 'systemd') f.codeChoices = [];
  return f.codeChoices.length
    ? html`<div class="col" id="code-choices">
        <strong>${phrase('dependency.launch')}</strong>
        <div class="actions">
          ${f.codeChoices.map((item) => button('apply-profile', profileLabel(item), { id: item.id }))}
        </div>
        <small>${phrase('build.choose_profile')}</small>
      </div>`
    : '';
}
export function clearProfile(f) {
  if (!f.code) return;
  f.elements.domains.required = false;
  for (const item of f.querySelectorAll('[data-action=apply-profile]'))
    item.setAttribute('aria-pressed', 'false');
  delete f.code;
  $('#code-profile').replaceChildren();
}
export const background = (f) => ['polling', 'worker'].includes(f.code?.mode);
export function useProfile(f, item, mode) {
  const bot = item.mode === 'bot';
  const previous = f.code;
  const external = !!f.direct;
  f.code = { item, mode, external };
  if (!previous || previous.item !== item) {
    f.elements.build.value = item.build;
    f.elements.start.value = item.start;
  }
  f.elements.expose.checked = false;
  if (background(f)) {
    f.elements.port.value = '';
  } else if (!f.elements.port.value) {
    f.elements.port.value = String(item.port || 8080);
  }
  const message =
    mode === 'polling'
      ? phrase('build.polling')
      : mode === 'worker'
        ? phrase('build.worker')
        : mode === 'webhook'
          ? external
            ? phrase('build.webhook_external')
            : phrase('build.webhook')
          : phrase('build.web');
  paint(
    '#code-profile',
    html`<div class="launch-profile col">
      <div class="spread wrap">
        <b>${profileLabel(item)}</b>${button('clear-profile', phrase('build.manual'))}
      </div>
      <small class="break">${phrase('build.evidence', { file: item.reason })}</small>
      ${
        bot
          ? segmented(
              phrase('build.delivery'),
              'bot-delivery',
              [
                ['polling', phrase('build.poll')],
                ['webhook', phrase('care.webhook')],
              ],
              mode,
            )
          : ''
      }
      <p role="status">${message}</p>
      ${bot ? html`<small>${phrase('build.bot_mode')}</small>` : ''}
      ${item.id === 'static' ? html`<small>${phrase('build.caddy')}</small>` : ''}
      ${mode === 'webhook' && external ? toggle('external_https', phrase('build.external'), false) : ''}
      <div>${button('code-profile-edit', phrase('build.commands'))}</div>
    </div>`,
  );
  for (const b of f.querySelectorAll('[data-action=apply-profile]'))
    b.setAttribute('aria-pressed', String(b.dataset.id === item.id));
}
export function syncProfile(f) {
  const bg = background(f),
    webhook = f.code?.mode === 'webhook';
  if (f.code && f.dataset.mode === 'simple') {
    $('#source-input').hidden = true;
    f.elements.method.closest('label').hidden = true;
  }
  $('#domain-fields').hidden = bg;
  for (const control of f.querySelectorAll('#domain-fields input,#domain-fields select')) {
    if (bg && !control.disabled) {
      control.disabled = true;
      control.dataset.bgDisabled = '';
    } else if (!bg && 'bgDisabled' in control.dataset) {
      delete control.dataset.bgDisabled;
      if (control.name !== 'publish') control.disabled = false;
    }
  }
  f.elements.health.closest('label').hidden = bg;
  if (!f.recipe) f.elements.expose.closest('label').hidden = webhook;
  if (webhook) {
    f.elements.domains.required = !f.direct;
    f.elements.port.required = true;
    $('#launch-port').hidden = false;
  }
}
export function profileRequest(f) {
  const delivery = f.code?.mode;
  if (!delivery || delivery === 'web') return {};
  return {
    delivery,
    ...(delivery === 'webhook' && f.direct
      ? { external_https: !!f.elements.external_https?.checked }
      : {}),
  };
}

export function checkDelivery(f) {
  if (f.code?.mode !== 'webhook') return;
  if (f.direct && !f.elements.external_https?.checked)
    throw new MessageError(phrase('build.confirm_proxy'));
  if (!f.direct && !f.elements.domains.value.trim())
    throw new MessageError(phrase('build.webhook_domain'));
  if (!f.elements.port.value) throw new MessageError(phrase('build.webhook_port'));
}
