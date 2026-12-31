const assert = require('node:assert/strict');

module.exports = async ({ page, api, by, act, input, submit, shot }) => {
  const viewport = page.viewportSize();
  const select = (id) => act('source-kind', id).click();
  assert.equal(await by('[data-action=source-kind]').count(), 5);
  assert.equal(await by('#file-guide').isVisible(), false);
  await select('systemd');
  assert.match(await by('#source-help').textContent(), /\.\/app/);
  await input('source').fill('/srv/arivo/sources/bot/worker');
  assert.equal(await input('source').inputValue(), 'bot/worker');
  await input('source').fill('../outside');
  assert.equal(await input('source').evaluate((x) => x.checkValidity()), false);
  const languagePath = /\/auth\/language$/;
  const saveLanguage = (r) => r.fulfill({ json: r.request().postDataJSON() });
  await page.route(languagePath, saveLanguage);
  const choose = require('./draft_language.cjs');
  for (const [tag, inside] of [
    ['de', 'innerhalb von'],
    ['en', 'within'],
    ['ru', 'внутри'],
  ]) {
    await choose(page, tag);
    assert.equal(await input('source').inputValue(), '../outside');
    const message = await input('source').evaluate((el) => el.validationMessage);
    assert(message.includes(inside) && message.includes('/srv/arivo/sources/'));
    assert.equal(api.commands('source-files').length, 0);
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          [
            ...document.querySelectorAll(
              '#project-source .btn, #project-source label.field, #project-source .seg button',
            ),
          ].every((el) => !el.clientWidth || el.scrollWidth <= el.clientWidth + 1),
      ),
    );
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 1366, height: 840 });
  }
  await select('compose');
  await act('browse-source').click();
  for (const tag of ['de', 'en', 'ru']) {
    await require('./dialog_language.cjs')(page, tag);
    assert.equal(await act('browse-source', 'shop').innerText(), 'shop/');
    assert.equal(api.commands('source-files').length, 1);
  }
  await act('browse-source', 'shop').click();
  await act('pick-source', 'shop/compose.yaml').click();
  assert.equal(await input('source').inputValue(), 'shop/compose.yaml');
  assert.equal(await by('#source-path').textContent(), '/srv/arivo/sources/shop/compose.yaml');
  assert.equal(await input('source').evaluate((x) => x === document.activeElement), true);
  assert.equal(api.commands('source-files').at(-1).directory, 'shop');
  await shot('server-source');
  await page.setViewportSize({ width: 360, height: 800 });
  await by('#file-guide summary').click();
  await shot('server-source-mobile');
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  // A new server sends independent field IDs. Even with no other changes,
  // the user must see the logging policy before deployment.
  await page.route(
    /\/nodes\/local\/preview$/,
    (route) =>
      route.fulfill({
        json: {
          hash: 'file-fingerprint',
          service: 'web',
          changes: [],
          deployment_fields: ['compose_logs'],
          deployment_review: { 'Compose-Protokolle · web': 'local · 5m × 2' },
        },
      }),
    { times: 1 },
  );
  await submit('#deploy-form');
  await by('#map-preview').getByText('Compose-Protokolle · web').waitFor();
  await by('#deploy-form [type=submit]').filter({ hasText: 'Подтвердить запуск' }).waitFor();
  assert.equal(api.commands('deploy').length, 0);
  await act('compose-kind', 'inline').click();
  const yaml = 'services:\n  web:\n    image: nginx:alpine\n';
  await input('yaml').fill(yaml);
  await act('editor-mode', 'pro').click();
  await act('editor-mode', 'simple').click();
  assert.equal(await input('yaml').inputValue(), yaml);
  await submit('#deploy-form');
  await by('#deploy-form[data-preview=confirmed]').waitFor();
  const pasted = api.commands('preview').at(-1).config;
  assert.equal(pasted.compose_yaml, yaml);
  assert.equal(pasted.source, 'compose.yaml');
  assert.equal(api.commands('deploy').length, 0);
  await input('yaml').fill(yaml + '# edited');
  assert.equal(await by('#map-preview').textContent(), '');
  await by('input[data-change=load-compose]').setInputFiles({
    name: 'shop.yml',
    mimeType: 'text/yaml',
    buffer: Buffer.from(yaml),
  });
  await page.waitForFunction((text) => document.getElementById('inline-yaml').value === text, yaml);
  await act('preview').click();
  await by('#deploy-form[data-preview=confirmed]').waitFor();
  assert.deepEqual(api.commands('preview').at(-1).config, pasted);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  await shot('inline-compose-mobile');
  await page.setViewportSize({ width: 1366, height: 840 });
  const previews = api.commands('preview').length;
  for (const tag of ['en', 'de', 'ru']) {
    await choose(page, tag);
    assert.equal(await input('yaml').inputValue(), yaml);
    assert.equal(await by('#deploy-form').getAttribute('data-preview'), 'confirmed');
    assert.equal(api.commands('preview').length, previews);
    assert.equal(api.commands('deploy').length, 0);
    assert.equal(api.commands('source-files').length, 2);
  }
  await page.unroute(languagePath, saveLanguage);
  await act('compose-kind', 'server').click();
  assert.equal(await input('source').inputValue(), 'shop/compose.yaml');
  assert.equal(await by('#map-preview').textContent(), '');
  await select('docker');
  await page.setViewportSize(viewport);
  console.log('ok  source_picker_scoped_path_yaml_upload_and_preview_invalidation');
};
