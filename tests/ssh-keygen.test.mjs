import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { generateKeyPair } from '../web/ssh-keygen.js';

import { usePanelLanguage } from './panel_locale.mjs';

test('recipient can load downloaded keys with stock OpenSSH and gets exactly the submitted public key', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'arivo-ssh-'));
  const file = join(dir, 'id_ed25519');
  const seen = new Set();
  try {
    globalThis.location = { protocol: 'http:' };
    for (const [tag, msg] of [
      ['de', /Schlüssel/],
      ['en', /key/],
      ['ru', /ключа/],
    ]) {
      usePanelLanguage(tag);
      await assert.rejects(
        () => generateKeyPair('test'),
        (e) => msg.test(e.message) && e.message.includes('HTTPS'),
      );
    }
    globalThis.location.protocol = 'https:';
    for (const comment of [
      'Arivo',
      'work@example',
      'test\nnew-line',
      'Пример',
      '',
      'A'.repeat(200),
    ]) {
      const pair = await generateKeyPair(comment);
      assert.match(pair.publicKey, /^ssh-ed25519 [A-Za-z0-9+/=]+ [A-Za-z0-9_@. -]{1,64}$/);
      writeFileSync(file, pair.privateKey, { mode: 0o600 });
      const pub = execFileSync('ssh-keygen', ['-y', '-P', '', '-f', file], { encoding: 'utf8' });
      assert.equal(pub.trim(), pair.publicKey);
      seen.add(pub.split(' ')[1]);
    }
    assert.equal(seen.size, 6);
  } finally {
    delete globalThis.location;
    rmSync(dir, { recursive: true, force: true });
  }
});
