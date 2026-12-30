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
  await select('compose');
  await act('browse-source').click();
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
  await act('compose-kind', 'server').click();
  assert.equal(await input('source').inputValue(), 'shop/compose.yaml');
  assert.equal(await by('#map-preview').textContent(), '');
  await select('docker');
  await page.setViewportSize(viewport);
  console.log('ok  source_picker_scoped_path_yaml_upload_and_preview_invalidation');
};
