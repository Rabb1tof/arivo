import {
  html,
  button,
  facts,
  confirmAction,
  stamp,
  toast,
  dialog,
  form,
  select,
  field,
  onForm,
  paint,
  $,
} from './components.js';
import { phrase, MessageError, joinText, separateText } from './language.js';
import { listText, number } from './format.js';
import { panel, state } from './client.js';
import { nodeName } from './targets.js';

export const roles = {
  viewer: phrase('account.viewer'),
  operator: phrase('account.operator'),
  groups: phrase('account.groups'),
  owner: phrase('auth.owner'),
};
export const zones = {
  clients: phrase('grant.clients'),
  requests: phrase('team.requests'),
  dependencies: phrase('team.dependencies'),
  'git-write': phrase('team.git_write'),
  diagnostics: phrase('team.diagnostics'),
  availability: phrase('team.availability'),
  advisories: phrase('advisory.heading'),
  addresses: phrase('team.addresses'),
  servers: phrase('navigation.servers'),
  infrastructure: phrase('navigation.infrastructure'),
  ssh: phrase('audit.grant'),
  'linux-accounts': phrase('navigation.linux'),
  applications: phrase('care.apps'),
  personal: phrase('team.personal'),
  migration: phrase('team.migration'),
  services: phrase('navigation.services'),
  systemd: phrase('team.systemd'),
  disks: phrase('team.disks'),
  mounts: phrase('team.mounts'),
  network: phrase('navigation.network'),
  panel: phrase('common.panel'),
  updates: phrase('navigation.updates'),
  components: phrase('team.packages'),
  'app-updates': phrase('team.updates'),
  'package-install': phrase('team.install_packages'),
  'os-updates': phrase('team.update_packages'),
  reboot: phrase('team.reboot'),
  logs: phrase('disk.logs'),
  access: phrase('team.access'),
  integrations: phrase('navigation.integrations'),
  backup: phrase('navigation.backups'),
  automation: phrase('navigation.jobs'),
  profiles: phrase('team.profiles'),
  triggers: phrase('team.triggers'),
  maintenance: phrase('team.plans'),
  backups: phrase('navigation.backups'),
  'backup-storage': phrase('team.storage'),
};
export const rights = {
  read: phrase('chart.read'),
  change: phrase('team.change'),
  install: phrase('team.install'),
  delete: phrase('team.delete'),
};
export const modes = {
  deny: phrase('sshd.forbidden'),
  ask: phrase('team.ask'),
  allow: phrase('team.allow'),
};
export const title = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });

const target = (t) => separateText([title(t.node), t.project, t.instance].filter(Boolean), ' / ');
const permission = (p) =>
  html`<div class="grant-review">
    <span>${listText(p.targets.map(target))}</span>
    <span>${separateText(p.zones.map((z) => zones[z] || z))}</span>
    <span
      >${listText(p.rights.map((r) => rights[r] || r))}${p.rights.some((r) => r !== 'read') ? joinText(' · ', modes[p.mode] || p.mode) : ''}</span
    >
    ${p.templates?.length ? html`<small>${phrase('team.templates', { names: listText(p.templates) })}</small>` : ''}
    ${p.zones.includes('package-install') ? html`<small>${phrase('team.package_list', { names: p.packages?.length ? listText(p.packages) : phrase('team.no_packages') })}</small>` : ''}
    ${p.rules.map((r) => html`<small>${r.operation} · ${target({ node: r.node, project: r.resource })} · ${modes[r.mode]}</small>`)}
  </div>`;
