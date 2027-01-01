import { phrase, joinText } from './language.js';
import { listText } from './format.js';
// The executor is authoritative. These hints describe one selected server
// without turning unseen projects, users or credential names into UI text.
import { nodeName } from './targets.js';

export const labels = {
  'app-deploy': phrase('grant.deploy'),
  'app-logs': phrase('grant.app_logs'),
  'app-backups': phrase('grant.app_backups'),
  monitoring: phrase('grant.monitoring'),
  apps: phrase('grant.apps'),
  'compose-link': phrase('grant.compose_link'),
  connections: phrase('grant.connections'),
  'git-write': phrase('grant.git_write'),
  backups: phrase('grant.backups'),
  migration: phrase('grant.migration'),
  logs: phrase('grant.logs'),
  requests: phrase('grant.requests'),
  packages: phrase('grant.packages'),
  'dpkg-recovery': phrase('grant.dpkg'),
  services: phrase('grant.services'),
  network: phrase('grant.network'),
  'route-targets': phrase('grant.route_targets'),
  firewall: 'UFW',
  ssh: phrase('grant.ssh'),
  'ssh-admin': phrase('grant.ssh_admin'),
  'ssh-password': phrase('grant.ssh_password'),
  'ssh-mfa': phrase('grant.ssh_mfa'),
  'ssh-protection': phrase('grant.ssh_protection'),
  'ssh-terminal': phrase('grant.ssh_terminal'),
  'linux-users': phrase('navigation.linux_users'),
  clients: phrase('grant.clients'),
  mount: phrase('grant.mount'),
  cleanup: phrase('grant.cleanup'),
  'host-cleanup': phrase('grant.host_cleanup'),
  reboot: phrase('grant.reboot'),
  updates: phrase('grant.updates'),
  rollback: phrase('grant.rollback'),
  'auto-deploy': phrase('grant.auto_deploy'),
  'auto-cleanup': phrase('grant.auto_cleanup'),
  'auto-restart': phrase('grant.auto_restart'),
  'unlimited-writes': phrase('grant.unlimited_writes'),
};

const broader = {
  'app-deploy': 'apps',
  'app-logs': 'logs',
  'app-backups': 'backups',
  monitoring: 'services',
};
const also = {
  'route-targets': 'network',
  'git-write': 'connections',
  'dpkg-recovery': 'packages',
  'ssh-password': 'linux-users',
  'ssh-mfa': 'ssh-admin',
  'auto-deploy': 'app-deploy',
  'auto-cleanup': 'cleanup',
  'auto-restart': 'services',
};
export function hasGrant(node, key) {
  const limits = node?.snapshot?.privileges;
  if (limits?.error) return false;
  // Older agents do not publish a capability list. Keep their existing
  // checks, never offer them a newer settings command based on absent data.
  if (!Array.isArray(limits?.enabled)) return true;
  return limits.enabled.includes(key) || (!!broader[key] && limits.enabled.includes(broader[key]));
}
function minimum(key) {
  if (key === 'route-targets') return 20;
  if (Object.hasOwn(broader, key) || key === 'compose-link') return 19;
  if (key.startsWith('ssh-') || key === 'host-cleanup' || key === 'dpkg-recovery') return 18;
  return 17;
}

export function restriction(
  node,
  key,
  {
    member = false,
    denied = false,
    control = true,
    busy = '',
    missing = '',
    unsupported = '',
    unavailable = false,
  } = {},
) {
  const label = labels[key];
  const reason = (kind, title, step, command = '') => ({
    kind,
    server: nodeName(node),
    key,
    title,
    step,
    command,
  });
  if (denied) return reason('member', phrase('access.denied'), phrase('access.ask_role'));
  if (!node || node.online === false || unavailable)
    return reason('offline', phrase('access.offline'), phrase('access.reconnect'));
  if (control && node.control === false)
    return reason('observer', phrase('access.observer'), phrase('access.observer_help'));
  if (unsupported) return reason('version', phrase('access.unsupported'), unsupported);
  // A standalone panel can record its own requests without a host executor.
  if (node.broker === false && !(key === 'requests' && node.local))
    return reason('executor', phrase('access.executor'), phrase('access.executor_help'));
  if (busy) return reason('busy', phrase('access.busy'), busy);
  if (missing) return reason('component', phrase('access.component'), missing);
  if (node.snapshot?.privileges?.readFailed)
    return reason('unavailable', phrase('access.unconfirmed'), phrase('access.retry'));
  if (node.snapshot?.privileges?.error)
    return reason(
      'error',
      phrase('access.read_error'),
      phrase('access.check_file'),
      member ? '' : 'sudo arivo settings --show',
    );
  if (!Object.hasOwn(labels, key)) return null;
  const needs = [key, also[key]].filter((k) => k && !hasGrant(node, k));
  if (!needs.length) return null;
  if (member) return reason('member', phrase('access.local_denial'), phrase('access.ask_owner'));
  const version = /^v?0\.(\d+)\.(\d+)/.exec(node.version || '');
  const required = Math.max(...needs.map(minimum));
  const patch = key === 'dpkg-recovery' ? 1 : 0;
  if (
    !node.local &&
    version &&
    (Number(version[1]) < required ||
      (Number(version[1]) === required && Number(version[2]) < patch))
  )
    return reason(
      'version',
      phrase('access.agent_update'),
      phrase('access.requires_version', {
        label,
        version: '0.' + required + (patch ? '.' + patch : ''),
      }),
    );
  return reason(
    'policy',
    phrase('access.denied_actions', { features: listText(needs.map((k) => labels[k])) }),
    key === 'backups' && hasGrant(node, 'app-backups')
      ? phrase('access.backup_help')
      : key === 'services'
        ? phrase('access.service_help')
        : key === 'logs'
          ? phrase('access.logs_help')
          : key === 'apps'
            ? phrase('access.delete_help')
            : phrase('access.enable_help'),
    'sudo arivo settings --enable ' + needs.join(','),
  );
}

export function explanation(issue) {
  return issue
    ? joinText(
        issue.server,
        ' · ',
        issue.title,
        '. ',
        issue.step,
        issue.command ? ' ' + issue.command : '',
      )
    : '';
}
