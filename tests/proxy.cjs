// End-to-end UI behavior with controlled node replies. Real systemd
// installations and actual TLS listeners are exercised by ci_proxy.sh.
const { withPage } = require('./ui_runner.cjs');
const assert = require('node:assert/strict');
const path = require('node:path');
const chooseInDialog = require('./dialog_language.cjs');
const { fixture, origin } = require('./control_fixture.cjs');

// Exercise the panel's own proxy, where stopping the old listener can sever
// the response. A pending ticket exists before verification finishes.
async function backgroundSwitch(page, hits, snap) {
  const url = origin + '/api/v1/nodes/local/';
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]').first();
  const phase = (key) => by('.proxy-transition[data-state="' + key + '"]').waitFor();
  const marker = () => page.evaluate(() => sessionStorage.getItem('arivo-proxy-transition:local'));
  const writes = [],
    expected = [];
  let transition = {
    action: 'proxy-apply',
    engine: 'traefik',
    state: 'failed',
    request_id: 'older',
    error: 'Ошибка предыдущей попытки',
  };
  let engine = 'caddy',
    pending = null,
    trial = null,
    outcome = null,
    lose = false,
    serverTime = 1700000000;
  const outages = [];
  const incomplete = [];
  let release;
  const firstResponse = new Promise((resolve) => {
    release = resolve;
  });
  const status = () => page.waitForResponse((r) => r.url() === url + 'proxy' && r.ok());
  await page.route(url + 'proxy*', async (route) => {
    const request = route.request(),
      op = request.url().split('/').at(-1),
      data = request.postDataJSON();
    if (op === 'proxy-preview')
      return route.fulfill({
        json: {
          from: engine,
          engine: data.engine,
          key: 'approved-preview',
          routes: ['own.example.test'],
          restart: true,
          blockers: [],
        },
      });
    if (op === 'proxy') {
      if (incomplete.length) return route.fulfill({ json: incomplete.shift() });
      if (outages.length)
        return route.fulfill({ status: outages.shift(), body: 'gateway restarting' });
      return route.fulfill({
        json: {
          engine,
          running: true,
          pending,
          trial,
          transition,
          time: serverTime,
          outcome,
          routes: [],
          sites: [{ host: 'own.example.test', running: true }],
          conflicts: [],
        },
      });
    }
    writes.push({ op, data });
    if (op === 'proxy-confirm') {
      engine = trial;
      trial = pending = null;
      return route.fulfill({ json: { summary: 'Режим сохранён' } });
    }
    if (op === 'proxy-apply') {
      trial = data.engine;
      pending = { kind: 'proxy', ticket: 'temporary-' + writes.length, deadline: serverTime + 150 };
    }
    transition = {
      request_id: data.request_id,
      action: op,
      state: 'running',
      engine: data.engine || engine,
    };
    if (lose) {
      lose = false;
      outages.push(502, 404);
      return route.abort();
    }
    if (writes.length === 1) await firstResponse;
    return route.fulfill({ json: { accepted: true, request_id: data.request_id } });
  });
  const once = () => {
    assert.deepEqual(
      writes.map((r) => r.op),
      expected,
    );
    assert.equal(new Set(writes.map((r) => r.data.request_id)).size, writes.length);
  };
  const submit = async (op, button) => {
    expected.push(op);
    const ticket = pending?.ticket;
    const [request] = await Promise.all([page.waitForRequest(url + op), button.click()]);
    // The request event precedes the fixture callback, including on abort.
    await request.response();
    once();
    const { data } = writes.at(-1);
    assert.ok(data.request_id);
    if (op !== 'proxy-confirm') assert.equal(data.background, true);
    else assert.equal(data.background, undefined);
    if (op !== 'proxy-apply') assert.equal(data.ticket, ticket);
    else {
      assert.equal(data.acknowledged, true);
      assert.equal(data.key, 'approved-preview');
    }
  };
  const begin = async (mode) => {
    await by('[data-action=choose-proxy][data-id=' + mode + ']').click();
    await by('dialog [name=ack]').check();
    await submit('proxy-apply', by('dialog button[type=submit]'));
  };
  const ongoing = async () => {
    await status();
    await phase('running');
    assert.equal(await by('.proxy-pending,[data-action=keep-switch]').count(), 0);
    const saved = await marker();
    assert.equal(JSON.parse(saved).request_id, writes.at(-1).data.request_id);
    assert.doesNotMatch(saved, /approved-preview|temporary-/);
    once();
  };
  const ready = async () => {
    transition.state = 'done';
    pending.verified_request = transition.request_id;
    await action('keep-switch').waitFor();
    assert.match(await by('#proxy-deadline').innerText(), /До возврата · 1[45]\d с/);
    once();
  };
  await hits(true);
  await page.goto(origin + '/?server=local#proxy');
  await by('.gateway-main').waitFor();
  assert.doesNotMatch(await by('#view').innerText(), /Ошибка предыдущей попытки/);
  // The old listener may hold the original POST open until it has drained.
  // The panel must find the resulting trial before that response arrives.
  const apply = begin('traefik');
  try {
    await phase('running');
    await ongoing();
    await ready();
  } finally {
    release();
  }
  await apply;
  // The final read must reject a click while another check is still running.
  transition.state = 'running';
  await action('keep-switch').click();
  await ongoing();
  await snap('proxy-transition-running');
  await ready();
  // Another tab submitted its stale plan while the original trial was
  // awaiting confirmation. A failed operation is not the owner of the trial.
  transition = { ...transition, request_id: 'other-tab', state: 'failed', error: 'Другая вкладка' };
  incomplete.push({}, { engine, trial, pending: { ...pending, deadline: null } });
  await hits(true);
  await page.reload();
  await phase('reconnecting');
  assert.equal(JSON.parse(await marker()).request_id, pending.verified_request);
  await action('keep-switch').waitFor();
  assert.doesNotMatch(await by('#view').innerText(), /Другая вкладка/);
  const now = Date.now();
  await page.clock.setFixedTime(new Date(now + 180000));
  await page.waitForFunction(() =>
    /До возврата · 14\d с/.test(document.querySelector('#proxy-deadline')?.textContent),
  );
  await page.clock.setFixedTime(new Date(now));
  assert.ok(await action('keep-switch').isVisible());
  once();
  console.log('ok  proxy_stale_second_tab_bad_status_and_clock_jump_keep_verified_trial');
  await submit('proxy-confirm', action('keep-switch'));
  await by('.proxy-pending').waitFor({ state: 'detached' });
  await by('.gateway-main h2').filter({ hasText: 'Traefik' }).waitFor();
  assert.equal(await marker(), null);
  once();
  console.log('ok  proxy_background_apply_without_reload_and_verified_explicit_confirmation');

  lose = true;
  await begin('caddy');
  await phase('reconnecting');
  await hits(true);
  await page.reload();
  await ongoing();
  await ready();
  lose = true;
  await submit('proxy-cancel', action('undo-switch'));
  await phase('reconnecting');
  await hits(true);
  await page.reload();
  await ongoing();
  transition.state = 'done';
  trial = pending = null;
  await by('.gateway-main h2').filter({ hasText: 'Traefik' }).waitFor();
  assert.equal(await marker(), null);
  once();
  console.log('ok  lost_apply_and_cancel_responses_survive_gateway_errors_and_f5_without_replay');

  await begin('caddy');
  await ongoing();
  transition = { ...transition, state: 'failed', error: 'Проверка сайта завершилась ошибкой' };
  trial = pending = null;
  await phase('failed');
  assert.match(await by('.proxy-transition[role=alert]').innerText(), /Проверка сайта/);
  await begin('caddy');
  await ongoing();
  transition = {
    ...transition,
    state: 'failed',
    error: 'Install the local Arivo executor for this operation',
    presentation: { key: 'server.broker.install', args: {} },
  };
  trial = pending = null;
  await phase('failed');
  const alert = by('.proxy-transition[role=alert]');
  assert.match(await alert.innerText(), /Установите локальный исполнитель Arivo/);
  for (const [tag, reason] of [
    ['de', 'Arivo-Ausführungsdienst'],
    ['en', 'local Arivo executor'],
    ['ru', 'локальный исполнитель Arivo'],
  ]) {
    await page.evaluate(async (tag) => {
      const language = await import('/language.js');
      language.activateLanguage(await language.prepareLanguage(tag));
    }, tag);
    assert((await alert.innerText()).includes(reason));
    once();
  }
  await hits(true);
  await page.reload();
  await by('.gateway-main').waitFor();
  assert.equal(await by('.proxy-transition[role=alert]').count(), 0);
  lose = true;
  await begin('caddy');
  await phase('reconnecting');
  await ongoing();
  pending.deadline = serverTime + 2;
  transition.state = 'done';
  await action('keep-switch').waitFor();
  serverTime += 3;
  await phase('rollback');
  assert.equal(await action('keep-switch').count(), 0);
  trial = pending = null;
  outcome = {
    time: serverTime,
    confirmed: false,
    summary: 'Истекло время подтверждения. Сеть восстановлена',
  };
  await by('.proxy-screen').filter({ hasText: 'Сеть восстановлена' }).waitFor();
  await by('.gateway-main h2').filter({ hasText: 'Traefik' }).waitFor();
  once();
  console.log('ok  only_current_failure_is_shown_and_timeout_observes_server_rollback');
}

