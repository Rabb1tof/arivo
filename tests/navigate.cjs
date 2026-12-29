// Use visible navigation, including the server selector in the header and
// the second-level links. Check the selected item after each transition.
module.exports = async function navigate(page, id) {
  const group = {
    domains: 'traffic',
    security: 'events',
    journal: 'events',
    requests: 'events',
    jobs: 'cleanup',
    backups: 'cleanup',
    alerts: 'integrations',
    updates: 'cleanup',
    deliveries: 'events',
  }[id];
  const by = (s) => page.locator(s);
  const ready = async () => by('#view[aria-busy]').waitFor({ state: 'detached' });
  if (id === 'nodes') {
    await by('#side [data-rail][data-id=nodes]').click();
    await by('#side [data-id=nodes][aria-current=page]').waitFor();
    await by('#head h1').filter({ hasText: 'Серверы' }).waitFor();
    await by('#fleet-count').waitFor();
  } else {
    const primary = group || id;
    await by('#side [data-rail][data-id="' + primary + '"]').click();
    await by('#side [aria-current=page][data-id="' + primary + '"]').waitFor();
    await ready();
    if (group) {
      const tab = by('#view .section-links [data-id="' + id + '"]');
      await tab.click();
      await by('#view .section-links [aria-pressed=true][data-id="' + id + '"]').waitFor();
    }
  }
  await ready();
};
