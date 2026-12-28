// No external API or system commands. Exercise routing, role and generation boundaries.
const assert = require('node:assert/strict');
const path = require('node:path');
const { fixture, origin } = require('./control_fixture.cjs');
const { startCoverage } = require('./ui_coverage.cjs');
module.exports = async function navigationControls(browser) {
  const page = await browser.newPage({ viewport: { width: 1480, height: 940 }, locale: 'ru-RU' });
  const api = await fixture(page);
  const hits = await startCoverage(page, 'navigation-controls');
  page.setDefaultTimeout(7500);
  const by = (selector) => page.locator(selector);
  const action = (name) => by('[data-action="' + name + '"]:visible').first();
  const field = (name) => by('dialog [name="' + name + '"]');
  const submit = () => by('dialog [type=submit]').click();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const close = async () => {
    await page.keyboard.press('Escape');
    await by('#modal[open]').waitFor({ state: 'hidden' });
  };
  const ready = async () => by('#view[aria-busy]').waitFor({ state: 'detached' });
  const shot = async (label) => {
    if (process.env.ARIVO_SCREENSHOTS)
      await page.screenshot({ path: path.join(process.env.ARIVO_SCREENSHOTS, label + '.png') });
  };
  const noOverflow = async () =>
    assert(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth + 1 &&
          [...document.querySelectorAll('dialog[open],#side')].every(
            (el) => el.scrollWidth <= el.clientWidth + 1,
          ),
      ),
    );
  const base = origin + '/api/v1/';
  const reply = (url, callback) =>
    page.route(base + url, (r) => r.fulfill({ json: callback(r.request().postDataJSON()) }));
  const snapshot = {
    host: { name: 'panel-fixture', cores: 2, total: 2 ** 30, capacity: 8 * 2 ** 30 },
    free: 4 * 2 ** 30,
    ram: 2 ** 28,
    disk: 4 * 2 ** 30,
    cpu: 12,
    ts: Math.floor(Date.now() / 1000),
    privileges: { enabled: ['linux-users', 'services'] },
  };
  const local = {
    id: 'local',
    version: '0.18.0-rc.1',
    local: true,
    online: true,
    control: true,
    snapshot,
  };
  let nodes = [local];
  let listener = {
    listening: false,
    port: null,
    local_only: false,
    invitations: 0,
    servers: 0,
    online: 0,
    revision: 'off',
  };
  const closed = [];
  const data = {
    available: true,
    homes: '/var/lib/arivo-users',
    reserved_names: ['admin', 'root', 'docker', 'wheel'],
    users: [],
    groups: [],
    sessions: [],
  };
  const applied = [];
  try {
    await reply('auth/status', () => ({
      registered: true,
      password: true,
      handoff: true,
      session: { owner: 'qa' },
      server_tools: true,
    }));
    await reply('panel/nodes', () => nodes);
    await reply('panel/fleet-status', () => listener);
    await reply('panel/disable-fleet', (body) => {
      assert.equal(body.revision, listener.revision);
      closed.push(body.revision);
      listener = {
        ...listener,
        listening: false,
        port: null,
        revision: 'disabled',
        invitations: 0,
      };
      return true;
    });
    await reply('nodes/local/linux-accounts', () => data);
    await reply('nodes/local/linux-account-plan', (body) => ({
      name: body.name,
      operation: 'linux-account-apply',
      plan: 'reviewed',
      prepared: 1234500,
      summary: 'Операция · ' + body.name,
      notice: 'Проверьте параметры',
    }));
    await reply('nodes/local/linux-account-apply', (body) => {
      assert(body.confirm && body.plan === 'reviewed' && body.request_id);
      applied.push(body.action);
      if (body.action === 'group-create')
        data.groups.push({
          group: body.name,
          gid: 25001,
          managed: true,
          writable: true,
          members: [],
          primary: [],
        });
      else
        data.users.push({
          user: body.name,
          primary: body.group,
          gid: 25001,
          uid: 25002,
          label: body.label,
          managed: true,
          writable: true,
          login: body.login,
          groups: [],
        });
      return { ok: true, applied: true };
    });
    await reply('panel/jobs', () => ({ jobs: [], builtin: [], events: [] }));
    await page.goto(origin + '/#overview');
    await by('[data-form=handoff] [name=code]').fill('transition');
    await by('[data-form=handoff] [type=submit]').click();
    await by('.overview-actions [data-action=linux-open]').waitFor();
    await by('.overview-actions [data-action=linux-groups]').waitFor();
    assert.equal(await by('#side .brand + .server-switch .nodeSelect').count(), 1);
    const menu = by('.nodeSelect');
    await menu.press('Enter');
    await by('#arivo-choices [role=option]').filter({ hasText: 'В сети' }).waitFor();
    await page.keyboard.press('Escape');
    assert(await menu.evaluate((el) => el === document.activeElement));
    await by('#side [data-rail][data-id=nodes]').click();
    await by('#side [aria-current=page][data-id=nodes]').waitFor();
    await by('#head h1').filter({ hasText: 'Серверы' }).waitFor();
    assert.match(await page.title(), /^Серверы ·/);
    await by('.server-grid.single').waitFor();
    assert.equal(await by('.fleet-summary').count(), 0);
    assert(
      await by('.server-card').evaluate((el) => el.clientWidth >= el.parentElement.clientWidth - 4),
    );
    for (const action of [
      'linux-open',
      'linux-groups',
      'ssh-open',
      'node-components',
      'node-services',
      'node-disks',
      'node-updates',
    ])
      assert.equal(await by('.server-card [data-action=' + action + ']').count(), 1);
    await by('#agent-connection summary').click();
    await by('[data-fleet-label]').filter({ hasText: 'Приём выключен' }).waitFor();
    assert.equal(await by('[data-action=stop-fleet]').count(), 0);
    await shot('server-single');
    await action('linux-open').click();
    await page.waitForURL(/#linux-users$/);
    await by('[data-id=user-create]').click();
    await field('name').fill('admin');
    await by('.linux-field-warning').filter({ hasText: 'зарезервировано' }).waitFor();
    assert(await by('dialog [type=submit]').isDisabled());
    await field('name').fill('reader');
    await field('label').fill('Сотрудник');
    await field('login').check();
    await action('linux-add-primary').click();
    await field('name').fill('reader');
    await by('.linux-field-warning').filter({ hasText: 'по-разному' }).waitFor();
    await field('name').fill('readers');
    await submit();
    await by('[data-form=linux-apply]').waitFor();
    assert.deepEqual(applied, []);
    await submit();
    await field('group').waitFor();
    assert.equal(await field('group').inputValue(), 'readers');
    assert.equal(await field('label').inputValue(), 'Сотрудник');
    assert(await field('login').isChecked());
    assert.equal(await field('name').inputValue(), 'reader');
    await page.setViewportSize({ width: 360, height: 800 });
    await noOverflow();
    await shot('linux-continue-after-group');
    await submit();
    await action('linux-back').click();
    await field('group').waitFor();
    assert.equal(await field('name').inputValue(), 'reader');
    await submit();
    await by('[data-form=linux-apply]').waitFor();
    await submit();
    await by('[data-action=linux-user][data-id=reader]').waitFor();
    assert.deepEqual(applied, ['group-create', 'user-create']);
    await page.goto(origin + '/#ssh-users/%40linux/groups');
    await by('[data-action=linux-group][data-id=readers]').waitFor();
    await noOverflow();
    await page.goto(origin + '/#linux-users/create-ssh');
    await field('to_ssh').waitFor();
    assert((await field('login').isChecked()) && (await field('to_ssh').isChecked()));
    await close();
    await page.setViewportSize({ width: 1440, height: 930 });
    console.log(
      'ok  a single server uses the full width and a new Linux group resumes the right draft',
    );

    nodes = [
      local,
      { ...local, id: 'edge', name: 'Edge', local: false },
      { ...local, id: 'watch', name: 'Observer', local: false, online: false, control: false },
    ];
    listener = {
      listening: true,
      port: 8732,
      local_only: true,
      servers: 2,
      online: 1,
      invitations: 2,
      revision: 'first',
    };
    await by('#side [data-id=nodes]').click();
    await by('.fleet-summary').waitFor();
    assert.equal(await by('.server-card').count(), 3);
    const offline = by('[data-server=watch]');
    assert.equal(await offline.locator('[data-action=linux-open]').count(), 0);
    assert(await offline.locator('[data-action=switch-node]').isDisabled());
    await by('#agent-connection summary').click();
    await action('stop-fleet').waitFor();
    listener.revision = 'updated';
    await action('stop-fleet').click();
    await by('#toast').filter({ hasText: 'Состояние изменилось' }).waitFor();
    assert.equal(await by('#modal[open]').count(), 0);
    assert.deepEqual(closed, []);
    await action('stop-fleet').click();
    await by('dialog').filter({ hasText: 'Приложения продолжат работать' }).waitFor();
    await page.route(
      base + 'panel/disable-fleet',
      (r) => {
        assert.equal(r.request().postDataJSON().revision, 'updated');
        listener = { ...listener, revision: 'third', invitations: 3 };
        return r.fulfill({ status: 400, json: { error: 'Подключения изменились' } });
      },
      { times: 1 },
    );
    await action('confirm').click();
    await by('#toast').filter({ hasText: 'Подключения изменились' }).waitFor();
    assert.deepEqual(closed, []);
    await action('stop-fleet').click();
    await by('dialog').filter({ hasText: 'приглашения · 3' }).waitFor();
    await action('confirm').click();
    await by('[data-fleet-label]').filter({ hasText: 'Приём выключен' }).waitFor();
    assert.deepEqual(closed, ['third']);
    await action('about').click();
    await by('dialog').filter({ hasText: 'Предрелиз' }).waitFor();
    assert.equal(await by('dialog [data-action=arivo-versions]').count(), 1);
    await close();
    await page.goto(origin + '/#jobs');
    await by('[data-action=job-open]').waitFor();
    await menu.selectOption('edge');
    await ready();
    assert.equal(new URL(page.url()).hash, '#jobs');
    assert.equal(await menu.inputValue(), 'edge');
    await menu.selectOption('local');
    await ready();
    await page.goto(origin + '/#deploy');
    const project = by('#deploy-form [name=project]');
    await project.fill('pending-work');
    await menu.selectOption('edge');
    await by('dialog').filter({ hasText: 'Несохранённые изменения' }).waitFor();
    await close();
    assert.equal(await project.inputValue(), 'pending-work');
    assert.equal(await menu.inputValue(), 'local');
    await menu.selectOption('edge');
    await action('confirm').click();
    await by('.hero').waitFor();
    assert.equal(await menu.inputValue(), 'edge');
    assert.equal(await by('#deploy-form').count(), 0);
    assert.equal(api.commands('deploy').length, 0);
    await menu.selectOption('watch');
    await by('[data-server=watch].is-current').waitFor();
    assert.equal(new URL(page.url()).hash, '#nodes');
    assert.deepEqual(errors, []);
    api.check();
    await hits();
    console.log(
      'ok  server changes retain safe sections, respect offline mode and never move drafts or stale approvals',
    );
  } finally {
    await page.close();
  }
};
