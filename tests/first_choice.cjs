// Accessible names on first login. This is a repeatable browser check, not a
// substitute for recording an unprompted participant's choices.
const assert = require('node:assert/strict');

module.exports = async function firstChoice(page) {
  const original = page.viewportSize();
  const home = page.url().split('#')[0] + '#overview';
  const actions = [
    [/обновить.*arivo/i, '#arivo-release-heading:focus'],
    [/ssh.*ключ.*пользовател/i, '#ssh-page [data-action=ssh-access-start]:focus'],
    [/ключ.*репозитор/i, '[data-form=create-git-key] [name=url]:focus'],
  ];
  const attempts = [],
    writes = [];
  const onRequest = (req) => {
    if (
      /\/(start-release|ssh-apply|ssh-admin-apply|service-control|source-access|server-reboot)$/.test(
        new URL(req.url()).pathname,
      )
    )
      writes.push(true);
  };
  page.on('request', onRequest);
  try {
    for (const [pattern, destination] of actions) {
      if (attempts.length) {
        await page.goto(home);
        await page.locator('.hero').waitFor();
        await page.setViewportSize({ width: 360, height: 800 });
      }
      const shortcuts = page.locator('.quick-actions > summary', { hasText: 'Быстрые действия' });
      await shortcuts.waitFor();
      const entry = await shortcuts.boundingBox();
      assert(entry?.y >= 0 && entry.y + entry.height <= page.viewportSize().height);
      const choice = page.getByRole('button', { name: pattern });
      assert.equal(await choice.count(), 0, 'No duplicate actions outside the closed disclosure');
      if (!attempts.length) await shortcuts.press('Enter');
      else await shortcuts.click();
      await choice.waitFor();
      assert.equal(await choice.count(), 1);
      const label = await choice.innerText();
      const bounds = await choice.boundingBox();
      assert(bounds?.y >= 0 && bounds.y + bounds.height <= page.viewportSize().height);
      if (!attempts.length) await choice.press('Enter');
      else await choice.click();
      await page.locator(destination).waitFor();
      attempts.push(label.replace(/\s+/g, ' '));
    }
    await page.keyboard.press('Escape');
    assert.deepEqual(writes, []);
    assert.deepEqual(attempts, [
      'Обновить Arivo',
      'SSH-ключ пользователя Linux',
      'Ключ репозитория Git',
    ]);
    console.log(
      'ok  first login through Quick actions by accessible label, incorrect transitions 0/3',
    );
  } finally {
    page.off('request', onRequest);
    await page.setViewportSize(original);
  }
};
