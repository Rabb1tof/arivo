const assert = require('node:assert/strict');

// Switch from the sidebar with the real editor left open underneath.
module.exports = async function chooseForDraft(page, tag) {
  await page.locator('#side [data-action=account-language]').press('Enter');
  const picker = page.locator('dialog[open] [data-language-picker]');
  const choice = picker.locator('[data-action=choose-language][data-id=' + tag + ']');
  await choice.press('Enter');
  await page
    .locator('html[lang=' + tag + '] dialog[open] [data-language-picker] [aria-busy=false]')
    .waitFor();
  assert.equal(await choice.getAttribute('aria-pressed'), 'true');
  await page.keyboard.press('Escape');
  await page.locator('dialog[open]').waitFor({ state: 'hidden' });
};
