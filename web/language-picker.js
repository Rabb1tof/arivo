import { html, icon, on, paint, button, toast, $ } from './components.js';
import { auth, signedIn } from './client.js';
import {
  prepareLanguage,
  activateLanguage,
  availableLocales,
  currentLocale,
  phrase,
  setText,
  setLabel,
  MessageError,
} from './language.js';

let english,
  generation = 0,
  pending = '',
  retry = '',
  notice = '';
const name = () => availableLocales('panel').find((l) => l.tag === currentLocale())?.nativeName;

export function languagePicker(kind = 'profile') {
  const publicScreen = kind === 'login' || kind === 'invitation';
  return html`<section class="language-picker" data-language-picker="${kind}">
    ${publicScreen ? '' : html`<strong>${icon('language', 16)} ${phrase('language.display')}</strong>`}
    <div
      class="language-options"
      role="group"
      aria-label="${phrase('language.choice')}"
      aria-busy="${String(!!pending)}"
    >
      ${availableLocales('panel').map((l) => html`<button type="button" lang="${l.tag}" dir="${l.direction}" data-action="choose-language" data-id="${l.tag}" aria-pressed="${String(l.tag === currentLocale())}" aria-disabled="${String(!!pending)}">${l.nativeName}</button>`)}
    </div>
    ${publicScreen ? '' : html`<small>${phrase('language.private')}</small>`}
    <div class="language-status">
      <small role="status" aria-live="polite">${notice}</small>
      <span ${retry ? '' : 'hidden'}
        >${button('retry-language', phrase('action.retry'), { symbol: 'rotate' })}</span
      >
    </div>
  </section>`;
}

function sync() {
  for (const root of document.querySelectorAll('[data-language-picker]')) {
    root.querySelector('.language-options').setAttribute('aria-busy', String(!!pending));
    for (const button of root.querySelectorAll('[data-action="choose-language"]')) {
      button.setAttribute('aria-pressed', String(button.dataset.id === currentLocale()));
      button.setAttribute('aria-disabled', String(!!pending));
    }
    const status = root.querySelector('.language-status');
    setText(status.querySelector('[role=status]'), notice);
    status.querySelector('span').hidden = !retry;
  }
  for (const label of document.querySelectorAll('[data-current-language]')) {
    label.lang = currentLocale();
    label.textContent = name() || 'English';
  }
}

export async function startLanguages() {
  english = await prepareLanguage('en');
  activateLanguage(english);
  setLabel($('#side'), 'aria-label', phrase('navigation.primary'));
  setText($('#new-version span'), phrase('update.reload_warning'));
  setText($('#new-version button'), phrase('update.reload_now'));
}

function reset() {
  generation++;
  pending = retry = notice = '';
}
window.addEventListener('session-ended', () => {
  reset();
  const toastBox = $('#toast');
  toastBox?.replaceChildren();
  toastBox?.classList.remove('show', 'visible');
  if (english) activateLanguage(english);
});

export async function accountLanguage(tag) {
  reset();
  const ticket = generation;
  let view;
  try {
    view = await prepareLanguage(tag);
  } catch {
    if (ticket !== generation) return false;
    view = english;
    retry = tag;
    notice = phrase('language.load_failed');
  }
  if (ticket !== generation || !signedIn()) return false;
  activateLanguage(view);
  if (retry) toast(notice);
  return true;
}

async function change(tag, button) {
  if (
    !tag ||
    pending ||
    !button.isConnected ||
    !availableLocales('panel').some((l) => l.tag === tag)
  )
    return;
  // A one-time SSH invitation is a public page, even in a tab with a
  // previous account session. Its picker must never update that profile.
  const invitation = !!button.closest('[data-language-picker=invitation]');
  const session = signedIn();
  const save = session && !invitation;
  if (tag === currentLocale() && !retry) return;
  const ticket = generation;
  const current = () => ticket === generation && signedIn() === session;
  const retryFocus =
    button.dataset.action === 'retry-language' && button.closest('[data-language-picker]');
  pending = tag;
  retry = '';
  notice = phrase('language.loading');
  sync();
  let storing = false;
  try {
    const view = await prepareLanguage(tag);
    if (!current()) return;
    if (save) {
      storing = true;
      notice = phrase('language.saving');
      sync();
      const reply = await auth('language', { language: tag });
      if (!current()) return;
      if (reply.language !== tag) throw new MessageError(phrase('language.save_failed'));
    }
    activateLanguage(view);
    notice = save
      ? phrase('language.saved', { language: name() })
      : phrase(invitation ? 'identity.temporary' : 'language.temporary');
  } catch {
    if (!current()) return;
    retry = tag;
    notice = phrase(storing ? 'language.save_failed' : 'language.load_failed');
    if (!button.isConnected) toast(notice);
  } finally {
    if (current()) {
      pending = '';
      sync();
      if (retryFocus?.isConnected && document.activeElement === document.body)
        retryFocus.querySelector('[aria-pressed=true]')?.focus({ preventScroll: true });
    }
  }
}

on('choose-language', change);
on('retry-language', (_, b) => change(retry, b));
on('dialog-language', (_, b) => {
  const slot = b.closest('dialog[open]')?.querySelector('[data-dialog-languages]');
  if (!slot) return;
  slot.hidden = !slot.hidden;
  b.setAttribute('aria-expanded', String(!slot.hidden));
  if (!slot.hidden) {
    paint(slot, languagePicker('dialog'));
    slot.querySelector('[aria-pressed=true]').focus({ preventScroll: true });
  }
});
