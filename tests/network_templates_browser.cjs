const assert = require('node:assert/strict');

module.exports = async ({ page, nav, shot, assertNoOverflow, saveCoverage }) => {
  const view = page.viewportSize();
  const by = (s) => page.locator(s);
  const act = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const field = (k) => by('#deploy-form [name="' + k + '"]');
  const submit = () => by('#deploy-form [type=submit]').click();
  const pick = async (id) => {
    await nav('projects');
    await act('go', 'templates').click();
    await by('.recipe-card[data-id="' + id + '"]').click();
    await by('.recipe-setup').waitFor();
  };
  const routes =
    /\/nodes\/local\/(?:projects|proxy|templates|dns-options|ports|preview|deploy|verify-instance|installed-recipe)$/;
  const projects = [],
    checks = [],
    previews = [],
    writes = [];
  let catalog;
  await page.route(routes, async (route) => {
    const op = route.request().url().split('/').pop();
    const d = route.request().postDataJSON();
    const send = (json) => route.fulfill({ json });
    if (op === 'projects') return send(projects);
    if (op === 'templates') {
      catalog = await (await route.fetch()).json();
      return send(catalog);
    }
    if (op === 'proxy')
      return send({ ...(await (await route.fetch()).json()), engine: 'caddy', managed: true });
    if (op === 'dns-options')
      return send({
        interfaces: [
          {
            interface: 'eth1',
            address: '192.168.10.1',
            tcp_busy: true,
            udp_busy: false,
            owners: ['systemd-resolved.service', 'Unknown process'],
            owners_labels: [null, { key: 'server.port.unknown', args: {} }],
          },
          { interface: 'wg0', address: '10.20.0.1', tcp_busy: false, udp_busy: false },
        ],
      });
    if (op === 'ports')
      return send({
        ...(await (await route.fetch()).json()),
        dns: projects.filter((p) => p.dns).map((p) => ({ id: p.id, dns: p.dns, running: true })),
      });
    if (op === 'verify-instance') {
      checks.push(d);
      return send(true);
    }
    if (op === 'installed-recipe') {
      return send(catalog.find((t) => t.id === projects.find((p) => p.id === d.id).template));
    }
    const t = catalog.find((entry) => entry.id === d.config.template);
    if (op === 'preview') {
      previews.push(d);
      return send({
        hash: t.hash,
        service: 'app',
        services: t.id === 'headscale' ? ['app'] : ['app', 'dns'],
        changes: [],
        bind: d.config.bind,
      });
    }
    if (op === 'deploy') {
      writes.push(d);
      const { env, ...rest } = d.config;
      const app = {
        ...rest,
        id: rest.project + ':prod',
        variables: Object.keys(env),
        template_hash: t.hash,
        runtime: {
          release: 'a'.repeat(32),
          running: true,
          primary: 'docker:arivo-0123456789abcdef-app-1',
          targets: ['docker:arivo-0123456789abcdef-app-1'],
          changed: 1770000000,
        },
      };
      projects.push(app);
      return send(app);
    }
  });
  try {
    await saveCoverage(true);
    await pick('adguard-home');
    assert.equal(await field('expose').isVisible(), false);
    assert.equal(await field('domains').isVisible(), false);
    assert.equal(await field('recipe.ADMIN_PASSWORD').getAttribute('type'), 'password');
    const secret = await field('recipe.ADMIN_PASSWORD').inputValue();
    await field('dnsIP').selectOption('192.168.10.1');
    await by('#dns-status')
      .getByText(/занят.*TCP.*systemd-resolved/s)
      .waitFor();
    await field('dnsClients').fill('10.20.0.3');
    await field('dnsConfirm').check();
    await submit();
    await by('#deploy-form [role=alert]')
      .getByText(/Порт 53 занят/)
      .waitFor();
    assert.equal(previews.length, 0);
    for (const [tag, warning, processName] of [
      ['de', 'Port 53 ist belegt', 'Unbekannter Prozess'],
      ['en', 'Port 53 is in use', 'Unknown process'],
      ['ru', 'Порт 53 занят', 'Процесс не определён'],
    ]) {
      await require('./draft_language.cjs')(page, tag);
      assert((await by('#deploy-form [role=alert]').first().innerText()).includes(warning));
      assert.match(await by('#dns-status').innerText(), /TCP.*systemd-resolved/s);
      assert((await by('#dns-status').innerText()).includes(processName));
      assert.equal(await field('dnsIP').inputValue(), '192.168.10.1');
      assert(await field('dnsConfirm').isChecked());
      assert.equal(previews.length, 0);
      assert.equal(writes.length, 0);
    }
    await field('dnsIP').selectOption('10.20.0.1');
    assert.equal(await field('dnsConfirm').isChecked(), false);
    await field('dnsClients').fill('10.20.0.3, 10.77.0.0/24');
    await submit();
    await by('#deploy-form [role=alert]')
      .getByText(/подтвердите список/)
      .waitFor();
    assert.equal(previews.length, 0);
    await field('dnsConfirm').check();
    for (const tag of ['de', 'en', 'ru']) {
      await require('./draft_language.cjs')(page, tag);
      assert.equal(await field('dnsIP').inputValue(), '10.20.0.1');
      assert.equal(await field('dnsClients').inputValue(), '10.20.0.3, 10.77.0.0/24');
      assert(await field('dnsConfirm').isChecked());
      assert(
        await field('recipe.ADMIN_PASSWORD').evaluate(
          (el, m) => el.value === m && el.type === 'password',
          secret,
        ),
      );
      assert.equal(previews.length, 0);
      assert.equal(writes.length, 0);
    }
    await page.setViewportSize({ width: 320, height: 690 });
    await assertNoOverflow(page);
    await field('dnsIP').scrollIntoViewIfNeeded();
    await shot('adguard-network-mobile');
    await submit();
    await by('#deploy-form[data-preview=confirmed]').waitFor();
    assert.deepEqual(previews[0].config.dns, {
      interface: 'wg0',
      address: '10.20.0.1',
      clients: ['10.20.0.3', '10.77.0.0/24'],
      confirm: true,
    });
    assert.equal(writes.length, 0);
    await by('#map-preview')
      .getByText(/TCP и UDP 53/)
      .waitFor();
    await submit();
    await by('#view').getByText('DNS для локальной сети и VPN').waitFor();
    assert.equal(writes[0].config.publish, 0);
    assert.deepEqual(writes[0].config.domains, []);
    assert(!JSON.stringify(projects).includes(secret));
    assert(
      !(await page.evaluate(
        (s) => JSON.stringify([document.body.innerText, localStorage, sessionStorage]).includes(s),
        secret,
      )),
    );
    await assertNoOverflow(page);
    await act('go', 'ports').click();
    await by('#view').getByText('AdGuard Home · adguard-home:prod').waitFor();
    await assertNoOverflow(page);
    await page.setViewportSize(view);
    await shot('adguard-port-rules');
    await act('redeploy', projects[0].id).click();
    await field('dnsClients').waitFor();
    assert.equal(await field('dnsClients').inputValue(), '10.20.0.3, 10.77.0.0/24');
    assert(!(await field('dnsConfirm').isChecked()));

    await pick('headscale');
    await field('domains').fill('vpn.example.test');
    assert.equal(await field('expose').isVisible(), false);
    await submit();
    await by('#deploy-form[data-preview=confirmed]').waitFor();
    assert.equal(previews.at(-1).config.health, '/health');
    assert.deepEqual(previews.at(-1).config.domains, ['vpn.example.test']);
    await submit();
    await act('headscale-verify').click();
    await by('[data-headscale]')
      .getByText(/Сертификат принят/)
      .waitFor();
    assert.equal(checks[0].id, 'headscale:prod');
    assert.equal(checks[0].release, projects[1].runtime.release);
    await by('[data-headscale]').getByText('Подключить первое устройство').click();
    const clients = by('[data-headscale]').getByRole('button', { name: 'Открыть список клиентов' });
    await clients.waitFor();
    assert.equal(await clients.getAttribute('data-id'), 'headscale|headscale:prod');
    await by('[data-headscale]').getByText('Получить приглашение через SSH').click();
    assert((await by('[data-headscale]').textContent()).includes('--auth-key=file:'));
    await by('[data-headscale]').scrollIntoViewIfNeeded();
    await shot('headscale-verified');
    await page.setViewportSize({ width: 375, height: 780 });
    await assertNoOverflow(page);
    await by('[data-headscale]').scrollIntoViewIfNeeded();
    await shot('headscale-mobile');
    console.log(
      'ok  network templates, private DNS scope, explicit port confirmation and HTTPS check',
    );
  } finally {
    await page.unroute(routes);
    await page.setViewportSize(view);
    await saveCoverage(true);
  }
};
