// Authentication is scoped to the current document. No token in URLs,
// localStorage, analytics or cookies shared across ports.
let token = '';
export const state = {
  node: 'local',
  nodes: [],
  owner: '',
  snapshot: null,
  settings: {},
  mode: 'panorama',
  range: 3600,
  metric: 'cpu',
  route: 'overview',
  id: '',
  tab: '',
  online: true,
};
export function setSession(data) {
  token = data.token;
  state.owner = data.owner;
}
export function signedIn() {
  return !!token;
}
export function clearSession() {
  token = '';
  state.owner = '';
  state.nodes = [];
  state.snapshot = null;
  state.settings = {};
  window.dispatchEvent(new Event('signed-out'));
}
function headers() {
  return { 'X-Arivo': '1', ...(token ? { Authorization: 'Bearer ' + token } : {}) };
}
async function check(res) {
  if (res.ok) return;
  if (res.status === 401 && token) clearSession();
  const data = await res.json().catch(() => ({}));
  throw new Error(data.error || 'Ошибка запроса · ' + res.status);
}
export async function request(path, data = {}, signal) {
  const res = await fetch('/api/v1/' + path, {
    method: 'POST',
    headers: { ...headers(), 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
    signal,
    credentials: 'omit',
  });
  await check(res);
  return res.json();
}
export const panel = (name, payload = {}, signal) => request('panel/' + name, payload, signal);
export const call = (name, payload = {}, signal) =>
  request('nodes/' + encodeURIComponent(state.node) + '/' + name, payload, signal);
export const mutate = (name, data = {}) => call(name, { ...data, request_id: crypto.randomUUID() });
export const auth = (name, payload = {}) => request('auth/' + name, payload);
export function stream(resource, receive, disconnected) {
  const abort = new AbortController();
  const node = state.node;
  const { signal } = abort;
  async function follow() {
    try {
      const res = await fetch('/api/v1/nodes/' + encodeURIComponent(node) + '/' + resource, {
        headers: headers(),
        signal,
        credentials: 'omit',
      });
      await check(res);
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let pending = '';
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        pending += value;
        const packets = pending.split('\n\n');
        pending = packets.pop();
        for (const packet of packets) {
          const line = packet.split('\n').find((l) => l.startsWith('data:'));
          if (line && !signal.aborted) receive(JSON.parse(line.slice(5)));
        }
      }
      if (!signal.aborted) throw new Error('Поток остановлен');
    } catch (error) {
      if (signal.aborted) return;
      disconnected?.(error);
      if (token && node === state.node)
        setTimeout(() => {
          if (!signal.aborted) follow();
        }, 3000);
    }
  }
  follow();
  return () => abort.abort();
}
export const go = (page, id = '', tab = '') => {
  const hash = '#' + [page, id, tab].filter(Boolean).map(encodeURIComponent).join('/');
  if (location.hash === hash) refresh();
  else location.hash = hash;
};
export function refresh() {
  window.dispatchEvent(new Event('refresh'));
}
