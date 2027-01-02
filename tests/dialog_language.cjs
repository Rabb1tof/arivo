const assert = require('node:assert/strict');

// Simulate an account preference arriving while an unrelated dialog is open.
// The real sidebar interaction, including a delayed save, lives in profile_languages.cjs.
module.exports = async function chooseInDialog(page, tag) {
  const dialogs = page.locator('dialog[open]');
  const current = await dialogs.last().elementHandle();
  assert.equal(
    await dialogs.locator('[data-action=dialog-language], [data-language-picker]').count(),
    0,
  );
  const language = await page.evaluate(async (tag) => {
    const { currentLocale } = await import('/language.js');
    if (tag !== currentLocale()) {
      const { auth } = await import('/client.js');
      const { accountLanguage } = await import('/language-picker.js');
      const result = await auth('language', { language: tag });
      if (result.language !== tag || !(await accountLanguage(tag)))
        throw Error('Language unavailable');
    }
    return currentLocale();
  }, tag);
  assert.equal(language, tag);
  assert.equal(await page.locator('html').getAttribute('lang'), tag);
  assert(await current.evaluate((el) => el.isConnected && el.open));
};
