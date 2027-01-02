import { call, signedIn } from './client.js';
import { activateLanguage, prepareLanguage, translated } from './language.js';
import { showDashboard } from './traefik-view.js';

const node = /^#([a-zA-Z0-9_-]{1,64})$/.exec(location.hash)?.[1];
const login = () => location.replace('/#traefik-dashboard/' + node);
async function start() {
  if (!node) return location.replace('/#proxy');
  if (!signedIn()) return login();
  let tag;
  try {
    tag = sessionStorage.getItem('arivo-language') || localStorage.getItem('arivo-language');
  } catch {
    // The account check and the independent tab credential are still mandatory.
  }
  const view = await prepareLanguage(tag || navigator.language).catch(() => prepareLanguage('en'));
  activateLanguage(view);
  const request = async (data, signal) => {
    try {
      return await call('traefik-dashboard', data, signal, node);
    } catch (e) {
      if (e.status === 401) login();
      throw e;
    }
  };
  showDashboard(
    document.getElementById('dashboard-host'),
    {
      title: translated('dashboard.title'),
      loading: translated('dashboard.loading'),
      denied: translated('dashboard.denied'),
      retry: translated('action.retry'),
    },
    request,
    () => location.reload(),
  );
}
window.addEventListener('pageshow', (e) => {
  if (e.persisted) location.reload();
});
window.addEventListener('hashchange', () => location.reload());
void start().catch(() => location.replace('/#proxy'));
