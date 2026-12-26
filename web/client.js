import { checkBuild } from './reload.js';
// A session needs both a tab-bound header and an independent HttpOnly cookie.
// Neither alone grants access, including on another port of the same host.
const sessionKey = 'arivo-session';
let token = '';
let scope = '';
const validScope = (value) => typeof value === 'string' && /^arivo_[0-9a-f]{24}$/.test(value);
let initialNode = 'local';
try {
  const saved = JSON.parse(sessionStorage.getItem(sessionKey));
  if (typeof saved?.tab === 'string' && saved.tab.length === 43) {
    token = saved.tab;
    if (validScope(saved.scope)) scope = saved.scope;
    if (typeof saved.node === 'string') initialNode = saved.node;
  }
} catch {
  /* Storage may be disabled. Keep the session in memory. */
}
export const state = {
  node: initialNode,
  nodes: [],
  owner: '',
  snapshot: null,
  settings: {},
  mode: 'panorama',
  range: 21600,
  metric: 'cpu',
  route: 'overview',
  id: '',
  tab: '',
  online: true,
};
export function rememberNode() {
  try {
    if (token)
      sessionStorage.setItem(sessionKey, JSON.stringify({ tab: token, scope, node: state.node }));
    else sessionStorage.removeItem(sessionKey);
  } catch {
    /* In-memory mode. */
  }
}
// A target in the hash has no server identity. Keep panel handoff links
// and list filters, but never resolve an instance against a fresh session.
export function hasNodeTarget() {
  return (
    location.hash.includes('/') && !/^#(domains|placement|services|deploy)\//.test(location.hash)
  );
}
function forgetTarget() {
  if (hasNodeTarget()) history.replaceState(null, '', '#overview');
}
export function setSession(data) {
  if (!signedIn()) forgetTarget();
  if (data.token) {
    token = data.token;
    scope = validScope(data.scope) ? data.scope : '';
  }
  state.owner = data.owner;
  rememberNode();
}
export function signedIn() {
  return !!token;
}
export function clearSession(notify = true) {
  token = '';
  scope = '';
  state.owner = '';
  state.nodes = [];
  state.snapshot = null;
  state.settings = {};
  state.node = 'local';
  forgetTarget();
  rememberNode();
  if (notify) window.dispatchEvent(new Event('signed-out'));
}
function apiPath(path) {
  return '/api/v1/' + (scope ? 'tab/' + scope + '/' : '') + path;
}
function headers() {
  return {
    'X-Arivo': '1',
    'X-Arivo-Browser': '1',
    'X-Arivo-Scoped': '1',
    ...(token ? { Authorization: 'Bearer ' + token } : {}),
  };
}
async function check(res, sentWith) {
  checkBuild(res);
  if (res.ok) return;
  if (res.status === 401 && token && token === sentWith) clearSession();
  const data = await res.json().catch(() => ({}));
  throw new Error(data.error || 'Ошибка запроса · ' + res.status);
}
export async function request(path, data = {}, signal) {
  const sentWith = token;
  const res = await fetch(apiPath(path), {
    method: 'POST',
    headers: { ...headers(), 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
    signal,
    credentials: 'same-origin',
  });
  await check(res, sentWith);
  return res.json();
}
export const panel = (name, payload = {}, signal) => request('panel/' + name, payload, signal);
export const call = (name, payload = {}, signal, node = state.node) =>
  request('nodes/' + encodeURIComponent(node) + '/' + name, payload, signal);
// getRandomValues is also available on the explicitly enabled HTTP/IP origin.
export function requestId() {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 15) | 64;
  b[8] = (b[8] & 63) | 128;
  const hex = Array.from(b, (v) => v.toString(16).padStart(2, '0')).join('');
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join('-');
}
export const mutate = (name, data = {}, node = state.node) =>
  call(name, { ...data, request_id: requestId() }, undefined, node);
export const auth = (name, payload = {}) => request('auth/' + name, payload);
export function stream(resource, receive, disconnected, node = state.node) {
  const abort = new AbortController();
  const selectedNode = state.node;
  const { signal } = abort;
  async function follow() {
    try {
      const sentWith = token;
      const res = await fetch(apiPath('nodes/' + encodeURIComponent(node) + '/' + resource), {
        headers: headers(),
        signal,
        credentials: 'same-origin',
      });
      await check(res, sentWith);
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
      if (token && selectedNode === state.node)
        setTimeout(() => {
          if (!signal.aborted) follow();
        }, 3000);
    }
  }
  follow();
  return () => abort.abort();
}
export function backgroundRefresh() {
  window.dispatchEvent(new Event('background-refresh'));
}
export const go = (page, id = '', tab = '') => {
  const hash = '#' + [page, id, tab].filter(Boolean).map(encodeURIComponent).join('/');
  if (location.hash === hash) refresh();
  else location.hash = hash;
};
export function refresh() {
  window.dispatchEvent(new Event('refresh'));
}
