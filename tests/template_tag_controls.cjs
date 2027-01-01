// Controlled UI checks. Installed-image and data preservation are checked in the Docker lab.
const assert = require('node:assert/strict');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseLanguage = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');

module.exports = async function templateTags(browser) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 840 }, locale: 'ru-RU' });
  await page.clock.install();
  const api = await fixture(page);
  const capture = await startCoverage(page, 'template-tag-controls');
  page.setDefaultTimeout(9500);
  const by = (s) => page.locator(s);
  const enter = (selector) => by(selector).press('Enter');
  const approve = '[data-form=recipe-approve] [type=submit]';
  const manual = '#instance-images [data-action=change-image-tag]';
  const proposed = '[data-action=review-image-tag][data-id="1.2.4"]';
  const edit = '[data-form=recipe-tag] [name=image_tag]';
  const setup = '#deploy-form [name=image_tag]';
  const install = '#deploy-form button[type=submit]';
  const now = Math.floor(Date.now() / 1000);
  const digest = (v) => 'sha256:' + v.repeat(64);
  const repo = 'registry.test:5443/team/notes';
  const meta = {
    repository: repo,
    catalog_tag: '1.2.3',
    selected_tag: '1.2.3',
    enabled: true,
    latest: true,
    services: ['app'],
    reason: '',
  };
  const template = {
    id: 'it-tools',
    name: 'IT-Tools',
    version: '1.2.3',
    port: 80,
    ports: [],
    fields: {},
    secrets: [],
    cpu: 1,
    memory: 128,
    disk: 1,
    category: 'Tools',
    about: 'Notes',
    hash: 'a'.repeat(64),
    template_images: meta,
  };
  const id = 'it-tools:prod';
  const old = 'a'.repeat(32);
  const app = {
    id,
    project: 'it-tools',
    instance: 'prod',
    method: 'compose',
    service: 'app',
    source: 'templates/it-tools/compose.yaml',
    template: 'it-tools',
    template_hash: template.hash,
    version: template.version,
    port: 80,
    bind: 18080,
    ports: [],
    domains: [],
    variables: [],
    image_tag: '1.2.3',
    template_images: { ...meta, app_digest: digest('a') },
    runtime: { running: true, release: old, targets: [], changed: now },
  };
  const node = {
    id: 'local',
    name: 'Atlas',
    local: true,
    online: true,
    control: true,
    broker: true,
    template_image_tags: true,
    snapshot: {
      host: { name: 'Atlas', capacity: 8 * 1024 ** 3, total: 1024 ** 3, cores: 2 },
      ts: now,
      services: {},
      free: 4 * 1024 ** 3,
    },
  };
  const row = {
    key: 'image:app:amd64:it-tools:prod',
    project: id,
    kind: 'image',
    name: 'app',
    template_image_tags: true,
    source: repo + ':1.2.3',
    version: digest('a'),
    managed: true,
    checked: now,
    status: 'new-tag',
    next_tag: '1.2.4',
    offers: [{ kind: 'tag', version: '1.2.4', label: 'Tag', snoozed: false }],
  };
  const previews = [],
    plans = [],
    writes = [],
    results = [];
  let language = 'ru',
    known = false,
    available = true,
    expired = false,
    moved = false,
    catalogConflict = false,
    offline = false,
    incomplete = false,
    frozen = true,
    wrongRelease = false;
  const recipe = Promise.withResolvers(),
    offers = Promise.withResolvers();
  const endpoint = origin + '/api/v1/';
  const reply = (path, fn) =>
    page.route(endpoint + path, async (r) => r.fulfill({ json: fn(r.request().postDataJSON()) }));
  try {
    await page.addInitScript((host) => {
      if (location.origin === host)
        sessionStorage.setItem(
          'arivo-session',
          JSON.stringify({ tab: 'r'.repeat(43), node: 'local' }),
        );
    }, origin);
    await reply('auth/status', () => ({
      registered: true,
      password: true,
      access_version: 6,
      session: { owner: 'qa', language },
    }));
    await reply('auth/language', (input) => ({ language: (language = input.language) }));
    await reply('panel/nodes', () => [node]);
    await reply('panel/inbox', () => ({ unread: 0, decisions: 0, items: [] }));
    await reply('nodes/local/package-requirements', () => ({
      manager: 'apt',
      tools: [{ kind: 'compose', required: true, ready: true, providers: [] }],
    }));
    await reply('nodes/local/templates', () => [template]);
    await reply('nodes/local/projects', () =>
      known ? [frozen ? { ...app, template_images: undefined } : app] : [],
    );
    await page.route(endpoint + 'nodes/local/installed-recipe', async (r) => {
      assert.equal(r.request().postDataJSON().id, id);
      await recipe.promise;
      return r.fulfill({
        json: {
          ...template,
          release: wrongRelease ? 'b'.repeat(32) : old,
          template_images: app.template_images,
        },
      });
    });
    await page.route(endpoint + 'panel/update-center', async (r) => {
      if (known) await offers.promise;
      return r.fulfill({
        json: {
          servers: [{ node: 'local', online: true, checked: now, rows: available ? [row] : [] }],
        },
      });
    });
    await reply('nodes/local/preview', (body) => {
      previews.push(body);
      return {
        hash: 'e'.repeat(64),
        template_hash: template.hash,
        services: ['app'],
        service: 'app',
        changes: [],
        template_pins: [
          {
            service: 'app',
            reference: repo + ':' + body.config.image_tag,
            manifest: digest('1'),
            config: digest('a'),
          },
        ],
      };
    });
    await page.route(endpoint + 'nodes/local/deploy', (r) => {
      writes.push(r.request().postDataJSON());
      known = true;
      return r.fulfill({ status: 200, contentType: 'application/json', body: '{"accepted":' });
    });
    await page.route(endpoint + 'nodes/local/template-plan', async (r) => {
      const body = r.request().postDataJSON();
      plans.push(body);
      if (offline) return r.fulfill({ status: 400, json: { error: 'No registry response' } });
      const selected = body.image_tag || app.image_tag;
      const selection = selected === 'alias';
      const different = selected !== app.image_tag;
      const catalog = catalogConflict && !body.image_tag;
      const changed = (different || catalogConflict) && !selection;
      return r.fulfill({
        json: {
          id,
          template: app.template,
          installed: app.template_hash,
          revision: catalog ? 'd'.repeat(64) : app.template_hash,
          current: '1.2.3',
          next: '1.2.3',
          template_images: app.template_images,
          proposed_tag: body.image_tag || null,
          tag_offers: {
            moved: catalog,
            tag: available ? '1.2.4' : null,
            major: available ? '2.0.0' : null,
            incomplete: !available,
          },
          blocked: catalog ? ['Catalog pin conflicts with the selected tag'] : [],
          added: [],
          generated: [],
          retained: [],
          ports: [],
          defaults: [],
          domains: [],
          volumes_before: [],
          volumes_after: [],
          disk: 1,
          free: 2 * 1024 ** 3,
          arch: 'x86_64',
          release: old,
          plan: 'c'.repeat(64),
          legacy: false,
          expires: now + (expired ? -1 : 900),
          changed: different || catalogConflict,
          selection_only: selection,
          major: selected === '2.0.0',
          unknown_version: selected === 'latest',
          services: [
            {
              service: 'app',
              from: repo + ':' + app.image_tag,
              to: catalog ? repo + ':1.2.4@' + digest('e') : repo + ':' + selected,
              change: catalog || different ? 'tag' : changed ? 'digest' : 'same',
              configuration: false,
              variables: [],
              was: [],
              needs: [],
              current_digest: digest(moved ? 'd' : 'a'),
              next_digest: digest(changed ? 'b' : 'a'),
              manifest: digest(changed ? '2' : '1'),
            },
          ],
        },
      });
    });
    await page.route(endpoint + 'nodes/local/template-apply', async (r) => {
      const body = r.request().postDataJSON();
      writes.push(body);
      assert.equal(r.request().headers()['x-arivo-task'], '1');
      if (incomplete)
        return r.fulfill({ status: 200, contentType: 'application/json', body: '{"release":' });
      app.image_tag = body.image_tag;
      app.template_images.selected_tag = body.image_tag;
      return r.abort('failed');
    });
    await reply('nodes/local/project-result', (body) => {
      results.push(body);
      if (body.id === writes[0].request_id) return { state: 'done', result: app };
      if (incomplete) return { state: 'missing' };
      return {
        state: 'done',
        result: {
          id,
          release: old,
          selection_only: true,
          healthy: true,
          http: false,
          image_tag: 'alias',
        },
      };
    });
    await page.goto(origin + '/#deploy/it-tools');
    await by(setup).waitFor();
    assert.equal(await by(setup).inputValue(), 'latest');
    await enter(install);
    await by('#map-preview .tag-pins')
      .filter({ hasText: repo + ':latest' })
      .waitFor();
    assert.equal(previews[0].config.image_tag, 'latest');
    await enter('[data-action=choose-image-tag][data-id="1.2.3"]');
    assert.equal(await by('#map-preview .tag-pins').count(), 0);
    assert.equal(await by(setup).inputValue(), '1.2.3');
    await enter(install);
    await by('#map-preview .tag-pins')
      .filter({ hasText: repo + ':1.2.3' })
      .waitFor();
    assert.equal(writes.length, 0);
    assert.equal(previews[1].config.image_tag, '1.2.3');
    // A valid JSON response can still describe a different deployment.
    // Check direct replies and the original receipt after a lost response.
    const attempts = new Set();
    for (const [lost, result] of [
      [false, { ...app, id: 'other:prod' }],
      [false, { ...app, image_tag: 'latest' }],
      [true, { ...app, image_tag: undefined }],
      [true, { ...app, runtime: { running: true } }],
      [true, { ...app, runtime: { ...app.runtime, running: false } }],
    ]) {
      const reads = [];
      const delayed = result.id !== id ? Promise.withResolvers() : null;
      await page.route(
        endpoint + 'nodes/local/deploy',
        async (route) => {
          if (delayed) await delayed.promise;
          return lost ? route.abort('failed') : route.fulfill({ json: result });
        },
        { times: 1 },
      );
      if (lost)
        await page.route(
          endpoint + 'nodes/local/project-result',
          (route) => {
            reads.push(route.request().postDataJSON());
            return route.fulfill({ json: { state: 'done', result } });
          },
          { times: 1 },
        );
      const sent = page.waitForRequest(endpoint + 'nodes/local/deploy');
      await enter(install);
      const request = (await sent).postDataJSON();
      if (delayed) {
        try {
          // A fast progress update carries no image identity.
          const path = endpoint + 'nodes/local/deployment-tasks';
          await page.route(
            path,
            (route) =>
              route.fulfill({
                json: [{ id: request.request_id, operation: 'deploy', target: id, state: 'done' }],
              }),
            { times: 1 },
          );
          const progress = page.waitForResponse(path);
          await page.clock.fastForward(2100);
          await (await progress).finished();
          assert(await by('#deploy-dock [data-state=running]').isVisible());
        } finally {
          delayed.resolve();
        }
      }
      await by('#deploy-form [role=alert]')
        .filter({ hasText: 'Результат не подтверждён' })
        .waitFor();
      assert.equal(request.config.image_tag, '1.2.3');
      assert(!attempts.has(request.request_id));
      attempts.add(request.request_id);
      assert.deepEqual(reads, lost ? [{ id: request.request_id }] : []);
      await by(
        '#deploy-dock [data-state=unknown][data-job="' + request.request_id + '"]',
      ).waitFor();
      assert.equal(await by(setup).inputValue(), '1.2.3');
      assert.equal(await by('#map-preview .tag-pins').count(), 0);
      // The next explicit submission must review a fresh preview first.
      await enter(install);
      await by('#map-preview .tag-pins')
        .filter({ hasText: repo + ':1.2.3' })
        .waitFor();
      assert.equal(writes.length, 0);
    }
    // A reload can see running first, or only the final progress entry.
    // Neither entry identifies the approved tag. Keep the receipt pending
    // until the new page has shown that the operation is still unconfirmed.
    for (const mode of ['mismatch', 'verified', 'no-crypto']) {
      const path = endpoint + 'nodes/local/project-result';
      const reads = [];
      let complete = false;
      const result =
        mode === 'mismatch'
          ? { ...app, image_tag: 'latest', template_images: { ...meta, selected_tag: 'latest' } }
          : app;
      const receipt = (route) => {
        reads.push(route.request().postDataJSON());
        return route.fulfill({ json: complete ? { state: 'done', result } : { state: 'running' } });
      };
      await page.route(path, receipt);
      await page.route(
        endpoint + 'nodes/local/deploy',
        (route) => route.fulfill({ json: { accepted: true } }),
        { times: 1 },
      );
      if (mode === 'no-crypto')
        await page.evaluate(() => Object.defineProperty(crypto, 'subtle', { value: undefined }));
      const sent = page.waitForRequest(endpoint + 'nodes/local/deploy');
      const initial = page.waitForResponse(path);
      await enter(install);
      const { request_id, config } = (await sent).postDataJSON();
      assert.equal(config.image_tag, '1.2.3');
      await initial;
      const saved = await page.evaluate(() =>
        JSON.parse(sessionStorage.getItem('arivo-pending-jobs')),
      );
      assert.deepEqual(saved, [[request_id, 'local', saved[0][2]]]);
      if (mode === 'no-crypto') assert.equal(saved[0][2], true);
      else assert.match(saved[0][2], /^[A-Za-z0-9+/]{43}=$/);
      const job = {
        id: request_id,
        operation: 'deploy',
        target: id,
        method: 'compose',
        started: now,
        state: mode === 'mismatch' ? 'running' : 'done',
      };
      api.jobs.push(job);
      const dock = '#deploy-dock [data-job="' + request_id + '"]';
      const checks = api.commands('route-firewall').length;
      await capture(true);
      await page.reload();
      if (mode !== 'no-crypto') {
        await by(dock + '[data-state=running]').waitFor();
        const checking = page.waitForResponse(path);
        job.state = 'done';
        await page.clock.fastForward(2100);
        await checking;
        assert(await by(dock + '[data-state=running]').isVisible());
        complete = true;
      }
      if (mode === 'verified') {
        await by(dock + '[data-state=done]')
          .filter({ hasText: '1.2.3' })
          .waitFor();
      } else {
        await by(dock + '[data-state=unknown]')
          .filter({ hasText: 'Результат не подтверждён' })
          .waitFor();
        assert.equal(api.commands('route-firewall').length, checks);
      }
      assert(reads.every((read) => read.id === request_id));
      assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-pending-jobs')), null);
      assert.equal(writes.length, 0);
      api.jobs.pop();
      await page.unroute(path, receipt);
      await enter('[data-action=choose-image-tag][data-id="1.2.3"]');
      await enter(install);
      await by('#map-preview .tag-pins')
        .filter({ hasText: repo + ':1.2.3' })
        .waitFor();
    }
    await enter(install);
    await by('[data-frozen-images]').waitFor();
    assert(!attempts.has(writes[0].request_id));
    assert(await by('#view [data-action=restart]').isEnabled());
    assert.deepEqual(results, [{ id: writes[0].request_id }]);
    const appVersion = by('[data-frozen-version]');
    const unknownVersion = (await appVersion.textContent()).trim();
    assert(unknownVersion && !unknownVersion.includes(template.version));
    app.template_images.app_version = '1.0.4';
    recipe.resolve();
    await by(manual).waitFor();
    assert.equal((await appVersion.textContent()).trim(), '1.0.4');
    delete app.template_images.app_version;
    assert((await by('#instance-images').textContent()).includes(digest('a')));
    await by(manual).focus();
    offers.resolve();
    await by('#instance-images ' + proposed).waitFor();
    assert(await by(manual).evaluate((el) => el === document.activeElement));
    frozen = false;
    assert.equal(writes.length, 1);
    assert.equal(writes[0].preview, 'e'.repeat(64));
    assert.deepEqual(writes[0].config, previews[1].config);
    await enter('#instance-images ' + proposed);
    await by(approve).waitFor();
    assert.deepEqual(plans.at(-1), { id, image_tag: '1.2.4' });
    assert((await by('#recipe-review').textContent()).includes(digest('b')));
    await page.keyboard.press('Escape');
    assert.equal(writes.length, 1);
    await page.goto(origin + '/#updates');
    await enter('[data-action=component-detail]');
    await enter('[data-action=component-review-tag]');
    await by(approve).waitFor();
    assert.deepEqual(plans.at(-1), { id, image_tag: '1.2.4' });
    await page.keyboard.press('Escape');
    moved = true;
    await enter('[data-action=component-detail]');
    await enter('[data-action=component-review-tag]');
    await by('dialog [role=alert]').waitFor();
    assert.equal(await by(approve).count(), 0);
    await page.keyboard.press('Escape');
    moved = false;
    await page.goto(origin + '/#project/' + encodeURIComponent(id));
    catalogConflict = true;
    await enter('[data-action=recipe-review]');
    await by('#recipe-review .warn').filter({ hasText: 'Catalog pin conflicts' }).waitFor();
    assert.equal(await by(approve).count(), 0);
    assert(await by('#recipe-review ' + proposed).isEnabled());
    await enter('#recipe-review [data-action=review-image-tag][data-id="1.2.3"]');
    await by(approve).waitFor();
    assert.deepEqual(plans.at(-1), { id, image_tag: '1.2.3' });
    assert((await by('#recipe-review').textContent()).includes(digest('b')));
    await page.keyboard.press('Escape');
    assert.equal(writes.length, 1);
    catalogConflict = false;
    await enter('[data-action=recipe-review]');
    await enter('#recipe-review [data-action=review-image-tag][data-id="2.0.0"]');
    await enter(approve);
    await by('[data-form=recipe-approve] [role=alert]').waitFor();
    await page.keyboard.press('Escape');
    available = false;
    await enter('[data-action=recipe-review]');
    await by('#recipe-review .warn').waitFor();
    assert.equal(await by(approve).count(), 0);
    await enter('#recipe-review [data-action=change-image-tag]');
    assert(await by(edit).evaluate((el) => el === document.activeElement));
    await by(edit).fill('other/image:1.2.5');
    assert.equal(await by(edit).evaluate((el) => el.checkValidity()), false);
    await by(edit).fill('latest');
    offline = true;
    await enter(edit);
    await by('dialog [role=alert]').filter({ hasText: 'No registry response' }).waitFor();
    assert.equal(await by(edit).inputValue(), 'latest');
    offline = false;
    await enter(edit);
    await enter(approve);
    await by('[data-form=recipe-approve] [role=alert]').waitFor();
    await by('dialog [name=unknown_version]').check();
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const tag of ['de', 'en', 'ru']) {
      await chooseLanguage(page, tag);
      assert(await by('dialog [name=unknown_version]').isChecked());
      assert(await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
      assert.equal(
        await by('dialog')
          .getByText(/L-WEB-01/)
          .count(),
        0,
      );
    }
    await captureScreen(page, 'template-tag-review-mobile');
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.keyboard.press('Escape');
    expired = true;
    await enter(manual);
    await by(edit).fill('alias');
    await enter(edit);
    await enter(approve);
    await by('[data-form=recipe-approve] [role=alert]').waitFor();
    assert.equal(writes.length, 1);
    expired = false;
    await enter('[data-action=recipe-refresh]');
    await by('[data-form=recipe-approve] p').filter({ hasText: 'без перезапуска' }).waitFor();
    await enter(approve);
    await by('#instance-images').filter({ hasText: 'alias' }).waitFor();
    assert.equal(writes.length, 2);
    assert.equal(writes[1].approval.plan, 'c'.repeat(64));
    assert.equal(writes[1].image_tag, 'alias');
    assert.deepEqual(
      results,
      writes.map(({ request_id }) => ({ id: request_id })),
    );
    incomplete = true;
    await enter(manual);
    await by(edit).fill('1.2.5');
    await enter(edit);
    const receipt = page.waitForResponse(endpoint + 'nodes/local/project-result');
    await enter(approve);
    await receipt;
    await page.clock.fastForward(17000);
    await by(
      '#deploy-dock [data-state=unknown][data-job="' + writes[2].request_id + '"]',
    ).waitFor();
    assert.equal(writes.length, 3);
    assert(results.slice(2).every(({ id }) => id === writes[2].request_id));
    await page.keyboard.press('Escape');
    frozen = true;
    wrongRelease = true;
    await page.goto(origin + '/#projects');
    const listed = by('.deployment small[title]');
    await listed.waitFor();
    assert.equal(await listed.getAttribute('title'), unknownVersion);
    assert(!(await listed.textContent()).includes(template.version));
    const late = page.waitForResponse(endpoint + 'nodes/local/installed-recipe');
    await page.goto(origin + '/#project/' + encodeURIComponent(id));
    await late;
    await by('[data-frozen-images]').waitFor();
    assert.equal((await appVersion.textContent()).trim(), unknownVersion);
    assert.equal(await by(manual).count(), 0);
    assert(await by('#view [data-action=restart]').isEnabled());
    // A previous built-in can predate explicit tags. Only the executor
    // can supply its image details, independently of the recipe version.
    delete app.image_tag;
    app.template_hash = 'b'.repeat(64);
    await page.goto(origin + '/#projects');
    await listed.waitFor();
    assert.equal(await listed.getAttribute('title'), unknownVersion);
    assert(!(await listed.textContent()).includes(template.version));
    node.template_image_tags = false;
    await page.reload();
    await listed.waitFor();
    assert.equal(await listed.getAttribute('title'), template.version);
    await page.goto(origin + '/#deploy/it-tools');
    await by('#deploy-form .recipe-setup').waitFor();
    assert.equal(await by(setup).count(), 0);
    api.check();
    await capture();
    console.log(
      'ok  template tags, stale offers, keyboard, locale, explicit approval and interrupted response',
    );
  } finally {
    recipe.resolve();
    offers.resolve();
    await page.close();
  }
};