export function effective(row, groups, open = false) {
  if (row.role === 'owner') return html`<small>${phrase('team.owner')}</small>`;
  const inherited = groups.filter((g) => row.groups.includes(g.id));
  const direct = row.role !== 'groups';
  if (!direct && !inherited.length) return html`<small>${phrase('team.empty')}</small>`;
  return html`<details class="team-sources" ${open ? 'open' : ''}>
    <summary>
      ${inherited.length ? phrase('team.effective_groups', { count: inherited.length }) : phrase('team.effective')}
    </summary>
    ${!open && row.id ? button('team-check', phrase('clients.review_action'), { id: row.id }) : ''}
    ${direct ? html`<b>${phrase('team.direct', { role: roles[row.role] || row.role })}</b>${permission(row.policy)}` : ''}
    ${inherited.map((g) => html`<b>${phrase('team.group', { name: g.name })} · ${roles[g.role]}</b>${permission(g.policy)}`)}
    <small>${phrase('team.rule')}</small>
  </details>`;
}
export function groupRows(groups, members) {
  return html`<h3>${phrase('team.groups', { count: groups.length })}</h3>
    <small>${phrase('team.groups_hint')}</small>
    ${groups.map((g, i) => {
      const people = members.filter((m) => m.groups.includes(g.id));
      return html`<article class="grant-row team-group">
        <b>${g.name}</b>
        <small
          >${roles[g.role]} ·
          ${people.length ? phrase('team.people', { names: listText(people.map((m) => m.name)) }) : phrase('team.no_members')}</small
        >
        <details>
          <summary>${phrase('team.group_rights')}</summary>
          ${permission(g.policy)}
        </details>
        <div class="actions">
          ${button('group-change', phrase('action.edit'), { id: i, title: phrase('team.edit_group', { name: g.name }) })}
          ${button('group-delete', phrase('linux.delete_group'), { id: i, title: phrase('team.delete_group', { name: g.name }), kind: 'danger' })}
        </div>
      </article>`;
    })}`;
}

export async function reviewTeam(ctx, body, anchor, reload) {
  const source = (body.action.startsWith('group-') ? ctx.groups : ctx.list).find(
    (v) => v.id === body.id,
  );
  body = { ...body, version: source?.version };
  const review = await panel('team', { ...body, preview: true });
  if (!anchor.isConnected || !anchor.closest('dialog[open]')) return;
  const grouped = body.action.startsWith('group-');
  const remove = body.action === 'group-delete' || body.action === 'revoke';
  const name = grouped ? review.group.name : review.member.name;
  const ids = (g) => g.id !== review.group?.id;
  const groups = grouped
    ? [...ctx.groups.filter(ids), ...(remove ? [] : [review.group])]
    : ctx.groups;
  const active = state.owner,
    session = state.member;
  const warning =
    body.action === 'revoke'
      ? phrase('team.revoke')
      : body.action === 'group-delete'
        ? phrase('team.delete_group_effect')
        : phrase('team.review');
  confirmAction(
    remove
      ? grouped
        ? phrase('team.remove_group')
        : phrase('team.remove_member')
      : phrase('unit.review'),
    html`<div class="col" data-team-impact>
      <b class="break">${name}</b>
      <span>${warning}</span>
      ${facts([
        [phrase('team.affected'), number(review.impact.length, 0)],
        [phrase('team.sessions'), number(review.sessions, 0)],
        [phrase('team.requests_cancelled'), number(review.requests, 0)],
      ])}
      ${grouped ? html`<b>${phrase(remove ? 'team.removing' : 'team.new_rights', { role: roles[review.group.role] || review.group.role })}</b>${permission(review.group.policy)}` : ''}
      ${review.impact.map((item) => {
        const old = ctx.list.find((v) => v.id === item.id);
        const renamed = old && old.name !== item.name;
        const assigned = groups.filter((g) => item.groups.includes(g.id)).map((g) => g.name);
        return html`<article class="grant-row">
          <b>${renamed ? old.name + ' → ' : ''}${item.name}</b>
          ${
            item.removed
              ? phrase('team.lose_panel')
              : grouped
                ? html`<small
                    >${phrase('team.remaining', { roles: item.role === 'groups' ? (assigned.length ? listText(assigned) : phrase('team.no_servers')) : listText([roles[item.role] || item.role, ...assigned]) })}</small
                  >`
                : effective(review.member, groups, true)
          }
          ${item.pending ? html`<small>${phrase('team.old_code')}${item.removed ? '' : joinText(' ', phrase('team.new_code'))}</small>` : ''}
          ${item.sessions.map((s) => html`<small>${phrase('team.ending', { origin: s.origin, time: stamp(s.expires) })}</small>`)}
          ${item.requests ? html`<small>${phrase('team.pending_count', { count: item.requests })}</small>` : ''}
        </article>`;
      })}
    </div>`,
    remove
      ? grouped
        ? phrase('linux.delete_group')
        : phrase('team.delete_member')
      : phrase('action.save'),
    async () => {
      if (active !== state.owner || session !== state.member)
        throw new MessageError(phrase('team.session'));
      await panel('team', { ...body, confirm: true, plan: review.plan });
      toast(
        remove
          ? grouped
            ? phrase('team.deleted_group')
            : phrase('team.removed')
          : phrase('team.saved'),
      );
      await reload('team');
    },
    remove ? 'danger' : 'primary',
  );
}

