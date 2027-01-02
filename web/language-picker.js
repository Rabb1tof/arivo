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
  profileWrite,
  generation = 0,
  selection = 0,
  device = '',
  entry = '',
  choosingEntry = '',
  profile = '',
  pending = '',
  retry = '',
  retryDisplay = false,
  notice = '';
const name = () =>
  availableLocales('panel').find((l) => l.tag === currentLocale())?.nativeName || 'English';

// Shared across this origin, never across ports or sent with HTTP requests.
// The entry marker is for the next interactive sign-in in this tab only.
// A session-scoped copy of the device tag preserves a display-only change
// on reload, without permission to write to the account that is open here.
const deviceKey = 'arivo-language';
const entryKey = 'arivo-entry-language';
const supported = (tag) => availableLocales('panel').some((l) => l.tag === tag);
function stored(area, key) {
  try {
    const tag = window[area].getItem(key);
    if (supported(tag)) return tag;
  } catch {
    // Both accessing and reading storage can fail in a restricted browser.
  }
  return '';
}

function remember(tag) {
  device = tag;
  try {
    localStorage.setItem(deviceKey, tag);
    return true;
  } catch {
    return false;
  }
}

function tabChoice(key, tag) {
  try {
    if (tag) sessionStorage.setItem(key, tag);
    else sessionStorage.removeItem(key);
  } catch {
    // Keep an explicit choice in memory until this tab navigates away.
  }
}

function markEntry(tag) {
  entry = tag;
  choosingEntry = '';
  tabChoice(entryKey, tag);
}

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

async function follow(tag) {
  const attempt = ++selection;
  retry = notice = '';
  retryDisplay = false;
  try {
    const view = await prepareLanguage(tag);
    if (attempt !== selection) return;
    activateLanguage(view);
    notice = signedIn() && profile && tag !== profile ? phrase('language.tab') : '';
  } catch {
    if (attempt !== selection) return;
    retry = tag;
    retryDisplay = true;
    notice = phrase('language.load_failed');
  }
  sync();
}

// Public SSH invitations never enter this flow, even in a signed-in tab.
export async function restoreLanguage() {
  device = stored('localStorage', deviceKey);
  entry = stored('sessionStorage', entryKey);
  // Browsers can clone sessionStorage when a new tab has an opener.
  const reload = performance.getEntriesByType('navigation')[0]?.type === 'reload';
  if (entry && (!reload || signedIn() || (device && device !== entry))) markEntry('');
  window.addEventListener('storage', (event) => {
    if (event.key !== deviceKey && event.key !== null) return;
    // Earlier events may reach a background tab after the next selection.
    const tag = stored('localStorage', deviceKey);
    if (tag === device) return;
    device = tag;
    markEntry('');
    if (signedIn()) tabChoice(deviceKey, device);
    if (device) void follow(device);
  });
  if (device || entry) await follow(device || entry);
}

function reset() {
  generation++;
  selection++;
  preferenceRequest?.abort();
  profileWrite = undefined;
  pending = retry = notice = '';
  retryDisplay = false;
  choosingEntry = '';
}
window.addEventListener('session-ended', () => {
  reset();
  markEntry('');
  tabChoice(deviceKey, '');
  profile = '';
  const toastBox = $('#toast');
  toastBox?.replaceChildren();
  toastBox?.classList.remove('show', 'visible');
  if (device && device !== currentLocale()) void follow(device);
});

export async function accountLanguage(tag, interactive = false) {
  // Sign-in can finish while the public picker is still loading its catalog.
  const selected = interactive ? choosingEntry || entry : '';
  const display = !interactive && stored('sessionStorage', deviceKey) === device ? device : '';
  if (!display) tabChoice(deviceKey, '');
  profile = tag;
  markEntry('');
  reset();
  const ticket = generation;
  const attempt = selection;
  const target = selected || display || tag || device;
  let view;
  try {
    view = await prepareLanguage(target);
  } catch {
    if (ticket !== generation || !signedIn()) return false;
    if (attempt !== selection) return true;
    view = english;
    retry = supported(target) ? target : '';
    retryDisplay = !selected;
    notice = phrase('language.load_failed');
  }
  if (ticket !== generation || !signedIn()) return false;
  if (attempt !== selection) return true;
  activateLanguage(view);
  if (notice) {
    toast(notice);
  } else if (selected && tag && tag !== selected) {
    // A slow or lost preference reply must not keep the panel at "Connecting".
    if (device !== selected) remember(selected);
    tabChoice(deviceKey, selected);
    profileWrite = saveEntry(selected, ticket, attempt);
  } else if (display && display !== tag) {
    notice = phrase('language.tab');
  } else if (interactive || !device) {
    // A passive session restore never publishes its potentially stale profile
    // over a newer device selection made in another tab.
    remember(view.tag);
  }
  return true;
}

