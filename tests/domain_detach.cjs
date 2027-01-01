// A separate tab and per-node address books. The shared fixture serves only
// local assets and canned responses, rejecting any request outside the panel.
const assert = require('node:assert/strict');
const chooseInDialog = require('./dialog_language.cjs');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');

module.exports = async function domainDetach(browser) {
  const page = await browser.newPage({ viewport: { width: 1320, height: 900 }, locale: 'ru-RU' });
  page.setDefaultTimeout(6500);
  const api = await fixture(page);
  const hits = await startCoverage(page, 'domain-detach');
  const nodes = ['local', 'edge', 'watch'].map((id) => ({
    id,
    name: 'Server ' + id,
    local: id === 'local',
    online: true,
    control: id !== 'watch',
    version: '0.3.3',
  }));
  const names = ['site.test', 'a.site.test', 'b.site.test', 'c.site.test'];
  const app = {
    id: 'site:prod',
    project: 'site',
    instance: 'prod',
    method: 'compose',
    port: 8080,
    publish: 18080,
    server_ip: '192.0.2.10',
    bind: 18081,
    version: 'v1',
    variables: ['SECRET'],
    source: 'compose.yaml',
    paths: [{ prefix: '/api', service: 'api', port: 9000 }],
    domains: names,
    redirect_aliases: true,
    runtime: { running: true, changed: 1700000000, targets: ['docker:web'] },
  };
  const recipe = {
    ...app,
    id: 'flow:dev',
    project: 'flow',
    instance: 'dev',
    template: 'n8n',
    domains: ['flow.test', 'alias.flow.test'],
    publish: 0,
    runtime: { ...app.runtime, running: false },
  };
  const rules = [
    { host: 'mail.test', kind: 'http', target: 'docker:mail', port: 8090, enabled: true },
    { host: 'tls.test', kind: 'tcp', target: 'site:prod', port: 8080, enabled: false },
  ];
  const db = Object.fromEntries(
    nodes.map(({ id }) => [
      id,
      structuredClone({
        apps: [app, recipe],
        routes: rules,
        catalog: ['free.test'],
      }),
    ]),
  );
  const writes = [];
  let hold;
  await page.addInitScript((host) => {
    if (location.origin === host)
      sessionStorage.setItem(
        'arivo-session',
        JSON.stringify({ tab: 's'.repeat(43), node: 'local' }),
      );
  }, origin);
  await page.route(origin + '/api/v1/auth/language', (r) =>
    r.fulfill({ json: r.request().postDataJSON() }),
  );
  await page.route(origin + '/api/v1/panel/nodes', (r) => r.fulfill({ json: nodes }));
  await page.route(origin + '/api/v1/panel/domain-catalog', async (r) => {
    const data = r.request().postDataJSON();
    const { catalog } = db[data.node];
    if (data.action) {
      writes.push({ op: 'catalog', ...data });
      if (hold) await hold.promise;
      if (data.action === 'add')
        for (const host of data.names) if (!catalog.includes(host)) catalog.push(host);
    }
    return r.fulfill({ json: { names: catalog, zones: [] } });
  });
  await page.route(origin + '/api/v1/nodes/*/*', (r) => {
    const [node, op] = new URL(r.request().url()).pathname.split('/').slice(-2);
    const { apps, routes } = db[node];
    if (op === 'projects') return r.fulfill({ json: apps });
    if (op === 'domains')
      return r.fulfill({
        json: apps.flatMap((p) =>
          p.domains.map((host) => ({
            host,
            instance: p.id,
            enabled: p.runtime.running,
            external: node === 'edge',
          })),
        ),
      });
    if (op === 'proxy') return r.fulfill({ json: { engine: 'traefik', routes, running: true } });
    if (!['bind-domains', 'route-delete'].includes(op)) return r.fallback();
    const { request_id, ...body } = r.request().postDataJSON();
    writes.push({ op, node, ...body });
    if (!request_id) return r.fulfill({ status: 400, json: { error: 'Missing request id' } });
    if (op === 'route-delete') {
      const index = routes.findIndex((e) => e.host === body.host);
      if (index >= 0) routes.splice(index, 1);
      return r.fulfill({ json: { summary: 'Готово' } });
    }
    const p = apps.find((a) => a.id === body.id);
    if (JSON.stringify(p.domains) !== JSON.stringify(body.previous_domains))
      return r.fulfill({ status: 400, json: { error: 'Домены уже изменились' } });
    p.domains = body.domains;
    if (p.domains.length < 2) p.redirect_aliases = false;
    return r.fulfill({ json: p });
  });
  const by = (s) => page.locator(s);
  const modal = by('#modal[open]');
  const go = (hash) => page.goto(origin + '/#' + hash);
  const action = (host, op = 'unlink') => by(`[data-action="${op}"][data-id="${host}"]`);
  const confirm = () => modal.locator('[data-action=confirm]').click();
  const close = async () => {
    await page.keyboard.press('Escape');
    await modal.waitFor({ state: 'hidden' });
  };
  const choose = async (host, target, node = 'local', op = 'unlink') => {
    const button = action(host, op);
    assert.equal(await button.innerText(), 'Отвязать');
    await button.click();
    const text = await modal.innerText();
    for (const part of [host, target, 'Server ' + node, 'DNS'])
      assert.ok(text.includes(part), 'Missing confirmation detail ' + part);
  };
  const saved = (host, node = 'local') => ({
    op: 'catalog',
    node,
    action: 'add',
    names: [host],
    zones: false,
  });
  const binding = async (host, previous, domains, id = app.id, node = 'local') => {
    await confirm();
    await modal.waitFor({ state: 'hidden' });
    await action(host).waitFor({ state: 'detached' });
    assert.deepEqual(writes.splice(0), [
      saved(host, node),
      { op: 'bind-domains', node, id, domains, previous_domains: previous },
    ]);
  };
  const switchNode = async (node) => {
    await by('.nodeSelect').selectOption(node, { force: true });
    await by('#view[aria-busy]').waitFor({ state: 'detached' });
    assert.equal(await by('.nodeSelect').inputValue(), node);
  };
  try {
    await go('project/site%3Aprod');
    await by('.projectHeader').waitFor();
    assert.equal(await by('[data-action=unlink]').count(), 4, 'Only HTTPS domains can be detached');
    await choose(names[1], app.id);
    await close();
    assert.deepEqual(writes, []);
    await page.setViewportSize({ width: 360, height: 760 });
    await choose(names[0], app.id);
    assert.ok(
      await modal.evaluate(
        (d) =>
          d.scrollWidth <= d.clientWidth + 1 &&
          document.documentElement.scrollWidth <= innerWidth + 1,
      ),
    );
    const primary = modal.locator('[name=next_primary]');
    assert.equal(await primary.inputValue(), names[1]);
    await primary.selectOption(names[3]);
    const options = await primary.locator('option').allTextContents();
    for (const [tag, title] of [
      ['de', 'Domainzuordnung aufheben?'],
      ['en', 'Unlink domain?'],
      ['ru', 'Отвязать домен?'],
    ]) {
      await chooseInDialog(page, tag);
      assert.equal(await modal.locator('h2').innerText(), title);
      assert.equal(await primary.inputValue(), names[3]);
      assert.deepEqual(await primary.locator('option').allTextContents(), options);
      assert((await modal.innerText()).includes(names[0]));
      assert.deepEqual(writes, []);
      assert(
        await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'unbind width ' + tag,
      );
    }
    // A name created at deploy time may not yet be in the catalog.
    await page.route(
      origin + '/api/v1/panel/domain-catalog',
      (r) => r.fulfill({ status: 400, json: { error: 'Каталог заполнен' } }),
      { times: 1 },
    );
    await confirm();
    await modal.locator('[role=alert]').filter({ hasText: 'Каталог заполнен' }).waitFor();
    assert.deepEqual(writes, []);
    assert.equal(await primary.inputValue(), names[3]);
    assert.ok(await primary.isEnabled());
    const promoted = [names[3], names[1], names[2]];
    await binding(names[0], names, promoted);
    await page.setViewportSize({ width: 1320, height: 900 });
    assert.equal(
      await by('.projectHeader .service-link').getAttribute('href'),
      'https://' + names[3],
    );
    await by('.service-address').filter({ hasText: '18080' }).first().waitFor();
    assert.deepEqual(db.local.apps[0], { ...app, domains: promoted });
    console.log(
      'ok  detach_instance_cancel_promote_selected_alias_preserve_port_and_remaining_order',
    );

    await go('domains/app');
    await by('.domain-entry').first().waitFor();
    await choose(names[1], app.id);
    db.local.apps[0].domains.reverse();
    await confirm();
    await modal
      .locator('[role=alert]')
      .filter({ hasText: /изменил/ })
      .waitFor();
    assert.deepEqual(writes, []);
    db.local.apps[0].domains.reverse();
    await close();
    await choose(names[1], app.id);
    await binding(names[1], promoted, [names[3], names[2]]);
    await choose(names[3], app.id);
    assert.ok((await modal.innerText()).includes(names[2]));
    await binding(names[3], [names[3], names[2]], [names[2]]);
    await choose(names[2], app.id);
    assert.match(await modal.innerText(), /последн/i);
    await binding(names[2], [names[2]], []);
    await go('domains/free');
    for (const host of [...names, 'free.test']) await action(host, 'assign-name').waitFor();
    assert.deepEqual(db.local.apps[0], { ...app, domains: [], redirect_aliases: false });
    console.log('ok  detach_rejects_stale_order_and_returns_last_domain_to_catalog');

    await go('project/flow%3Adev');
    await by('.projectHeader').waitFor();
    assert.equal(await action(recipe.domains[0]).count(), 0);
    await by('[aria-label="Почему нельзя отвязать основной домен"]').click();
    await by('[role=tooltip]')
      .filter({ hasText: /настройк.*запуска/i })
      .waitFor();
    await page.keyboard.press('Escape');
    await choose(recipe.domains[1], recipe.id);
    await binding(recipe.domains[1], recipe.domains, [recipe.domains[0]], recipe.id);
    console.log('ok  detach_stopped_template_alias_without_replacing_required_primary');

    await go('domains/routes');
    await choose(rules[0].host, rules[0].target, 'local', 'delete-route');
    db.local.routes[0].port++;
    await confirm();
    await modal
      .locator('[role=alert]')
      .filter({ hasText: /изменил/ })
      .waitFor();
    await close();
    assert.deepEqual(writes, []);
    db.local.routes[0].port--;
    for (const { host, ...expected } of rules) {
      await choose(host, expected.target, 'local', 'delete-route');
      assert.ok((await modal.innerText()).includes(String(expected.port)));
      await confirm();
      await action(host, 'delete-route').waitFor({ state: 'detached' });
      assert.deepEqual(writes.splice(0), [
        saved(host),
        { op: 'route-delete', node: 'local', host, expected },
      ]);
    }
    console.log('ok  detach_external_http_and_parked_tcp_checks_exact_binding');

    await switchNode('edge');
    db.edge.apps[0].domains = ['last.edge.test'];
    await go('project/site%3Aprod');
    await choose('last.edge.test', app.id, 'edge');
    assert.match(await modal.innerText(), /внешн.*прокси/i);
    await binding('last.edge.test', ['last.edge.test'], [], app.id, 'edge');
    await by('.projectHeader .service-link[href="http://192.0.2.10:18080"]').waitFor();
    db.edge.apps[0] = structuredClone(app);
    await go('domains/app');
    await choose(names[1], app.id, 'edge');
    assert.match(await modal.innerText(), /внешн.*прокси/i);
    nodes[1].control = false;
    await confirm();
    await modal
      .locator('[role=alert]')
      .filter({ hasText: /управления/ })
      .waitFor();
    assert.deepEqual(writes, []);
    nodes[1].control = true;
    await close();
    await choose(names[1], app.id, 'edge');
    hold = Promise.withResolvers();
    const wait = page.waitForRequest(
      (req) => req.url().endsWith('/domain-catalog') && req.postDataJSON().action === 'add',
    );
    await confirm();
    await wait;
    await close();
    await switchNode('watch');
    const returned = page.waitForResponse(origin + '/api/v1/panel/domain-catalog');
    hold.resolve();
    await (await returned).finished();
    await go('project/site%3Aprod');
    await by('.projectHeader').waitFor();
    assert.equal(await by('[data-action=unlink],[data-action=instance-domains]').count(), 0);
    await go('domains/app');
    await by('.domain-entry').first().waitFor();
    assert.equal(await by('[data-action=unlink],[data-action=edit-domain]').count(), 0);
    await go('domains/routes');
    await by('.extra-route').first().waitFor();
    assert.equal(await by('[data-action=delete-route]').count(), 0);
    assert.deepEqual(writes, [saved(names[1], 'edge')]);
    assert.deepEqual(db.edge.apps[0].domains, names);
    assert.deepEqual(db.watch.apps[0].domains, names);
    assert.equal(api.commands('deploy').length + api.commands('lifecycle').length, 0);
    api.check();
    await hits();
    console.log('ok  detach_ignores_late_catalog_after_node_switch_and_hides_observer_controls');
  } finally {
    hold?.resolve();
    await page.close();
  }
};