const checks = [
  ['overview', phrase('packages.server')],
  ['projects', phrase('team.list'), true],
  ['verify-instance', phrase('team.verify'), true],
  ['lifecycle', phrase('team.restart'), true],
  ['deploy', phrase('team.image'), true],
  ['remove-instance', phrase('team.remove'), true],
  ['ssh-users', phrase('team.ssh')],
  ['ssh-apply', phrase('team.grant')],
  ['linux-accounts', phrase('team.list_groups')],
  ['linux-account-apply', phrase('team.edit_linux')],
  ['linux-account-delete', phrase('team.remove_linux')],
];
export function checkAccess(member) {
  const first = member.policy.targets[0];
  dialog(
    phrase('clients.review_action'),
    form(
      'team-check',
      html`
        <b>${member.name}</b>
        <small
          >${member.pending ? joinText(phrase('team.after'), ' ') : ''}${phrase('team.dry_run')}</small
        >
        ${select(
          'node',
          phrase('common.server'),
          state.nodes.map((n) => [n.id, nodeName(n)]),
          first?.node || state.node,
        )}
        ${select('operation', phrase('common.action'), checks, 'overview')}
        <div data-check-project class="grid2" hidden>
          ${field('project', phrase('navigation.project'), first?.project || '', { placeholder: 'blog' })}
          ${field('instance', phrase('common.instance'), first?.instance || 'prod')}
        </div>
        <div data-check-result role="status" aria-live="polite"></div>
      `,
      phrase('team.check'),
      member.id,
    ),
  );
  const f = $('[data-form=team-check]');
  f.oninput = () => {
    f.querySelector('[data-check-result]').replaceChildren();
    const app = !!checks.find(([id]) => id === f.elements.operation.value)?.[2];
    f.querySelector('[data-check-project]').hidden = !app;
    f.elements.project.required = f.elements.instance.required = app;
  };
  f.elements.node.focus();
}

onForm('team-check', async (d, f) => {
  const input = JSON.stringify([...new FormData(f)]);
  const result = await panel('team', { action: 'check', id: f.dataset.id, ...d });
  if (!f.isConnected || input !== JSON.stringify([...new FormData(f)])) return;
  const caption = {
    allow: phrase('access.granted'),
    deny: phrase('team.denied'),
    ask: phrase('team.approval'),
  };
  paint(
    f.querySelector('[data-check-result]'),
    html`<div class="grant-review">
      <b>${caption[result.mode]}</b>
      ${result.sources.map((r) => html`<span>${r.group ? phrase('team.group', { name: r.group }) : phrase('team.individual')} · ${caption[r.mode]}</span>`)}
      ${result.observer ? phrase('team.observing') : !result.sources.length ? phrase('team.no_rule') : ''}
      ${!result.online ? html`<small>${phrase('team.offline')}</small>` : ''}
    </div>`,
  );
});
