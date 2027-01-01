const { generateKeyPairSync } = require('node:crypto');

// The Windows WebKit build can download blobs but may lack Ed25519.
// Keep the browser download mandatory in Chromium and whenever supported.
// Otherwise exercise the product's .pub alternative with a disposable key.
module.exports = async function publicFileIfNeeded(page) {
  if (page.context().browser().browserType().name() !== 'webkit') return null;
  const supported = await page.evaluate(async () => {
    try {
      await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify']);
      return true;
    } catch (e) {
      if (e.name !== 'NotSupportedError') throw e;
      return false;
    }
  });
  if (supported) return null;
  const { publicKey } = generateKeyPairSync('ed25519');
  const bytes = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url');
  const record = Buffer.concat([
    Buffer.from([0, 0, 0, 11]),
    Buffer.from('ssh-ed25519'),
    Buffer.from([0, 0, 0, 32]),
    bytes,
  ]);
  const text = 'ssh-ed25519 ' + record.toString('base64') + ' device';
  return { name: 'device.pub', mimeType: 'text/plain', buffer: Buffer.from(text) };
};
