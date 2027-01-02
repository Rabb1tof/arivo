// UI exercises a fixed remote directory. This fixture has no privileged socket.
const assert = require('node:assert/strict');
const chooseInDialog = require('./dialog_language.cjs');
module.exports = async ({ page, nav, shot, assertNoOverflow }) => {
  const by = (s) => page.locator(s);
  const action = (name, id) =>
    by('[data-action="' + name + '"]' + (id ? '[data-id="' + id + '"]' : '') + ':visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const close = () => page.keyboard.press('Escape');
  const viewport = page.viewportSize();
  const route =
    /\/nodes\/local\/(?:linux-accounts?|linux-account-(?:apply|delete|plan)|ssh-(?:users|access))$/;
  const data = {
    available: true,
    homes: '/var/lib/arivo-users',
    audit: [],
    sessions: [{ user: 'root', ip: '192.0.2.4', tty: 'pts/2', time: '2026-09-10 12:00' }],
    users: [
      {
        user: 'root',
        uid: 0,
        gid: 0,
        primary: 'root',
        groups: [],
        login: true,
        shell: '/bin/bash',
        password_state: 'L',
        managed: false,
        writable: false,
        reason: 'Системная запись',
      },
    ],
    groups: [
      {
        group: 'sudo',
        gid: 25,
        primary: [],
        members: [],
        writable: false,
        reason: 'Системная запись',
      },
    ],
  };
  const calls = [];
  const plans = [];
  const group = (name) => data.groups.find((g) => g.group === name);
  const user = (name) => data.users.find((u) => u.user === name);
  await page.route(route, async (r) => {
    const req = r.request().postDataJSON(),
      op = r.request().url().split('/').pop();
    const send = (json) => r.fulfill({ json });
    if (op === 'ssh-users') return send(data);
    if (op === 'ssh-access')
      return send({
        ...user(req.user),
        suggestion: 'AuthorizedKeysFile .ssh/authorized_keys /etc/ssh/arivo-keys/%u-%U',
        original: [],
        sessions: [],
        grants: [],
        history: [],
        audit: [],
      });
    if (op === 'linux-accounts') return send(data);
    const remove = req.action.endsWith('-delete');
    if (op === 'linux-account-plan') {
      plans.push(req);
      return send({
        plan: 'checked',
        prepared: 1780000000,
        name: req.name,
        summary: 'Операция Linux · ' + req.name,
        labels:
          req.action === 'user-delete'
            ? {
                summary: {
                  key: 'server.ssh_linux.user_delete',
                  args: { name: req.name, uid: '20001' },
                },
                notice: {
                  key: 'server.ssh_linux.user_delete_effect',
                  args: { uid: '20001', count: 0, home: '/var/lib/arivo-users/' + req.name },
                },
              }
            : undefined,
        label: req.label,
        operation: remove ? 'linux-account-delete' : 'linux-account-apply',
        notice: remove
          ? 'Файлы сохранятся. Не назначайте старый UID повторно.'
          : 'Право включится после входа.',
      });
    }
    assert(req.confirm && req.plan === 'checked' && req.request_id);
    assert.equal(op, remove ? 'linux-account-delete' : 'linux-account-apply');
    if (remove) assert.equal(req.confirm_name, req.name);
    calls.push(req);
    switch (req.action) {
      case 'group-create':
        data.groups.push({
          group: req.name,
          primary: [],
          members: [],
          gid: 20000 + calls.length,
          managed: true,
          writable: true,
        });
        break;
      case 'group-rename':
        group(req.name).group = req.next_name;
        break;
      case 'group-delete':
        data.groups = data.groups.filter((g) => g.group !== req.name);
        break;
      case 'user-create':
        data.users.push({
          user: req.name,
          label: req.label,
          managed: true,
          uid: 20001,
          writable: true,
          gid: group(req.group).gid,
          primary: req.group,
          groups: [],
          shell: req.login ? '/bin/bash' : '/usr/sbin/nologin',
          login: req.login,
          password_state: 'L',
        });
        group(req.group).primary = [req.name];
        group(req.group).busy = 'Основная группа используется';
        break;
      case 'user-edit':
        Object.assign(user(req.name), {
          label: req.label,
          login: req.login,
          shell: req.login ? '/bin/bash' : '/usr/sbin/nologin',
        });
        break;
      case 'join':
        user(req.name).groups = [req.group];
        group(req.group).members = [req.name];
        group(req.group).busy = 'Группа используется';
        break;
      case 'leave':
        user(req.name).groups = [];
        group(req.group).members = [];
        group(req.group).busy = '';
        break;
      case 'user-delete':
        group(user(req.name).primary).busy = '';
        group(user(req.name).primary).primary = [];
        data.users = data.users.filter((u) => u.user !== req.name);
        break;
      default:
        assert.fail('unexpected account command');
    }
    data.audit.push({ message: 'Изменение · ' + req.name, ts: 1780000000, login: 'admin' });
    return send({ ok: true, applied: true });
  });
  const ready = async () => {
    await by('#linux-directory').waitFor();
    await page.waitForFunction(() => !document.querySelector('#view[aria-busy]'));
    await assertNoOverflow(page);
  };
  const change = async (name, fields = {}) => {
    const before = calls.length;
    await action('linux-action', name).click();
    const deleting = name.endsWith('-delete');
    if (!deleting) {
      for (const [key, value] of Object.entries(fields)) {
        if (key === 'login') await field(key).setChecked(value);
        else if (key === 'group') await field(key).selectOption(value);
        else await field(key).fill(value);
      }
      if (name === 'user-create') {
        assert.equal(await by('dialog [name=group] [value=sudo]').count(), 0);
        await shot('linux-new-user-mobile');
      }
      await submit();
    }
    await by('[data-form=linux-apply]').waitFor();
    assert.equal(calls.length, before);
    if (deleting) {
      await field('confirm_name').fill('wrong');
      await submit();
      await by('dialog [role=alert]')
        .getByText(/Введите имя/)
        .waitFor();
      assert.equal(calls.length, before);
      if (name === 'user-delete') {
        const reviewed = plans.length;
        await page.setViewportSize({ width: 320, height: 680 });
        await page.evaluate(() => (document.documentElement.style.fontSize = '32px'));
        for (const [tag, error, title, warning] of [
          ['de', 'genau wie oben', 'Benutzer löschen', 'Vergeben Sie diese UID nicht erneut'],
          ['en', 'exactly as shown', 'Delete user', 'Do not reuse this UID'],
          ['ru', 'точно как показано', 'Удалить пользователя', 'Не назначайте этот UID повторно'],
        ]) {
          await chooseInDialog(page, tag);
          assert.equal(await field('confirm_name').inputValue(), 'wrong');
          assert((await field('confirm_name').locator('..').innerText()).includes(fields.name));
          assert((await by('dialog [role=alert]').innerText()).includes(error));
          assert.equal(await by('dialog [type=submit]').innerText(), title);
          const impact = await by('dialog .grant-review').innerText();
          assert(
            impact.includes(warning) &&
              impact.includes('UID 20001') &&
              impact.includes('/var/lib/arivo-users/' + fields.name),
            impact,
          );
          assert.equal(calls.length, before);
          assert.equal(plans.length, reviewed);
          await assertNoOverflow(page);
          assert(
            await by('dialog').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
            'delete dialog width ' + tag,
          );
          await by('dialog [type=submit]').scrollIntoViewIfNeeded();
          await shot('linux-delete-' + tag + '-320');
        }
        await page.evaluate(() => (document.documentElement.style.fontSize = ''));
        await page.setViewportSize({ width: 375, height: 815 });
      }
      await field('confirm_name').fill(fields.name);
      if (name === 'user-delete') await shot('linux-delete-mobile');
    }
    await assertNoOverflow(page);
    const refreshed = page.waitForResponse((r) => r.url().endsWith('/linux-accounts'));
    await submit();
    await refreshed;
    await ready();
    assert.equal(calls.at(-1).action, name);
  };
  try {
    await nav('overview');
    await by('.quick-actions summary').click();
    await action('linux-open').click();
    await ready();
    await by('[name=linux-search]').fill('root');
    await action('linux-user', 'root').click();
    await by('#linux-profile')
      .getByText(/Системная запись/)
      .waitFor();
    assert.equal(await by('dialog [data-action=linux-action]').count(), 0);
    await close();
    await change('group-create', { name: 'staffqa' });
    await action('linux-view', 'groups').click();
    await action('linux-group', 'staffqa').waitFor();
    await change('group-create', { name: 'draft' });
    await action('linux-group', 'draft').click();
    await change('group-rename', { next_name: 'supportqa' });
    await action('linux-view', 'users').click();
    await action('linux-action', 'user-create').waitFor();
    await page.setViewportSize({ width: 360, height: 800 });
    await action('linux-action', 'user-create').click();
    await field('name').fill('root');
    await field('label').fill('Дежурный München');
    await field('group').selectOption('staffqa');
    await field('login').check();
    const inspected = plans.length;
    for (const [tag, reason] of [
      ['de', 'reserviert'],
      ['en', 'reserved'],
      ['ru', 'зарезервировано'],
    ]) {
      await chooseInDialog(page, tag);
      assert((await by('#linux-error-name').innerText()).includes(reason));
      assert.equal(await field('name').getAttribute('aria-invalid'), 'true');
      assert.equal(await field('name').inputValue(), 'root');
      assert.equal(await field('label').inputValue(), 'Дежурный München');
      assert.equal(await field('group').inputValue(), 'staffqa');
      assert(await field('login').isChecked());
      assert(await by('dialog [type=submit]').isDisabled());
      assert.equal(plans.length, inspected);
    }
    await close();
    await change('user-create', {
      name: 'readerqa',
      label: 'Сотрудник',
      group: 'staffqa',
      login: true,
    });
    await action('linux-user', 'readerqa').click();
    await change('user-edit', { label: 'Дежурный', login: false });
    await action('linux-user', 'readerqa').click();
    await change('join', { group: 'supportqa' });
    await action('linux-user', 'readerqa').click();
    await by('#linux-profile').getByText('Дежурный', { exact: true }).waitFor();
    await by('#linux-profile').getByText('supportqa', { exact: true }).waitFor();
    await shot('linux-user-mobile');
    await close();
    await page.setViewportSize(viewport);
    await shot('linux-directory');
    await action('linux-view', 'groups').click();
    await action('linux-group', 'supportqa').click();
    assert.equal(await by('dialog [data-id=group-delete]').count(), 0);
    await close();
    await action('linux-view', 'users').click();
    await action('linux-user', 'readerqa').click();
    await change('leave', { group: 'supportqa' });
    await action('linux-user', 'readerqa').click();
    await action('ssh-user', 'readerqa').click();
    await by('.ssh-how summary').click();
    await by('[data-ssh-source]')
      .getByText(/AuthorizedKeysFile/)
      .waitFor();
    await action('go', 'linux-users').click();
    await ready();
    await page.setViewportSize({ width: 375, height: 815 });
    await action('linux-user', 'readerqa').click();
    await change('user-delete', { name: 'readerqa' });
    await action('linux-view', 'groups').click();
    await action('linux-group', 'staffqa').click();
    await change('group-delete', { name: 'staffqa' });
    assert.equal(calls.length, 9);
  } finally {
    await page.unroute(route);
    await page.setViewportSize(viewport);
  }
  await nav('overview');
  console.log('ok  linux_user_group_scoped_changes_and_review_desktop_mobile');
};
