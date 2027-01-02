import { phrase, MessageError, currentLocale, eventCaption } from './language.js';
import { checkBuild } from './reload.js';
import { recoveryCode } from './legacy.js';
// A session needs both a tab-bound header and an independent HttpOnly cookie.
// Neither alone grants access, including on another port of the same host.
const sessionKey = 'arivo-session';
export const pendingJobKey = 'arivo-pending-jobs';
export function savedJobs() {
  try {
    const jobs = JSON.parse(sessionStorage.getItem(pendingJobKey) || '[]');
    return jobs.filter(
      (j) => Array.isArray(j) && typeof j[0] === 'string' && typeof j[1] === 'string',
    );
  } catch {
    return [];
  }
}
let token = '';
let scope = '';
// Legacy tabs have no scoped API path. Give their receipts an unrelated
// identifier so a later sign-in cannot inherit an old pending request.
let legacyReceiptId = '';
export const receiptScope = () => scope || legacyReceiptId;
const validScope = (value) => typeof value === 'string' && /^arivo_[0-9a-f]{24}$/.test(value);
let initialNode = 'local';
try {
  const saved = JSON.parse(sessionStorage.getItem(sessionKey));
  if (typeof saved?.tab === 'string' && saved.tab.length === 43) {
    token = saved.tab;
    if (validScope(saved.scope)) scope = saved.scope;
    else if (typeof saved.receiptId === 'string' && /^[a-f0-9-]{36}$/.test(saved.receiptId))
      legacyReceiptId = saved.receiptId;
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
// Only a correlation id and display metadata survive a reload. Never save
// the request payload, preview key, or confirmation ticket in this marker.
const proxyDrafts = new Map();
const proxyKey = (node) => 'arivo-proxy-transition:' + node;
export function proxyTransition(node = state.node) {
  let draft = proxyDrafts.get(node);
  try {
    draft ??= JSON.parse(sessionStorage.getItem(proxyKey(node)));
  } catch {
    /* A blocked or stale storage entry must not prevent startup. */
  }
  const age = Date.now() - draft?.started;
  return age >= 0 &&
    age < 600000 &&
    typeof draft.request_id === 'string' &&
    typeof draft.started === 'number' &&
    ['proxy-apply', 'proxy-cancel', 'proxy-confirm'].includes(draft.action)
    ? {
        request_id: draft.request_id,
        action: draft.action,
        engine: draft.engine,
        started: draft.started,
      }
    : null;
}
export function rememberProxyTransition(node, op) {
  const draft = op && {
    request_id: op.request_id,
    action: op.action,
    engine: op.engine,
    started: op.started,
  };
  if (draft) proxyDrafts.set(node, draft);
  else proxyDrafts.delete(node);
  try {
    if (draft) sessionStorage.setItem(proxyKey(node), JSON.stringify(draft));
    else sessionStorage.removeItem(proxyKey(node));
  } catch {
    /* Keep tracking this tab in memory. */
  }
}
export function rememberNode() {
  try {
    if (token)
      sessionStorage.setItem(
        sessionKey,
        JSON.stringify({
          tab: token,
          scope,
          node: state.node,
          receiptId: legacyReceiptId || undefined,
        }),
      );
    else sessionStorage.removeItem(sessionKey);
  } catch {
    /* In-memory mode. */
  }
}
// A target in the hash has no server identity. Keep panel handoff links
// and list filters, but never resolve an instance against a fresh session.
export function hasNodeTarget() {
  return (
    location.hash.includes('/') &&
    !/^#(domains|placement|services|deploy)\//.test(location.hash) &&
    !/^#(?:linux-users\/(?:users|groups)|ssh-users\/(?:%40|@)linux\/(?:users|groups)|updates\/(?:panel|system|apps|security))$/i.test(
      location.hash,
    )
  );
}
function forgetTarget() {
  if (hasNodeTarget()) history.replaceState(null, '', '#overview');
}
export function setSession(data) {
  if (!signedIn()) forgetTarget();
  if (data.token) {
    if (token !== data.token) legacyReceiptId = '';
    token = data.token;
    scope = validScope(data.scope) ? data.scope : '';
  }
  if (token && !receiptScope()) legacyReceiptId = requestId();
  state.owner = data.owner;
  state.member = data.member || '';
  state.accessVersion = data.access_version || 0;
  state.serverTools = data.server_tools === true;
  state.access = null;
  rememberNode();
}
export function signedIn() {
  return !!token;
}
export function canResumeTab() {
  try {
    return !!token && JSON.parse(sessionStorage.getItem(sessionKey))?.tab === token;
  } catch {
    return false;
  }
}
export function clearSession(notify = true) {
  window.dispatchEvent(new Event('session-ended'));
  rememberProxyTransition('local', null);
  rememberProxyTransition(state.node, null);
  token = '';
  scope = '';
  legacyReceiptId = '';
  state.owner = '';
  state.member = '';
  state.accessVersion = 0;
  state.serverTools = false;
  state.access = null;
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
function headers(language = currentLocale()) {
  return {
    'X-Arivo': '1',
    'X-Arivo-Browser': '1',
    'X-Arivo-Language': language,
    'X-Arivo-Scoped': '1',
    ...(token ? { Authorization: 'Bearer ' + token } : {}),
  };
}
export function responseError(data, fallback) {
  const key = data?.presentation?.key;
  if (typeof key === 'string' && key.startsWith('server.')) {
    const label = eventCaption(data);
    if (label) return new MessageError(label);
  }
  return typeof data?.error === 'string' && data.error
    ? new Error(data.error)
    : new MessageError(fallback);
}

async function check(res, sentWith) {
  checkBuild(res);
  if (res.ok) return;
  if (res.status === 401 && token && token === sentWith) clearSession();
  const data = (await res.json().catch(() => null)) ?? {};
  throw Object.assign(
    responseError(data, phrase('client.request_failed', { status: String(res.status) })),
    {
      status: res.status,
      apiError: typeof data.error === 'string',
      code: recoveryCode(data),
      unknownOutcome: data.state === 'unknown',
    },
  );
}
// Preserve the original error for writes, where it can mean an unknown
// outcome. Only a failed page load may offer automatic recovery.
function interrupted(error) {
  if (error instanceof TypeError || error instanceof SyntaxError) error.transportError = true;
  throw error;
}
export async function request(path, data = {}, signal, keepalive = false, task = false, language) {
  const sentWith = token;
  const res = await fetch(apiPath(path), {
    method: 'POST',
    headers: {
      ...headers(language),
      'Content-Type': 'application/json',
      ...(task ? { 'X-Arivo-Task': '1' } : {}),
    },
    body: JSON.stringify(data),
    signal,
    keepalive,
    credentials: 'same-origin',
  }).catch(interrupted);
  signal?.throwIfAborted();
  await check(res, sentWith);
  const result = await res.json().catch(interrupted);
  signal?.throwIfAborted();
  return result;
}
export const panel = (name, payload = {}, signal) => request('panel/' + name, payload, signal);
export const call = (name, payload = {}, signal, node = state.node, keepalive = false, language) =>
  request(
    'nodes/' + encodeURIComponent(node) + '/' + name,
    payload,
    signal,
    keepalive,
    false,
    language,
  );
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
export const mutate = (name, data = {}, node = state.node, options = {}) =>
  call(
    name,
    { ...data, request_id: options.requestId ?? requestId() },
    options.signal,
    node,
    options.keepalive,
  );
export const auth = (name, payload = {}, signal) => request('auth/' + name, payload, signal);
export function stream(resource, receive, disconnected, node = state.node) {
  const selectedNode = state.node,
    session = token;
  let link,
    timer,
    closed = false;
  const current = () => !closed && session && session === token && selectedNode === state.node;
  function stop() {
    clearTimeout(timer);
    link?.abort();
  }
  function reconnect(error) {
    stop();
    if (!current()) return;
    disconnected?.(error);
    if (current() && error.status !== 403) timer = setTimeout(follow, 3000);
  }
  // The panel sends a comment every 12 s for metrics and 8 s for logs.
  // Comments prove transport liveness, never the freshness of a sample.
  function waitForBytes(denied = false) {
    clearTimeout(timer);
    // A missing body must not turn a known refusal into a reconnect loop.
    // Give the server a short chance to provide its specific explanation.
    timer = setTimeout(
      () =>
        reconnect(
          denied
            ? Object.assign(new MessageError(phrase('access.denied')), { status: 403 })
            : new MessageError(phrase('client.stream_stopped')),
        ),
      denied ? 3000 : 45000,
    );
  }
  async function follow() {
    if (!current()) return;
    link = new AbortController();
    const { signal } = link;
    waitForBytes();
    try {
      const res = await fetch(apiPath('nodes/' + encodeURIComponent(node) + '/' + resource), {
        headers: headers(),
        signal,
        credentials: 'same-origin',
      });
      if (signal.aborted || !current()) return;
      if (res.status === 403) waitForBytes(true);
      await check(res, session);
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let pending = '';
      for (;;) {
        const { done, value } = await reader.read();
        if (signal.aborted || !current()) return;
        if (done) break;
        waitForBytes();
        pending += value;
        const packets = pending.split('\n\n');
        pending = packets.pop();
        for (const packet of packets) {
          const line = packet.split('\n').find((l) => l.startsWith('data:'));
          if (line && !signal.aborted) receive(JSON.parse(line.slice(5)));
        }
      }
      throw new MessageError(phrase('client.stream_stopped'));
    } catch (error) {
      if (!signal.aborted) reconnect(error);
    }
  }
  follow();
  return () => {
    closed = true;
    stop();
  };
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

export class ReadError extends MessageError {}

// Limit only the reads required to show a page. A successful view retains
// its normal lifetime signal. No deadline is imposed on later actions.
export async function readWithin(scope, milliseconds, read) {
  const { signal } = scope;
  signal.throwIfAborted();
  let cancel;
  const stopped = new Promise((_, reject) => {
    cancel = () => reject(signal.reason);
    signal.addEventListener('abort', cancel, { once: true });
  });
  const timer = setTimeout(
    () => scope.abort(new ReadError(phrase('connection.timeout'))),
    milliseconds,
  );
  try {
    return await Promise.race([read(signal), stopped]);
  } catch (error) {
    if (error.transportError) throw new ReadError(phrase('connection.incomplete'));
    throw error;
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', cancel);
  }
}

// Both switching engines and adding/removing local ports can restart the
// panel listener. Retry only bootstrap reads in the same signed-in tab.
export async function startupRead(path, active = () => true, signal) {
  async function attempt(milliseconds) {
    signal?.throwIfAborted();
    const scope = new AbortController();
    const cancel = () => scope.abort();
    signal?.addEventListener('abort', cancel, { once: true });
    try {
      return await readWithin(scope, milliseconds, (limited) => request(path, {}, limited));
    } finally {
      signal?.removeEventListener('abort', cancel);
    }
  }
  const marker = () =>
    proxyTransition('local')?.request_id || savedJobs().find(([, node]) => node === 'local')?.[0];
  const id = signedIn() && marker();
  if (!id || !['auth/status', 'panel/nodes', 'panel/settings'].includes(path))
    return attempt(15000);
  const session = token;
  const current = () => active() && token === session && marker() === id;
  const until = performance.now() + 60000;
  for (let delay = 500; ; delay = Math.min(delay * 2, 3000)) {
    try {
      return await attempt(5000);
    } catch (error) {
      if (
        !current() ||
        performance.now() >= until ||
        (error.status && error.status < 500 && !(error.status === 404 && !error.apiError))
      )
        throw error;
      window.dispatchEvent(new Event('proxy-reconnecting'));
      await new Promise((resolve) => setTimeout(resolve, delay));
      if (!current()) throw error;
    }
  }
}
