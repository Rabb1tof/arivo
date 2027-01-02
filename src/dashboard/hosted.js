// The per-document key is deliberately ephemeral. A reload must come
// through the signed-in panel again. No panel code runs on this host.
function hostedDashboard(key, labels) {
  history.replaceState(null, '', '/');
  document.querySelector('script[nonce]')?.remove();
  const restart = () => location.replace('/');
  window.addEventListener('pageshow', (e) => {
    if (e.persisted) restart();
  });
  const read = async (data, signal) => {
    const response = await fetch('/traefik-read', {
      method: 'POST',
      mode: 'same-origin',
      credentials: 'same-origin',
      redirect: 'error',
      referrerPolicy: 'same-origin',
      headers: { 'X-Arivo-View': key, 'Content-Type': 'application/json' },
      body: JSON.stringify(data),
      cache: 'no-store',
      signal,
      keepalive: data.resource === 'close',
    });
    if (!response.ok) throw Object.assign(Error(), { status: response.status });
    if (response.status !== 204) return response.json();
  };
  window.addEventListener(
    'pagehide',
    () => {
      void read({ resource: 'close' }).catch(() => {});
    },
    { once: true },
  );
  showDashboard(document.getElementById('dashboard-host'), labels, read, restart);
}
