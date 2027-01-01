const assert = require('node:assert/strict');

// Exercise the actual in-dialog picker without closing the reviewed action.
module.exports = async function chooseInDialog(page, tag) {
  const menu = page.locator('dialog[open] [data-action=dialog-language]');
  const selected = page.locator('dialog[open] [data-action=choose-language][data-id=' + tag + ']');
  await menu.press('Enter');
  await selected.press('Enter');
  await page
    .locator('html[lang=' + tag + '] dialog [data-language-picker] [aria-busy=false]')
    .waitFor();
  assert.equal(await selected.getAttribute('aria-pressed'), 'true');
  await menu.press('Enter');
  await selected.waitFor({ state: 'hidden' });
};
