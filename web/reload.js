import { translated, setText, phrase } from './language.js';
// The panel version comes from the signed binary. A selected remote agent
// may have a different version, so its status cannot drive browser reloads.
let loaded = '',
  pending = '',
  refreshing = false,
  lastResponse = 0;
function refreshBuild() {
  if (refreshing) return;
  refreshing = true;
  location.reload();
}
export function checkBuild(response) {
  const value = response.headers.get('x-arivo-version');
  if (!value || !/^\d+\.\d+\.\d+[-+.\w]*$/.test(value)) return;
  lastResponse = Date.now();
  if (!loaded) loaded = value;
  if (loaded === value) return;
  pending = value;
  if (!document.hidden) announceChange();
  throw new DOMException(translated('reload.title'), 'AbortError');
}
function announceChange() {
  if (!pending || refreshing) return;
  const draft = document.querySelector(
    'form[data-edited],#deploy-form[data-dirty],#modal[open],.login-choices',
  );
  if (!draft) {
    refreshBuild();
    return;
  }
  const notice = document.getElementById('new-version');
  setText(notice.querySelector('strong'), phrase('reload.available', { version: pending }));
  notice.hidden = false;
}
async function checkHeartbeat() {
  if (document.hidden || refreshing) return;
  if (pending) {
    announceChange();
    return;
  }
  try {
    const response = await fetch('/healthz', {
      method: 'HEAD',
      cache: 'no-store',
      signal: AbortSignal.timeout(6000),
    });
    if (response.ok) checkBuild(response);
  } catch {
    /* A restart or a broken connection is not a version change. */
  }
}
export function watchBuild() {
  const stamp = document.querySelector('meta[name=arivo-release]')?.content;
  if (stamp && /^\d+\./.test(stamp)) loaded = stamp;
  document.addEventListener(
    'input',
    (event) => {
      if (event.target.form) event.target.form.dataset.edited = 'true';
    },
    true,
  );
  document.getElementById('new-version').querySelector('button').onclick = refreshBuild;
  document.addEventListener('visibilitychange', checkHeartbeat);
  window.addEventListener('pageshow', checkHeartbeat);
  setInterval(() => {
    if (Date.now() - lastResponse > 25000) void checkHeartbeat();
  }, 30000);
}
