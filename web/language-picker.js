import { html, icon, on, onChange, button, toast, $ } from './components.js';
import { auth, signedIn, state } from './client.js';
import {
  prepareLanguage,
  activateLanguage,
  availableLocales,
  currentLocale,
  Phrase,
  phrase,
  joinText,
  setText,
  setLabel,
  MessageError,
} from './language.js';

let english,
  preferenceRequest,
  generation = 0,
  pending = '',
  retry = '',
  notice = '';
const name = () =>
  availableLocales('panel').find((l) => l.tag === currentLocale())?.nativeName || 'English';

export function languageButton() {
  const selected = new Phrase(name);
  const label = joinText(phrase('language.display'), ' · ', selected);
  return html`<button
    class="navitem"
    data-rail="${label}"
    aria-label="${label}"
    aria-haspopup="dialog"
    data-action="account-language"
  >
    ${icon('language', 19)}<span
      class="navCaption"
      lang="${new Phrase(currentLocale)}"
      data-current-language
      >${selected}</span
    >
  </button>`;
}

function languageStatus() {
  return html`<div class="language-status">
    <small role="status" aria-live="polite">${notice}</small>
    <span ${retry ? '' : 'hidden'}
      >${button('retry-language', phrase('action.retry'), { symbol: 'rotate' })}</span
    >
  </div>`;
}

export function entryHeader(kind) {
  return html`<div class="fr-cover" data-language-picker="${kind}">
    <div class="fr-word"><img alt="" width="42" height="42" src="/panel.svg" /><b>Arivo</b></div>
    <div class="entry-language">
      ${icon('language', 16)}
      <select
        data-change="public-language"
        aria-label="${phrase('language.choice')}"
        aria-busy="${String(!!pending)}"
        ${pending ? 'disabled' : ''}
      >
        ${availableLocales('panel').map((l) => html`<option value="${l.tag}" lang="${l.tag}" dir="${l.direction}" ${l.tag === currentLocale() ? 'selected' : ''}>${l.nativeName}</option>`)}
      </select>
    </div>
    ${languageStatus()}
  </div>`;
}

export function languagePicker(kind = 'profile') {
  return html`<section class="language-picker" data-language-picker="${kind}">
    ${kind === 'standalone' ? html`<strong>${icon('language', 16)} ${phrase('language.display')}</strong>` : ''}
    <div
      class="language-options"
      role="group"
      aria-label="${phrase('language.choice')}"
      aria-busy="${String(!!pending)}"
    >
      ${availableLocales('panel').map((l) => html`<button type="button" lang="${l.tag}" dir="${l.direction}" data-action="choose-language" data-id="${l.tag}" aria-pressed="${String(l.tag === currentLocale())}" aria-disabled="${String(!!pending)}">${l.nativeName}</button>`)}
    </div>
    <small>${phrase('language.private')}</small>
    ${languageStatus()}
  </section>`;
}

function sync() {
  for (const root of document.querySelectorAll('[data-language-picker]')) {
    const select = root.querySelector('select');
    if (select) {
      select.disabled = !!pending;
      select.value = currentLocale();
    }
    (select || root.querySelector('.language-options')).setAttribute(
      'aria-busy',
      String(!!pending),
    );
    for (const button of root.querySelectorAll('[data-action="choose-language"]')) {
      button.setAttribute('aria-pressed', String(button.dataset.id === currentLocale()));
      button.setAttribute('aria-disabled', String(!!pending));
    }
    const status = root.querySelector('.language-status');
    setText(status.querySelector('[role=status]'), notice);
    status.querySelector('span').hidden = !retry;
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
  preferenceRequest?.abort();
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

async function preference(action, data) {
  const controller = new AbortController();
  preferenceRequest = controller;
  const timer = setTimeout(() => controller.abort(), 15000);
  try {
    return await auth(action, data, controller.signal);
  } finally {
    clearTimeout(timer);
    if (preferenceRequest === controller) preferenceRequest = undefined;
  }
}

async function saveLanguage(tag, current) {
  const { owner, member } = state;
  try {
    const reply = await preference('language', { language: tag });
    if (reply?.language === tag) return true;
  } catch (error) {
    if (error.status && error.status < 500 && !error.unknownOutcome) throw error;
  }
  // The change might already be committed. Check once in the same session
  // before offering an explicit retry. Never repeat the write automatically.
  if (!current()) return false;
  const { session } = await preference('status');
  return session?.owner === owner && (session.member ?? '') === member && session.language === tag;
}

async function change(tag, button) {
  if (
    !tag ||
    pending ||
    !button.isConnected ||
    !availableLocales('panel').some((l) => l.tag === tag)
  )
    return;
  // Public entry pages can be opened in a tab with a previous session.
  // A temporary choice must never update that account.
  const root = button.closest('[data-language-picker]');
  const kind = root.dataset.languagePicker;
  const session = signedIn();
  const save = session && (kind === 'profile' || kind === 'standalone');
  if (tag === currentLocale() && !retry) return;
  const ticket = generation;
  const current = () => ticket === generation && signedIn() === session;
  const restoreFocus =
    document.activeElement === button &&
    (button.dataset.action === 'retry-language' || button.matches('select'));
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
      const saved = await saveLanguage(tag, current);
      if (!current()) return;
      if (!saved) throw new MessageError(phrase('language.save_failed'));
    }
    activateLanguage(view);
    notice = save
      ? phrase('language.saved', { language: name() })
      : phrase(kind === 'invitation' ? 'identity.temporary' : 'language.temporary');
  } catch {
    if (!current()) return;
    retry = tag;
    notice = phrase(storing ? 'language.save_failed' : 'language.load_failed');
    if (!button.isConnected) toast(notice);
  } finally {
    if (current()) {
      pending = '';
      sync();
      if (restoreFocus && root.isConnected && document.activeElement === document.body)
        root.querySelector('select, [aria-pressed=true]')?.focus({ preventScroll: true });
    }
  }
}

on('choose-language', change);
onChange('public-language', change);
on('retry-language', (_, b) => change(retry, b));
