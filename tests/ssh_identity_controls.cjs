// HTTPS page fixture. All endpoints are intercepted before DNS.
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
const chooseInDialog = require('./dialog_language.cjs');
const { captureScreen } = require('./ui_runner.cjs');
module.exports = async function sshIdentityControls(browser) {
  const page = await browser.newPage({ viewport: { width: 360, height: 800 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'ssh-identity-controls');
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const pub = by('[data-public-key]');
  const submit = by('[data-form=ssh-public-key] [type=submit]');
  const error = [];
  page.on('pageerror', (e) => error.push(e.message));
  page.setDefaultTimeout(7500);
  const commands = [];
  const claims = [];
  const claimLanguages = [];
  const keys = [];
  const token = 'a'.repeat(32) + '.' + 'b'.repeat(43);
  const fingerprint = (key) =>
    'SHA256:' +
    createHash('sha256')
      .update(Buffer.from(key.split(' ')[1], 'base64'))
      .digest('base64')
      .replace(/=+$/, '');
  const profile = origin + '/api/v1/panel/ssh-identities';
  try {
    const owner = { owner: 'qa', language: 'ru' };
    const changes = [];
    await page.route(origin + '/api/v1/auth/language', (r) => {
      owner.language = r.request().postDataJSON().language;
      changes.push(owner.language);
      return r.fulfill({ json: { language: owner.language } });
    });
    await page.route(origin + '/api/v1/auth/status', (r) =>
      r.fulfill({
        json: {
          registered: true,
          password: true,
          handoff: true,
          session: owner,
          server_tools: true,
        },
      }),
    );
    const reviewer = {
      user: 'reviewer',
      uid: 1601,
      shell: '/bin/bash',
      login: true,
      managed: true,
    };
    const node = origin + '/api/v1/nodes/local/';
    await page.route(origin + '/api/v1/panel/nodes', (r) =>
      r.fulfill({
        json: [
          {
            id: 'local',
            online: true,
            control: true,
            local: true,
            version: '0.18.0-rc.1',
            snapshot: { host: { name: 'panel-fixture' }, privileges: { enabled: ['ssh-admin'] } },
          },
        ],
      }),
    );
    await page.route(node + 'ssh-users', (r) =>
      r.fulfill({ json: { users: [reviewer], sessions: [] } }),
    );
    await page.route(node + 'ssh-config', (r) =>
      r.fulfill({
        json: {
          editable: true,
          settings: { port: 22, managed_keys: true },
          users: [{ name: 'reviewer', allowed: true }],
        },
      }),
    );
    await page.route(node + 'ssh-admin-access', (r) =>
      r.fulfill({
        json: {
          ...reviewer,
          key_management: true,
          keys: [],
          sessions: [],
          grants: [],
          history: [],
          original: [],
          audit: [],
        },
      }),
    );
    let invitation;
    await page.route(profile, (r) => {
      const body = r.request().postDataJSON();
      commands.push(body);
      if (body.action === 'save') {
        assert.equal(body.fingerprint, fingerprint(body.key));
        const row = { name: body.name, fingerprint: body.fingerprint, id: 'test-key' };
        keys.push(row);
        return r.fulfill({ json: row });
      }
      if (body.action === 'remove') {
        assert.equal(body.fingerprint, keys[0].fingerprint);
        keys.length = 0;
        return r.fulfill({ json: { removed: true } });
      }
      if (body.action === 'invite') {
        assert.equal(body.node, 'local');
        assert.equal(body.user, 'reviewer');
        const id = commands.filter((v) => v.action === 'invite').length;
        invitation = {
          id: 'link-' + id,
          node: body.node,
          user: body.user,
          name: body.name,
          deadline: Math.floor(Date.now() / 1000) + 900,
        };
        return r.fulfill({
          json: { ...invitation, token: id === 1 ? 'c'.repeat(32) + '.' + 'd'.repeat(43) : token },
        });
      }
      if (body.action === 'cancel') {
        assert.equal(body.id, invitation.id);
        invitation = null;
        return r.fulfill({ json: { cancelled: true } });
      }
      if (body.action === 'options' && invitation?.submitted) {
        const first = { id: 'foreign', fingerprint: 'SHA256:other', name: 'Other', login: 'other' };
        const alternate = { ...invitation, id: 'earlier', fingerprint: 'SHA256:earlier' };
        return r.fulfill({ json: { keys: [first, alternate, invitation] } });
      }
      return r.fulfill({
        json: { keys, assignments: [], invitations: invitation ? [invitation] : [] },
      });
    });
    await page.goto(origin + '/#settings');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('#view [data-action=ssh-profile]').click();
    await action('ssh-profile-add').click();
    await by('[data-form=ssh-public-key] [name=name]').fill('Notebook');
    await pub.fill('-----BEGIN OPENSSH PRIVATE KEY-----');
    assert.equal(await pub.inputValue(), '');
    assert(await submit.isDisabled());
    await by('[data-pub-file]').setInputFiles({
      name: 'invalid.pub',
      mimeType: 'text/plain',
      buffer: Buffer.from('-----BEGIN PRIVATE KEY-----'),
    });
    await by('[data-key-fingerprint]').filter({ hasText: 'Приватный ключ удалён' }).waitFor();
    assert.equal(commands.filter((x) => x.action === 'save').length, 0);
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    for (const [tag, help] of [
      ['de', 'private Schlüssel'],
      ['en', 'Private key removed'],
      ['ru', 'Приватный ключ удалён'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('[data-key-fingerprint]').innerText()).includes(help));
      assert.equal(await pub.inputValue(), '');
      assert(await submit.isDisabled());
      assert.equal(await by('[data-form=ssh-public-key] [name=name]').inputValue(), 'Notebook');
      assert(
        await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'key form overflow ' + tag,
      );
      await by('[data-key-fingerprint]').scrollIntoViewIfNeeded();
      await captureScreen(page, 'ssh-private-warning-' + tag + '-320');
    }
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 360, height: 800 });
    const alternative = await require('./ssh_browser_key.cjs')(page);
    if (alternative) {
      await action('ssh-profile-generate').click();
      await by('dialog [role=alert]')
        .filter({ hasText: /Ed25519.*\.pub/ })
        .waitFor();
      assert(await submit.isDisabled());
      await by('[data-pub-file]').setInputFiles(alternative);
      await page.waitForFunction(
        (text) => document.querySelector('[data-public-key]')?.value === text,
        alternative.buffer.toString(),
      );
    } else {
      const ready = page.waitForEvent('download');
      await action('ssh-profile-generate').click();
      const download = await ready;
      assert.equal(download.suggestedFilename(), 'arivo_ed25519');
      await download.delete();
    }
    const key = await pub.inputValue();
    assert(key.startsWith('ssh-ed25519 '));
    await by('[data-key-fingerprint]')
      .filter({ hasText: fingerprint(key) })
      .waitFor();
    assert(await by('dialog').evaluate((n) => n.scrollWidth <= n.clientWidth + 1));
    await submit.click();
    await by('#ssh-profile').filter({ hasText: 'Notebook' }).waitFor();
    await action('ssh-profile-remove').click();
    await by('dialog').filter({ hasText: 'Выданный доступ сохранится' }).waitFor();
    await action('confirm').click();
    await by('#ssh-profile').filter({ hasText: 'пока нет' }).waitFor();
    assert.equal(commands.filter((x) => x.action === 'save').length, 1);
    assert(!JSON.stringify(commands).includes('PRIVATE KEY'));
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users/reviewer');
    const invite = async () => {
      await action('ssh-invite').click();
      await by('[data-form=ssh-invitation] [name=name]').fill('Support');
      await by('[data-form=ssh-invitation] [type=submit]').click();
      return by('[data-ssh-offer-url]').inputValue();
    };
    const revoked = await invite();
    await action('ssh-invite-cancel').click();
    await action('confirm').click();
    await by('#ssh-profile').waitFor();
    assert(!(await page.content()).includes(revoked));
    await page.keyboard.press('Escape');
    const url = await invite();
    assert.equal(url, origin + '/#ssh-offer/' + token);
    assert.equal(commands.filter((v) => v.action === 'cancel').length, 1);
    assert.equal(await by('dialog').evaluate((n) => n.scrollWidth <= n.clientWidth + 1), true);
    assert(!JSON.stringify(commands).includes(token));
    assert.deepEqual(api.commands('ssh-key-apply'), []);
    await page.route(origin + '/api/v1/auth/ssh-offer', (r) => {
      const req = r.request();
      const body = req.postDataJSON();
      assert(!req.headers().authorization && !req.headers().cookie);
      assert(body.token === token);
      claims.push(body);
      claimLanguages.push(req.headers()['x-arivo-language']);
      return r.fulfill({
        json:
          body.action === 'inspect'
            ? { user: 'reviewer', deadline: Math.floor(Date.now() / 1000) + 900 }
            : { submitted: true, fingerprint: body.fingerprint },
      });
    });
    const profileChanges = changes.slice();
    assert.deepEqual(profileChanges, ['de', 'en', 'ru']);
    const loginLanguage = await page.evaluate(() => localStorage.getItem('arivo-language'));
    await hits(true);
    await page.goto(url);
    await by('[data-form=ssh-public-key]').waitFor();
    assert.equal(await by('html').getAttribute('lang'), 'en');
    assert.equal(await page.title(), 'Send public key · Arivo');
    assert(!page.url().includes(token));
    assert(!(await page.content()).includes(token));
    const file = { name: 'device.pub', mimeType: 'text/plain', buffer: Buffer.from(key) };
    await by('[data-pub-file]').setInputFiles(file);
    await by('[data-key-fingerprint]')
      .filter({ hasText: fingerprint(key) })
      .waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    await page.setViewportSize({ width: 320, height: 680 });
    await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
    for (const [tag, title] of [
      ['de', 'Öffentlichen Schlüssel senden'],
      ['en', 'Send public key'],
      ['ru', 'Передать публичный ключ'],
    ]) {
      await by('[data-language-picker=invitation] select').press('Enter');
      assert(
        await by('#arivo-choices').evaluate((list) => {
          const bounds = list.getBoundingClientRect();
          return (
            bounds.top >= 0 &&
            bounds.bottom <= innerHeight &&
            bounds.left >= 0 &&
            bounds.right <= innerWidth
          );
        }),
        'language list remains visible after scrolling the invitation',
      );
      await by('#arivo-choices [role=option][lang=' + tag + ']').click();
      await by(
        'html[lang=' + tag + '] [data-language-picker=invitation] [aria-busy=false]',
      ).waitFor();
      assert.equal(await page.title(), title + ' · Arivo');
      assert.equal(await by('#firstRunForm h1').innerText(), title);
      assert((await by('[data-key-fingerprint]').innerText()).includes(fingerprint(key)));
      assert.equal(await pub.inputValue(), key);
      assert(await submit.isEnabled());
      assert.deepEqual(changes, profileChanges);
      assert.equal(
        await page.evaluate(() => localStorage.getItem('arivo-language')),
        loginLanguage,
      );
      assert.equal(await page.evaluate(() => sessionStorage.getItem('arivo-entry-language')), null);
      assert.deepEqual(
        claims.map((c) => c.action),
        ['inspect'],
      );
      assert(!(await page.content()).includes(token));
      assert(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        'invitation overflow ' + tag,
      );
      assert(
        await by('.ssh-offer').evaluate((box) => box.scrollWidth <= box.clientWidth + 1),
        'clipped SSH invitation ' + tag,
      );
      await submit.scrollIntoViewIfNeeded();
      // Wait for the scrolled layer to paint before capturing a mobile frame.
      const reachable = await submit.evaluate(async (button) => {
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const box = button.getBoundingClientRect();
        return (
          box.top >= 0 &&
          box.bottom <= innerHeight &&
          button.contains(
            document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2),
          )
        );
      });
      assert(reachable, 'unreachable SSH submission ' + tag);
      await captureScreen(page, 'ssh-public-submit-' + tag + '-320');
    }
    await submit.click();
    await by('#firstRunForm').filter({ hasText: 'Ключ отправлен' }).waitFor();
    assert.deepEqual(changes, profileChanges);
    await page.evaluate(() => (document.documentElement.style.fontSize = ''));
    await page.setViewportSize({ width: 360, height: 800 });
    assert.deepEqual(
      claims.map((c) => c.action),
      ['inspect', 'submit'],
    );
    assert.deepEqual(claimLanguages, ['en', 'ru']);
    assert.equal(claims[1].key, key.split(' ').slice(0, 2).join(' '));
    assert(!JSON.stringify(claims).includes('PRIVATE KEY'));
    invitation = {
      ...invitation,
      login: 'Приглашение',
      submitted: true,
      invited: true,
      fingerprint: claims[1].fingerprint,
    };
    await hits(true);
    await page.goto(origin + '/#settings');
    await page.reload();
    await by('#view [data-action=ssh-profile]').click();
    await action('ssh-key-target').click();
    await action('ssh-new-key').click();
    await by('dialog [name=identity]').waitFor();
    assert.equal(await by('dialog [name=identity]').inputValue(), invitation.id);
    assert.equal(await by('dialog [data-fingerprint]').innerText(), invitation.fingerprint);
    const beforeReview = commands.length;
    for (const [tag, label] of [
      ['de', 'Einladung'],
      ['en', 'Invitation'],
      ['ru', 'Приглашение'],
    ]) {
      await chooseInDialog(page, tag);
      const selected = by('dialog [name=identity] option:checked');
      assert.equal(await selected.textContent(), label + ' · ' + invitation.name);
      assert.equal(await by('dialog [name=identity]').inputValue(), invitation.id);
      assert.equal(await by('dialog [data-fingerprint]').innerText(), invitation.fingerprint);
      assert.equal(commands.length, beforeReview);
    }
    assert.deepEqual(api.commands('ssh-key-apply'), []);
    assert(
      !(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]))).includes(token),
    );
    await page.keyboard.press('Escape');
    await page.goto(origin + '/#ssh-users');
    const assigned = {
      ...invitation,
      created: Math.floor(Date.now() / 1000),
      expires: 0,
      member: null,
      invited: false,
      login: 'qa',
      assignment: 'identity-id',
      id: 'active',
    };
    const seen = [];
    let pending = [
      { ...assigned, action: 'grant', request_id: 'pending-1', state: 'unconfirmed', busy: true },
    ];
    await page.route(profile, (r) =>
      r.fulfill({ json: { pending, assignments: [assigned], keys: [], invitations: [] } }),
    );
    await page.route(origin + '/api/v1/panel/ssh-identity-review', (r) => {
      const body = r.request().postDataJSON();
      seen.push(body);
      if (body.action === 'check') {
        assert.deepEqual(body, { action: 'check', request_id: 'pending-1' });
        if (seen.length === 1)
          return r.fulfill({
            json: { state: 'unconfirmed', message: 'Нет подтверждения от сервера' },
          });
        pending = [];
        return r.fulfill({ json: { state: 'confirmed', message: 'Назначения обновлены' } });
      }
      assert.deepEqual(body, {
        action: 'dismiss',
        request_id: 'pending-2',
        confirm: true,
        fingerprint: assigned.fingerprint,
      });
      pending = [];
      return r.fulfill({ json: { state: 'dismissed', message: 'Сверка завершена вручную' } });
    });
    await action('ssh-assignments').click();
    await by('[data-ssh-unconfirmed]').filter({ hasText: 'Команда ещё выполняется' }).waitFor();
    assert.equal(await by('dialog [name=who]').count(), 0);
    assert.equal(await by('dialog [data-action=ssh-dismiss-assignment]').count(), 0);
    pending[0].busy = false;
    await by('dialog [data-action=ssh-assignments]').click();
    await action('ssh-check-assignment').click();
    await by('[data-ssh-result]').filter({ hasText: 'Нет подтверждения' }).waitFor();
    assert.equal(await by('dialog [name=who]').count(), 0);
    assert(await by('dialog').evaluate((n) => n.scrollWidth <= n.clientWidth + 1));
    await action('ssh-check-assignment').click();
    await by('dialog [name=who]').waitFor();
    assert.equal(await by('[data-ssh-unconfirmed]').count(), 0);
    await page.keyboard.press('Escape');
    pending = [{ ...assigned, action: 'revoke', request_id: 'pending-2', state: 'unconfirmed' }];
    await page.goto(origin + '/#settings');
    await by('#view [data-action=ssh-profile]').click();
    await action('ssh-dismiss-assignment').click();
    await by('dialog').filter({ hasText: 'Действующий доступ сохранится' }).waitFor();
    const acknowledge = by('dialog [data-form=ssh-review-dismiss]');
    await acknowledge.locator('[type=submit]').click();
    assert.equal(seen.length, 2);
    await acknowledge.locator('[name=verified]').check();
    await acknowledge.locator('[type=submit]').click();
    await by('#ssh-profile [data-action=ssh-key-target]').waitFor();
    assert.equal(seen.length, 3);
    assert.equal(await by('[data-ssh-unconfirmed]').count(), 0);
    assert.deepEqual(api.commands('ssh-key-apply'), []);
    assert(!JSON.stringify(seen).includes(token));
    assert.deepEqual(error, []);
    api.check();
    await hits();
    console.log(
      'ok  profile keeps only public keys and an invitation submits once without session credentials',
    );
  } finally {
    await page.close();
  }
};
