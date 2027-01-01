// This document is sandboxed without same-origin access. No account data,
// cookie, API client, session storage or network channel is shared with it.
if (window.parent !== window) {
  const connect = (event) => {
    if (
      event.source !== window.parent ||
      event.origin !== location.origin ||
      event.ports.length !== 1 ||
      !(event.data instanceof ArrayBuffer)
    )
      return;
    window.removeEventListener('message', connect);
    const port = event.ports[0];
    const requests = new Map();
    let serial = 0;
    window.APIUrl = '/api/';
    // Traefik stores its preferred color theme locally. This sandbox keeps
    // it in memory only for the lifetime of the frame.
    const memory = new Map();
    Object.defineProperty(window, 'localStorage', {
      value: {
        getItem: (key) => memory.get(String(key)) ?? null,
        setItem: (key, value) => memory.set(String(key), String(value)),
        removeItem: (key) => memory.delete(String(key)),
        clear: () => memory.clear(),
      },
    });
    document.addEventListener(
      'click',
      (e) => {
        const link = e.target.closest?.('a');
        if (link && !link.getAttribute('href')?.startsWith('#')) e.preventDefault();
      },
      true,
    );
    port.onmessage = ({ data }) => {
      const finish = requests.get(data.id);
      if (!finish) return;
      requests.delete(data.id);
      finish(
        new Response(JSON.stringify(data.body ?? {}), {
          status: data.status,
          headers: { 'Content-Type': 'application/json', 'X-Next-Page': String(data.next ?? 1) },
        }),
      );
    };
    window.fetch = async (path, options) => {
      if (
        typeof path !== 'string' ||
        path.length > 1024 ||
        !path.startsWith('/api/') ||
        (options?.method && options.method !== 'GET') ||
        options?.body ||
        requests.size >= 256
      )
        return new Response('{}', { status: 403 });
      const id = ++serial;
      return new Promise((resolve) => {
        requests.set(id, resolve);
        port.postMessage({ id, path });
      });
    };
    const module = URL.createObjectURL(new Blob([event.data], { type: 'text/javascript' }));
    import(module)
      .then(
        () => port.postMessage({ ready: true }),
        () => port.postMessage({ ready: false }),
      )
      .finally(() => URL.revokeObjectURL(module));
  };
  window.addEventListener('message', connect);
}
