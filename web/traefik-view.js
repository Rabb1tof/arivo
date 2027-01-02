// Shared by the standalone page and the restricted, dedicated hostname.
// The official bundle gets a private message port, never a panel credential.
export function showDashboard(host, labels, request, retry, parent) {
  const life = new AbortController();
  const { signal } = life;
  const channel = new MessageChannel();
  const port = channel.port1;
  const waiting = [];
  let inflight = 0;
  let checking;
  let shown = false;
  const active = () => !signal.aborted && host.isConnected;
  const read = async (body) => {
    const deadline = AbortSignal.any([signal, AbortSignal.timeout(16000)]);
    // A few views may briefly share all the proxy read slots. Only retry
    // an explicit capacity refusal. Authentication and writes never retry.
    for (let attempt = 0; ; attempt++) {
      deadline.throwIfAborted();
      try {
        return await request(body, deadline);
      } catch (e) {
        if (e.status !== 429 || attempt >= 3) throw e;
        await new Promise((resolve) => setTimeout(resolve, 250 * 2 ** attempt));
      }
    }
  };
  const check = () => {
    checking ??= read({ resource: 'status' })
      .then((reply) => {
        if (reply?.dashboard !== true) throw Error();
      })
      .finally(() => {
        checking = null;
      });
    return checking;
  };
  host.textContent = labels.loading;
  function end(failed) {
    if (signal.aborted) return;
    life.abort();
    clearTimeout(startup);
    clearInterval(timer);
    waiting.length = 0;
    port.close();
    channel.port2.close();
    host.hidden = false;
    host.replaceChildren();
    if (failed && host.isConnected) {
      const status = document.createElement('p');
      status.setAttribute('role', 'alert');
      status.textContent = labels.denied;
      const button = document.createElement('button');
      button.dataset.action = 'retry';
      button.textContent = labels.retry;
      button.addEventListener('click', retry, { once: true });
      host.append(status, button);
      button.focus();
    }
  }
  const fail = () => end(true);
  const startup = setTimeout(fail, 30000);
  const timer = setInterval(() => {
    if (!active()) end(false);
    else if (!document.hidden) void check().catch(fail);
  }, 10000);
  parent?.addEventListener('abort', () => end(false), { once: true, signal });
  window.addEventListener('session-ended', fail, { signal });
  window.addEventListener('pagehide', () => end(false), { signal });
  document.addEventListener(
    'visibilitychange',
    () => {
      if (document.hidden) host.hidden = true;
      else if (active())
        void check()
          .then(() => {
            if (active() && !document.hidden) {
              host.hidden = false;
              pump();
            }
          })
          .catch(fail);
    },
    { signal },
  );
  const pump = () => {
    while (active() && !document.hidden && !host.hidden && waiting.length && inflight < 3) {
      const { id, path } = waiting.shift();
      inflight++;
      read({ resource: 'api', path })
        .then((reply) => {
          if (active()) port.postMessage({ id, body: reply.data, next: reply.next, status: 200 });
        })
        .catch(fail)
        .finally(() => {
          inflight--;
          pump();
        });
    }
  };
  port.onmessage = ({ data }) => {
    if (!active()) return;
    if (data?.ready === true && !shown) {
      clearTimeout(startup);
      shown = true;
      return;
    }
    if (
      !Number.isSafeInteger(data?.id) ||
      typeof data?.path !== 'string' ||
      !data.path.startsWith('/api/') ||
      data.path.length > 1024 ||
      waiting.length >= 256
    )
      return fail();
    waiting.push({ id: data.id, path: data.path });
    pump();
  };
  void check()
    .then(() => read({ resource: 'script' }))
    .then(({ script }) => {
      if (!active()) return;
      const code = Uint8Array.from(atob(script), (ch) => ch.charCodeAt(0));
      const frame = document.createElement('iframe');
      frame.id = 'traefik-dashboard';
      frame.title = labels.title;
      frame.setAttribute('sandbox', 'allow-scripts');
      frame.referrerPolicy = 'no-referrer';
      frame.addEventListener(
        'load',
        () => {
          // The target has an opaque origin. Transfer only to this exact frame.
          if (active())
            frame.contentWindow.postMessage(code.buffer, '*', [channel.port2, code.buffer]);
        },
        { once: true },
      );
      frame.src = '/traefik-frame';
      host.replaceChildren(frame);
    })
    .catch(fail);
}
