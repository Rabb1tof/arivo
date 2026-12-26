// End-to-end UI behavior with controlled node replies. Real systemd
// installations and actual TLS listeners are exercised by ci_proxy.sh.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const { fixture, origin } = require('./control_fixture.cjs');

async function run() {
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1366, height: 880 }, locale: 'ru-RU' });
    page.setDefaultTimeout(7500);
    const api = await fixture(page);
    const hits = await require('./ui_coverage.cjs').startCoverage(page, 'proxy');
    const by = (s) => page.locator(s);
    const act = (name, id = '') =>
      by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '')).first();
    const snap = async (label) => {
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        label,
      );
      if (process.env.ARIVO_SCREENSHOTS)
        await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
    };
    const submit = (selector) =>
      by('form[data-form="' + selector + '"] button[type=submit]').click();
    let directApp;
    const mutations = [];
    const saved = [],
      requests = [];
    let engine = 'caddy',
      pending = null,
      trial = null;
    const nodes = [
      { id: 'local', name: 'Central', local: true, online: true, control: true, version: '0.3.0' },
      { id: 'edge', name: 'Edge', local: false, online: true, control: true, version: '0.3.0' },
      {
        id: 'watch',
        name: 'Observer',
        local: false,
        online: true,
        control: false,
        version: '0.3.0',
      },
    ];
    await page.route(origin + '/api/v1/panel/nodes', (r) => r.fulfill({ json: nodes }));
    await page.route(origin + '/api/v1/panel/domain-catalog', (r) =>
      r.request().postDataJSON().node === 'edge'
        ? r.fulfill({ json: { names: ['busy.edge.test', 'parked.edge.test'], zones: [] } })
        : r.fallback(),
    );
    await page.route(origin + '/api/v1/nodes/*/*', async (r) => {
      const req = r.request(),
        [node, op] = new URL(req.url()).pathname.split('/').slice(-2);
      if (op === 'projects' && engine === 'traefik' && node === 'local') {
        return r.fulfill({
          json: [
            {
              id: 'site:prod',
              project: 'site',
              instance: 'prod',
              port: 8080,
              domains: [],
              runtime: { running: true },
            },
            {
              id: 'vpn:prod',
              project: 'vpn',
              instance: 'prod',
              template: '3x-ui',
              port: 2053,
              domains: [],
              runtime: { running: true, tcp_targets: { 9443: '172.20.0.2:9443' } },
            },
          ],
        });
      }
      if (engine === 'none' && node === 'local') {
        const data = req.postDataJSON();
        if (op === 'projects') return r.fulfill({ json: directApp ? [directApp] : [] });
        if (op === 'port-status')
          return r.fulfill({
            json:
              data.port === 18081
                ? { available: false, message: 'Порт 18081 занят', suggestion: 18080 }
                : { available: true, port: data.port },
          });
        if (op === 'deploy') {
          mutations.push(data);
          directApp = {
            ...data.config,
            id: 'direct:prod',
            version: 'v2',
            direct: true,
            local_port: 18080,
            variables: [],
            server_ip: '192.0.2.9',
            runtime: {
              endpoint: '127.0.0.1:18080',
              targets: ['docker:front'],
              primary: 'docker:front',
              running: true,
              changed: Math.floor(Date.now() / 1000),
            },
          };
          return r.fulfill({ json: directApp });
        }
        if (op === 'bind-domains') {
          mutations.push(data);
          directApp = {
            ...directApp,
            direct: true,
            local_port: 18080,
            runtime: { ...directApp.runtime, endpoint: '127.0.0.1:18080' },
            publish: data.publish,
            direct_public: !!data.direct_public,
          };
          return r.fulfill({ json: directApp });
        }
      }
      if (
        ![
          'proxy',
          'proxy-preview',
          'proxy-apply',
          'proxy-confirm',
          'proxy-cancel',
          'proxy-ca',
          'route-save',
          'route-delete',
          'route-check',
          'services',
        ].includes(op)
      )
        return r.fallback();
      const data = req.postDataJSON();
      requests.push({ node, op, data });
      const time = Math.floor(Date.now() / 1000);
      let json = {};
      if (op === 'proxy' && node === 'edge')
        return r.fulfill({
          json: {
            engine: 'traefik',
            routes: [
              { host: 'busy.edge.test', kind: 'tcp', enabled: true },
              { host: 'parked.edge.test', kind: 'tcp', enabled: false },
            ],
          },
        });
      if (op === 'proxy') {
        json = {
          engine,
          local_ca: engine !== 'none',
          running: engine !== 'none',
          version: engine === 'caddy' ? '2.11.8' : '3.8.3',
          pinned_version: engine === 'caddy' ? '2.11.9' : '3.8.3',
          time,
          pending,
          trial,
          routes: saved,
          sites: [{ host: 'app.example.test' }, { host: ':18080' }],
          conflicts: [],
        };
      } else if (op === 'services') {
        json = {
          items: [
            { id: 'docker:mail', name: 'mail', manage: true, running: true },
            { id: 'docker:cache', name: 'cache', manage: false, running: true },
          ],
        };
      } else if (op === 'proxy-ca') {
        json = {
          pem: '-----BEGIN CERTIFICATE-----\nQA\n-----END CERTIFICATE-----\n',
          sha256: 'F'.repeat(64),
        };
      } else if (op === 'proxy-preview') {
        assert.equal(node, 'local');
        const blockers = saved
          .filter((e) => e.kind === 'tcp' && e.enabled && data.engine !== 'traefik')
          .map((r) => 'Отключите TCP по SNI · ' + r.host);
        json = {
          key: 'test-plan-' + data.engine,
          from: engine,
          engine: data.engine,
          blockers,
          routes: data.engine === 'none' ? [] : ['app.example.test', 'demo.example.org', ':18080'],
          certificates:
            data.engine === 'none'
              ? []
              : [
                  {
                    host: 'demo.example.org',
                    expires: Date.UTC(2031, 4, 2) / 1000,
                    renewal_due: false,
                    transfer: true,
                  },
                ],
          local_ca: true,
          restart: true,
        };
      } else if (op === 'proxy-apply') {
        assert.equal(data.acknowledged, true);
        assert.equal(data.key, 'test-plan-' + data.engine);
        trial = data.engine;
        pending = {
          kind: 'proxy',
          ticket: 'confirm-engine',
          deadline: time + 150,
          summary: 'Ожидание',
        };
        json = { pending };
      } else if (op === 'proxy-confirm' || op === 'proxy-cancel') {
        assert.equal(data.ticket, pending.ticket);
        if (op === 'proxy-confirm') engine = trial;
        trial = pending = null;
        json = { summary: 'Готово' };
      } else if (op === 'route-check') {
        json = { reachable: true };
      } else {
        const old = saved.findIndex((x) => x.host === (data.previous || data.host));
        if (old !== -1) saved.splice(old, 1);
        if (op === 'route-save') saved.push({ ...data, reachable: data.enabled });
        json = { summary: 'Сохранено' };
      }
      return r.fulfill({ json });
    });
    await page.addInitScript((host) => {
      if (location.origin === host)
        sessionStorage.setItem(
          'arivo-session',
          JSON.stringify({
            tab: 's'.repeat(43),
            node: new URL(location.href).searchParams.get('server') || 'local',
          }),
        );
    }, origin);
    await page.goto(origin + '/#proxy');
    await by('.gateway-main').waitFor();
    assert.match(await by('.gateway-main h2').innerText(), /2\.11\.8/);
    assert.match(await by('.gateway-main').innerText(), /2\.11\.9/);
    await act('reload-proxy').click();
    await by('.engine-option[aria-pressed=true][data-id=caddy]').waitFor();
    await snap('proxy');
    const [file] = await Promise.all([
      page.waitForEvent('download'),
      act('download-proxy-ca').click(),
    ]);
    assert.equal(file.suggestedFilename(), 'arivo-test-ca.crt');
    await by('#ca-digest').filter({ hasText: 'SHA-256' }).waitFor();
    const blob = file.url();
    assert.ok(blob.startsWith('blob:' + origin + '/'));
    // Stay on this document. A navigation would also invalidate the blob URL.
    const certificate = await page.evaluate(async (url) => {
      const pem = await (await fetch(url)).text();
      await new Promise((resolve) => setTimeout(resolve, 3100));
      try {
        await fetch(url);
        return { pem, revoked: false };
      } catch (error) {
        return { pem, revoked: error instanceof TypeError };
      }
    }, blob);
    assert.match(certificate.pem, /BEGIN CERTIFICATE/);
    assert.ok(certificate.revoked, 'The downloaded CA object URL must expire after 3 seconds');
    console.log('ok  downloaded_ca_blob_revoked_before_navigation');

    const planUrl = origin + '/api/v1/nodes/local/proxy-preview';
    let releasePreview;
    const held = new Promise((resolve) => {
      releasePreview = resolve;
    });
    await page.route(
      planUrl,
      async (route) => {
        await held;
        await route.fallback();
      },
      { times: 1 },
    );
    const previous = await act('choose-proxy', 'traefik').elementHandle();
    try {
      await Promise.all([page.waitForRequest(planUrl), previous.click()]);
      if (!(await by('.nodeSelect').isVisible())) await act('rail').click();
      await by('.nodeSelect').selectOption('watch');
      await by('.hero').waitFor();
      assert.equal(await by('.nodeSelect').inputValue(), 'watch');
    } finally {
      releasePreview();
    }
    // Wait until the old click handler has processed the delayed response.
    await page.waitForFunction((button) => !button.hasAttribute('data-pending'), previous);
    await previous.dispose();
    assert.equal(await by('#modal[open], #toast.show, .page-error').count(), 0);
    assert.equal(requests.filter((r) => r.op === 'proxy-preview').length, 1);
    assert.equal(requests.filter((r) => r.op === 'proxy-apply').length, 0);
    console.log('ok  late_proxy_plan_ignored_after_node_change');
    await hits(true);
    await page.goto(origin + '/?server=local#proxy');
    await by('.gateway-main').waitFor();
    await act('gateway-routes').click();
    await act('new-route', 'tcp').click();
    await by('#modal').filter({ hasText: 'нужен Traefik' }).waitFor();
    assert.equal(requests.filter((r) => r.op === 'proxy-apply').length, 0);
    await by('#modal [data-action=go][data-id=proxy]').click();
    const change = async (mode, commit) => {
      await act('choose-proxy', mode).click();
      const acknowledge = by('#modal [name=ack]');
      await acknowledge.waitFor();
      if (mode === 'traefik') {
        const certs = by('#modal [data-certificate-review]');
        await certs.locator('summary').click();
        assert.match(await certs.innerText(), /demo\.example\.org/);
        assert.match(await certs.innerText(), /Перенос.+2031/);
        assert.match(await by('#modal').innerText(), /TCP 80/);
        assert.doesNotMatch(await by('#modal').innerText(), /PRIVATE KEY/);
        await snap('proxy-certificate-plan');
      }
      assert.equal(await acknowledge.isChecked(), false);
      await submit('switch-proxy');
      assert.equal(trial, null);
      await acknowledge.check();
      await submit('switch-proxy');
      await by('.proxy-pending').waitFor();
      await snap('proxy-trial');
      await hits(true);
      await page.reload();
      await by('#proxy-deadline').filter({ hasText: 'До возврата' }).waitFor();
      await act(commit ? 'keep-switch' : 'undo-switch').click();
      await by('.proxy-pending').waitFor({ state: 'detached' });
      await by('.engine-option[aria-pressed=true][data-id=' + engine + ']').waitFor();
    };
    await change('traefik', false);
    assert.equal(engine, 'caddy');
    await change('traefik', true);
    assert.equal(engine, 'traefik');
    console.log('ok  proxy_switch_disclaimer_confirm_or_rollback_after_refresh');
    await act('gateway-routes').click();
    await act('new-route', 'tcp').click();
    const f = by('[data-form=save-route]');
    const field = (k) => f.locator('[name="' + k + '"]');
    assert.equal(await field('target').locator('option[value="docker:cache"]').count(), 0);
    await field('target').selectOption('vpn:prod');
    assert.equal(await field('port').inputValue(), '9443');
    assert.doesNotMatch(
      await field('target').locator('option[value="vpn:prod"]').innerText(),
      /2053/,
    );
    await field('target').selectOption('site:prod');
    assert.equal(await field('port').inputValue(), '8080');
    await field('saved_domain').selectOption('example.test');
    assert.equal(await field('host').inputValue(), 'example.test');
    await field('host').fill('TLS.Gateway.Test.');
    await snap('tls-route-dialog');
    await submit('save-route');
    await by('[data-rule="tls.gateway.test"]').waitFor();
    await act('inspect-route').click();
    await by('.extra-route [role=status]').filter({ hasText: 'принимает' }).waitFor();
    await act('new-route', 'http').click();
    await field('host').fill('mail.test');
    await field('port').fill('8080');
    await submit('save-route');
    await act('edit-route', 'mail.test').click();
    await field('host').fill('changed.test');
    await submit('save-route');
    await by('[data-rule="changed.test"]').waitFor();
    assert.equal(saved.length, 2);
    await page.setViewportSize({ width: 375, height: 844 });
    await snap('routes-phone');
    await page.setViewportSize({ width: 1366, height: 880 });
    await snap('proxy-routes');
    await by('.route-cards [data-action=go][data-id=proxy]').click();
    await act('choose-proxy', 'caddy').click();
    await by('#modal').filter({ hasText: 'tls.gateway.test' }).waitFor();
    assert.equal(await by('#modal [name=ack]').count(), 0);
    await by('#modal [data-action=gateway-routes]').click();
    await act('toggle-route', 'tls.gateway.test').click();
    await by('#modal [data-action=confirm]').click();
    await by('[data-rule="tls.gateway.test"]').filter({ hasText: 'Отключён' }).waitFor();
    await act('delete-route', 'changed.test').click();
    await by('#modal [data-action=confirm]').click();
    await by('[data-rule="changed.test"]').waitFor({ state: 'detached' });
    assert.equal(saved.length, 1);
    assert.equal(saved[0].enabled, false);
    console.log(
      'ok  tls_route_blocks_incompatible_switch_and_only_controlled_targets_are_available',
    );
    await by('.route-cards [data-action=go][data-id=proxy]').click();
    await change('none', true);
    await act('gateway-routes').click();
    await by('.proxy-callout').filter({ hasText: 'без прокси' }).waitFor();
    await hits(true);
    await page.goto(origin + '/#deploy');
    await by('#no-proxy-note').waitFor();
    assert.ok(await by('[name=expose]').isVisible());
    assert.ok(!(await by('[name=expose]').isChecked()));
    assert.ok(await by('#domain-fields .domain-editor').isHidden());
    await by('[name=destination]').selectOption('edge');
    const names = by('#target-names [name=savedHost]');
    await names.waitFor();
    assert.deepEqual(
      await names.locator('option').evaluateAll((rows) => rows.map((row) => row.value)),
      ['', 'parked.edge.test'],
    );
    assert.equal(await by('.nodeSelect').inputValue(), 'local');
    await by('[name=destination]').selectOption('local');
    await by('#no-proxy-note').waitFor();
    assert.equal(await names.isVisible(), false);
    console.log('ok  destination_excludes_active_routes_and_keeps_parked_names');
    await by('[name=project]').fill('direct');
    await by('[name=source]').fill('site:qa');
    await by('[name=port]').fill('80');
    await by('#direct-status').filter({ hasText: 'localhost:18080' }).waitFor();
    await by('[name=port]').fill('18080');
    await by('[name=expose]').check();
    await by('#publication-risk').filter({ hasText: 'в обход UFW' }).waitFor();
    assert.equal(await by('[name=publish]').inputValue(), '18080');
    await by('[name=publish]').fill('18081');
    await act('use-port', '18080').click();
    await by('[name=expose]').uncheck();
    await snap('direct-setup');
    await submit('deploy');
    const card = by('[data-direct-access]');
    await card.filter({ hasText: 'localhost:18080' }).waitFor();
    assert.equal(mutations[0].config.publish, 0);
    assert.ok(!mutations[0].config.direct_public);
    assert.equal(await card.locator('a').count(), 0, 'no localhost link on a remote control panel');
    const toggle = by('[name=direct-access]');
    await toggle.click();
    await by('#modal').filter({ hasText: 'без прокси' }).waitFor();
    assert.equal(mutations.length, 1);
    await by('#modal [data-action=close]').click();
    assert.equal(await toggle.isChecked(), false);
    await toggle.click();
    await submit('publication');
    await card.locator('a[href="http://192.0.2.9:18080"]').waitFor();
    assert.equal(mutations.at(-1).direct_public, true);
    assert.equal(mutations.at(-1).publish, 18080);
    await snap('direct-project');
    await toggle.click();
    await by('#modal [data-action=confirm]').click();
    await card.filter({ hasText: 'Только на сервере' }).waitFor();
    assert.equal(mutations.at(-1).publish, 0);
    assert.equal(await card.locator('a').count(), 0);
    assert.equal(mutations.length, 3);
    await act('edit-project', 'direct:prod').first().click();
    await by('#no-proxy-note').waitFor();
    await by('[name=expose]').check();
    await submit('deploy');
    await card.locator('a[href="http://192.0.2.9:18080"]').waitFor();
    assert.equal(mutations.at(-1).direct_public, true);
    assert.equal(mutations.at(-1).id, 'direct:prod');
    assert.equal(mutations.at(-1).config, undefined);
    console.log('ok  direct_port_local_by_default_public_confirm_close_and_edit_without_rebuild');
    // Pre-existing Docker release from a node that used to have a managed proxy.
    directApp = {
      ...directApp,
      direct: false,
      direct_public: false,
      local_port: 0,
      bind: 0,
      publish: 0,
      runtime: { ...directApp.runtime, endpoint: '172.18.0.4:18080', release: 'prior' },
    };
    await hits(true);
    await page.reload();
    const attach = act('bind-local', 'direct:prod');
    await card.filter({ hasText: 'Внутренняя сеть Docker' }).waitFor();
    const before = mutations.length;
    await attach.click();
    await by('#modal').filter({ hasText: 'с тем же релизом' }).waitFor();
    await by('#modal .actions [data-action=close]').click();
    await by('#modal[open]').waitFor({ state: 'detached' });
    assert.equal(mutations.length, before);
    await attach.click();
    await by('#modal [data-action=confirm]').click();
    await card.filter({ hasText: 'localhost:18080' }).waitFor();
    assert.equal(mutations.length, before + 1);
    const { request_id, ...payload } = mutations.at(-1);
    assert.ok(request_id);
    assert.deepEqual(payload, { id: 'direct:prod', publish: 0 });
    assert.equal(await attach.count(), 0);
    assert.equal(await toggle.isChecked(), false);
    assert.equal(directApp.runtime.release, 'prior');
    console.log(
      'ok  existing_docker_local_bind_requires_confirmation_and_refreshes_private_address',
    );
    await hits(true);
    await page.goto(origin + '/?server=watch#proxy');
    await by('.gateway-main').filter({ hasText: 'Режим наблюдения' }).waitFor();
    assert.equal(await by('.engine-option:enabled').count(), 0);
    assert.equal(requests.filter((r) => r.node === 'watch' && r.op !== 'proxy').length, 0);
    await page.setViewportSize({ width: 390, height: 850 });
    await snap('proxy-observer');
    console.log('ok  no_proxy_disables_domains_and_observers_cannot_switch');
    api.check();
    await hits();
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