async function saveEntry(tag, ticket, attempt) {
  const current = () => generation === ticket && selection === attempt && signedIn();
  pending = tag;
  notice = phrase('language.saving');
  try {
    if (!(await saveLanguage(tag, current))) throw new MessageError(phrase('language.save_failed'));
    if (current()) {
      tabChoice(deviceKey, '');
      notice = phrase('language.saved', { language: name() });
    }
  } catch {
    if (!current()) return;
    retry = tag;
    notice = phrase('language.entry_failed');
    toast(notice);
  } finally {
    if (generation === ticket) {
      pending = '';
      sync();
    }
  }
}

// Ordinary sign-in remains nonblocking. A Dashboard bookmark is different
// because it leaves this document and can cancel the request on navigation.
export async function languageBeforeRedirect(signal) {
  const task = profileWrite;
  if (!task) return true;
  await task;
  signal.throwIfAborted();
  if (task !== profileWrite) return false;
  profileWrite = undefined;
  return !retry || retryDisplay;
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
  const sessionId = generation;
  // A sibling can change what we display while this write is in flight.
  // Keep the result for this account even then, without publishing it as
  // the latest device choice. An ambiguous reply leaves the profile unknown.
  profile = '';
  function confirmed(value) {
    if (sessionId === generation && signedIn()) {
      profile = value;
      if (!current()) notice = profile !== currentLocale() ? phrase('language.tab') : '';
    }
    return value === tag;
  }
  try {
    const reply = await preference('language', { language: tag });
    if (reply?.language === tag) return confirmed(tag);
  } catch (error) {
    if (error.status && error.status < 500 && !error.unknownOutcome) throw error;
  }
  // The change might already be committed. Check once in the same session
  // before offering an explicit retry. Never repeat the write automatically.
  if (!current()) return false;
  const { session } = await preference('status');
  return (
    session?.owner === owner && (session.member ?? '') === member && confirmed(session.language)
  );
}

async function change(tag, button) {
  if (!tag || pending || !button.isConnected || !supported(tag)) return;
  // Public entry pages can be opened in a tab with a previous session.
  // A temporary choice must never update that account.
  const root = button.closest('[data-language-picker]');
  const kind = root.dataset.languagePicker;
  const session = signedIn();
  const save = session && (kind === 'profile' || kind === 'standalone');
  if (tag === currentLocale() && !retry && (!save || tag === profile)) return;
  const ticket = generation;
  const attempt = ++selection;
  const sameSession = () => ticket === generation && signedIn() === session;
  const current = () => sameSession() && attempt === selection;
  const restoreFocus =
    document.activeElement === button &&
    (button.dataset.action === 'retry-language' || button.matches('select'));
  pending = tag;
  if (kind === 'login' && !session) choosingEntry = tag;
  retry = '';
  retryDisplay = false;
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
    if (kind === 'invitation') notice = phrase('identity.temporary');
    else if (save) {
      tabChoice(deviceKey, '');
      remember(tag);
      notice = phrase('language.saved', { language: name() });
    } else {
      if (!session) markEntry(tag);
      notice = phrase(remember(tag) ? 'language.browser' : 'language.temporary');
    }
  } catch {
    if (!current()) return;
    retry = tag;
    notice = phrase(storing ? 'language.save_failed' : 'language.load_failed');
    if (!button.isConnected) toast(notice);
  } finally {
    if (sameSession()) {
      pending = '';
      choosingEntry = '';
      sync();
      if (restoreFocus && root.isConnected && document.activeElement === document.body)
        root.querySelector('select, [aria-pressed=true]')?.focus({ preventScroll: true });
    }
  }
}

function selectProfileLanguage(tag, button) {
  if (pending) return;
  const task = change(tag, button);
  if (signedIn() && pending) profileWrite = task;
  return task;
}
on('choose-language', selectProfileLanguage);
onChange('public-language', change);
// A retry after a cross-tab catalog failure is still display-only.
on('retry-language', (_, b) => (retryDisplay ? follow(retry) : selectProfileLanguage(retry, b)));