async function run(browser) {
  await require('./proxy_bootstrap.cjs')(browser);
  await withPage(browser, 1366, 880, async (page) => {
    page.setDefaultTimeout(7500);
    const api = await fixture(page);
    const hits = await require('./ui_coverage.cjs').startCoverage(page, 'proxy');
    await page.route(origin + '/api/v1/auth/language', (r) =>
      r.fulfill({ json: r.request().postDataJSON() }),
    );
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
    let directApp,
      portChecks = 0;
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
        if (op === 'port-status') {
          portChecks++;
          return r.fulfill({
            json:
              data.port === 18081
                ? {
                    available: false,
                    message: 'Port 18081 is busy or unavailable.',
                    presentation: { key: 'server.checks.busy', args: { port: '18081' } },
                    suggestion: 18080,
                  }
                : { available: true, port: data.port },
          });
        }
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
          blockers_labels: saved
            .filter((e) => e.kind === 'tcp' && e.enabled && data.engine !== 'traefik')
            .map(({ host }) => ({ key: 'server.network.sni', args: { host } })),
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
    assert.match(await by('.gateway-main').innerText(), /на сервере · v2\.11\.8/);
    assert.match(await by('.gateway-main').innerText(), /установки через Arivo · Caddy v2\.11\.9/);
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
    // WebKit sends the page's own Blob URL through the HTTP fixture.
    // Only the exact downloaded object is resolved by the browser.
    await page.route(blob, (route) => route.continue());
    const downloaded = require('node:fs').readFileSync(await file.path(), 'utf8');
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
    assert.equal(downloaded, certificate.pem);
    await file.delete();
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
        if (!commit) {
          const n = requests.length;
          await page.setViewportSize({ width: 320, height: 680 });
          await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
          for (const [tag, btn] of [
            ['de', 'Zu „Traefik“ wechseln'],
            ['en', 'Switch to “Traefik”'],
            ['ru', 'Переключить на «Traefik»'],
          ]) {
            await chooseInDialog(page, tag);
            assert(!(await acknowledge.isChecked()));
            const box = await acknowledge.boundingBox();
            assert(box.width >= 20 && box.height >= 20, 'proxy consent checkbox ' + tag);
            assert(await certs.evaluate((el) => el.open));
            assert.equal(await by('dialog [type=submit]').innerText(), btn);
            const text = await by('dialog').innerText();
            for (const word of ['demo.example.org', '2031', 'TCP 80', '150', 'Traefik', 'Caddy'])
              assert(text.includes(word), word);
            assert.doesNotMatch(text, /L-WEB-01/);
            assert.equal(requests.length, n);
            assert(
              await by('dialog').evaluate((el) => el.clientWidth + 1 >= el.scrollWidth),
              'switch review ' + tag,
            );
            await acknowledge.scrollIntoViewIfNeeded();
            await snap('proxy-plan-' + tag + '-320');
          }
          await page.evaluate(() => (document.documentElement.style.fontSize = ''));
          await page.setViewportSize({ width: 1366, height: 880 });
        }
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
    const beforeRoute = requests.length;
    for (const [tag, label] of [
      ['de', 'SNI-Name'],
      ['en', 'SNI name'],
      ['ru', 'Имя SNI'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await f.innerText()).includes(label));
      assert.equal(await field('host').inputValue(), 'TLS.Gateway.Test.');
      assert.equal(await field('port').inputValue(), '8080');
      assert.equal(await field('target').inputValue(), 'site:prod');
      assert.equal(requests.length, beforeRoute);
    }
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
    const beforeBlockedSwitch = requests.length;
    for (const [tag, reason] of [
      ['de', 'TCP-Routing per SNI deaktivieren'],
      ['en', 'Disable TCP routing by SNI'],
      ['ru', 'Отключите TCP по SNI'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('#modal').innerText()).includes(reason + ' · tls.gateway.test'));
      assert.equal(await by('#modal [name=ack]').count(), 0);
      assert.equal(requests.length, beforeBlockedSwitch);
    }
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
    await by('.port-status .bad').filter({ hasText: 'Порт 18081 занят' }).waitFor();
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
    await by('#modal').filter({ hasText: 'Старый агент' }).waitFor();
    assert.match(await by('#modal').innerText(), /перезапуститься сразу/);
    await by('#modal [data-action=close]').click();
    assert.equal(await toggle.isChecked(), false);
    directApp.config_version = 'a'.repeat(64);
    directApp.runtime.running = false;
    await hits(true);
    await page.reload();
    await toggle.click();
    await by('dialog').filter({ hasText: 'Порт откроется при запуске' }).waitFor();
    await by('dialog .port-status .good').waitFor();
    const proposed = by('dialog [name=publish]');
    const beforeLanguage = portChecks;
    for (const [tag, notice, port] of [
      ['de', 'Der Port öffnet sich beim Start der Instanz.', 'Port 18080 ist verfügbar'],
      ['en', 'The port opens when the instance starts.', 'Port 18080 is available'],
      ['ru', 'Порт откроется при запуске.', 'Порт 18080 доступен'],
    ]) {
      await require('./dialog_language.cjs')(page, tag);
      const dialog = await by('dialog').innerText();
      assert(dialog.includes(notice) && dialog.includes('UFW') && dialog.includes('HTTP'));
      assert.equal(await by('dialog .port-status .good').innerText(), port);
      assert.equal(await proposed.inputValue(), '18080');
      assert.equal(portChecks, beforeLanguage);
      assert.equal(mutations.length, 1);
    }
    directApp.runtime.running = true;
    await submit('publication');
    await by('dialog [role=alert]').filter({ hasText: 'Состояние инстанса изменилось' }).waitFor();
    assert.equal(mutations.length, 1);
    directApp.runtime.running = false;
    directApp.runtime.unknown = true;
    await submit('publication');
    await by('dialog [role=alert]').filter({ hasText: 'не подтверждено' }).waitFor();
    assert.equal(mutations.length, 1);
    delete directApp.runtime.unknown;
    pending = { kind: 'proxy', ticket: 'network-change' };
    await submit('publication');
    await by('dialog [role=alert]').filter({ hasText: 'Режим сети изменился' }).waitFor();
    assert.equal(mutations.length, 1);
    pending = null;
    await page.keyboard.press('Escape');
    await toggle.click();
    await submit('publication');
    await card.locator('[name=direct-access]:checked').waitFor();
    assert.equal(mutations.at(-1).direct_running, false);
    assert.equal(mutations.at(-1).direct_public, true);
    await toggle.click();
    directApp.runtime.running = true;
    await by('#modal [data-action=confirm]').click();
    await by('dialog [role=alert]').filter({ hasText: 'Состояние инстанса изменилось' }).waitFor();
    assert.equal(mutations.length, 2);
    await page.keyboard.press('Escape');
    directApp.publish = 0;
    directApp.direct_public = false;
    directApp.config_version = 'b'.repeat(64);
    await hits(true);
    await page.reload();
    await toggle.click();
    await by('dialog').filter({ hasText: 'Инстанс перезапустится' }).waitFor();
    await submit('publication');
    await card.locator('a[href="http://192.0.2.9:18080"]').waitFor();
    assert.equal(mutations.at(-1).direct_running, true);
    assert.equal(mutations.at(-1).direct_public, true);
    assert.equal(mutations.at(-1).publish, 18080);
    await snap('direct-project');
    await toggle.click();
    await by('#modal [data-action=confirm]').click();
    await card.filter({ hasText: 'Только на сервере' }).waitFor();
    assert.equal(mutations.at(-1).publish, 0);
    assert.equal(await card.locator('a').count(), 0);
    assert.equal(mutations.length, 4);
    assert.equal(mutations.at(-1).direct_running, true);
    await act('edit-project', 'direct:prod').first().click();
    await by('#no-proxy-note').waitFor();
    await by('[name=expose]').check();
    directApp.runtime.running = false;
    await submit('deploy');
    await by('#deploy-form [role=alert]')
      .filter({ hasText: 'Состояние инстанса изменилось' })
      .waitFor();
    assert.equal(mutations.length, 4);
    directApp.runtime.running = true;
    await submit('deploy');
    await card.locator('a[href="http://192.0.2.9:18080"]').waitFor();
    assert.equal(mutations.at(-1).direct_running, true);
    console.log('ok  direct changes bind startup state in cards and the editor before any restart');
    assert.equal(mutations.at(-1).direct_public, true);
    assert.equal(mutations.at(-1).id, 'direct:prod');
    assert.equal(mutations.at(-1).config, undefined);
    console.log('ok  direct_port_local_by_default_public_confirm_close_and_edit_without_rebuild');
    // Pre-existing Docker release from a node that used to have a managed proxy.
    delete directApp.config_version;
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
    const binding = by('#modal[open]');
    await binding.filter({ hasText: 'порт текущего релиза к localhost' }).waitFor();
    assert.match(await binding.innerText(), /только на этом сервере/);
    assert.match(await binding.innerText(), /Старый агент.*перезапуститься сразу/s);
    assert.equal(mutations.length, before);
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
    await backgroundSwitch(page, hits, snap);
    api.check();
    await hits();
  });
}
module.exports = run;
if (require.main === module) require('./ui_runner.cjs').main('proxy');
