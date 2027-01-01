// Controlled responses exercise the form/preview/deploy boundary without
// touching Docker. tests/browser.cjs separately reads the real Rust catalog.
const assert = require('node:assert/strict');

module.exports = async function templateControls(page) {
  const match = /\/api\/v1\/nodes\/local\/(templates|projects|preview|deploy|template-telegram)$/;
  const port = (protocol, host, target = host) => ({ protocol, host, target, public: false });
  const base = {
    category: 'VPN',
    about: 'Unrecognized revision · <em>Édition</em>',
    notice: 'Changed notice · <em>Тест</em>',
    name: 'Outline Server',
    id: 'outline',
    cpu: 1,
    memory: 512,
    disk: 2,
    version: '1',
    fields: { PUBLIC_HOST: '' },
    secrets: ['SB_API_PREFIX'],
    hash: 'catalog-v1',
    port: 0,
    ports: [port('tcp', 18388), port('udp', 18388), port('tcp', 19091, 9091)],
  };
  const catalog = [
    base,
    { ...base, id: 'telemt', name: 'Telemt', secrets: ['TG_SECRET'], ports: [port('tcp', 8443)] },
    {
      ...base,
      id: 'postgres',
      name: 'PostgreSQL',
      fields: {},
      secrets: ['POSTGRES_PASSWORD'],
      ports: [port('tcp', 5432)],
    },
  ];
  let hash = 'outdated',
    preview,
    deployment;
  const projects = [];
  const by = (selector) => page.locator(selector);
  const input = (key) => by('#deploy-form [name="' + key + '"]');
  const submit = () => by('#deploy-form button[type=submit]').click();
  const pick = async (id) => {
    await by('.recipe-card[data-id="' + id + '"]').click();
    await by('#deploy-form .recipe-setup').waitFor();
  };
  await page.route(match, (route) => {
    const op = route.request().url().split('/').at(-1);
    const body = route.request().postDataJSON();
    if (op === 'projects') return route.fulfill({ json: projects });
    if (op === 'templates') return route.fulfill({ json: catalog });
    if (op === 'template-telegram')
      return route.fulfill({
        json: {
          link:
            'tg://proxy?server=' + body.host + '&port=' + body.port + '&secret=dd' + body.secret,
          qr: 'PHN2Zy8+',
        },
      });
    if (op === 'preview') {
      preview = body;
      return route.fulfill({ json: { hash, services: ['app'], service: 'app', changes: [] } });
    }
    deployment = body;
    const { env, ...rest } = body.config;
    const app = {
      ...rest,
      id: 'outline:prod',
      variables: Object.keys(env),
      runtime: { targets: [], running: true, outline_fingerprint: 'A'.repeat(64) },
    };
    projects.push(app);
    return route.fulfill({ json: app });
  });
  try {
    await by('[data-action=go][data-id=deploy]').first().click();
    await by('[data-action=source-kind][data-id=templates]').click();
    const raw = by('.recipe-card[data-id=telemt] .recipe-copy');
    await raw.waitFor();
    assert((await raw.innerText()).includes(base.about));
    assert.equal(await raw.locator('em').count(), 0);
    await pick('telemt');
    assert((await by('.recipe-setup').innerText()).includes(base.notice));
    assert.equal(await by('.recipe-setup em').count(), 0);
    await input('recipe.PUBLIC_HOST').fill('proxy.example.org');
    await input('publicClient').check();
    await submit();
    await by('#deploy-form [role=alert]').filter({ hasText: 'Шаблон изменился' }).waitFor();
    assert.equal(deployment, undefined);
    hash = base.hash;
    await submit();
    await by('.tg-access summary').click();
    assert.match(await by('.tg-access a').getAttribute('href'), /port=8443&secret=dd[a-f0-9]{32}$/);
    await input('clientPort').fill('9443');
    assert.equal(await by('.tg-access').count(), 0);
    await by('#deploy-form [data-action=go][data-id=templates]').click();
    await pick('postgres');
    assert.equal(await input('publicClient').count(), 0);
    await input('clientPort').fill('15432');
    await submit();
    await by('.tg-access summary').click();
    assert.match(await by('.tg-access code').textContent(), /@127.0.0.1:15432\/app/);
    await by('#deploy-form [data-action=go][data-id=templates]').click();
    await pick('outline');
    await by('.recipe-setup')
      .getByText(/откройте «Клиенты»/)
      .waitFor();
    await input('recipe.PUBLIC_HOST').fill('edge.example.org');
    await input('publicClient').check();
    await input('clientPort').fill('18444');
    const secret = await input('recipe.SB_API_PREFIX').inputValue();
    await by('[data-action=recipe-show]').click();
    assert.equal(await input('recipe.SB_API_PREFIX').getAttribute('type'), 'text');
    await submit();
    await by('#deploy-form[data-preview=confirmed]').waitFor();
    assert.equal(deployment, undefined);
    assert.deepEqual(preview.config.ports, [
      { ...port('tcp', 18444), public: true },
      { ...port('udp', 18444), public: true },
      port('tcp', 19091, 9091),
    ]);
    await submit();
    const tunnel = by('[data-access=outline] code').first();
    await by('[data-access=outline] summary').waitFor();
    assert.equal(await tunnel.isVisible(), false);
    await by('[data-access=outline] summary').click();
    assert.match(await tunnel.textContent(), /ssh -N -L 127.0.0.1:19091/);
    assert.equal(await tunnel.isVisible(), true);
    assert.equal(deployment.preview, hash);
    assert.deepEqual(deployment.config, preview.config);
    assert.equal(
      await page.evaluate(
        (key) => JSON.stringify([localStorage, sessionStorage]).includes(key),
        secret,
      ),
      false,
    );
    await by('[data-form=template-export] input[name=secret]').fill(secret);
    await by('[data-form=template-export] button[type=submit]').click();
    await by('dialog[open] code').waitFor();
    assert.deepEqual(JSON.parse(await by('dialog code').textContent()), {
      apiUrl: 'https://127.0.0.1:19091/' + secret,
      certSha256: 'A'.repeat(64),
    });
    await page.keyboard.press('Escape');
    await by('[data-action=redeploy]').filter({ hasText: 'Настроить порты' }).click();
    await input('managerPort').waitFor();
    assert.equal(await input('clientPort').inputValue(), '18444');
    assert.equal(await input('publicClient').isChecked(), true);
    assert.equal(await input('recipe.SB_API_PREFIX').count(), 0);
    await input('publicClient').uncheck();
    await submit();
    await by('#deploy-form[data-preview=confirmed]').waitFor();
    assert.equal(preview.merge_env, true);
    assert.deepEqual(preview.config.env, {});
    assert.ok(preview.config.ports.every((p) => !p.public));
    console.log('ok  templates_review_hash_secrets_udp_manager_and_private_database');
  } finally {
    await page.unroute(match);
  }
};
