import assert from 'node:assert/strict';
import test from 'node:test';
import { state } from '../web/client.js';
import { canCare, canRule, canProfile, workflowAreas } from '../web/workflow-access.js';

const policy = (operations, extra = {}) => ({
  mode: 'allow',
  operations,
  targets: [{ node: 'local' }],
  rules: [],
  templates: [],
  packages: [],
  ...extra,
});
function grant(personal, ...groups) {
  state.member = 'visitor';
  state.node = 'local';
  state.nodes = [{ id: 'local', control: true }];
  state.access = {
    role: 'operator',
    policy: personal,
    groups: groups.map((policy, id) => ({ id: String(id), policy })),
    workflows: [
      { source: null, all: true },
      ...groups.map((_, id) => ({ source: String(id), all: true })),
    ],
  };
}

test('operator cannot combine independent grants for a live restart or use an observer', () => {
  const rule = { signal: 'service', action: 'restart', dry_run: false };
  const source = policy(['panel.trigger-save', 'node.services']);
  grant(source, policy(['node.service-restart']));
  assert(!canRule('save', rule));
  assert(canRule('save', { ...rule, dry_run: true }));
  source.operations.push('node.service-restart');
  assert(canRule('save', rule));
  state.nodes[0].control = false;
  assert(!canRule('save', rule));
});

test('one grant must cover every selected profile change as well as approved packages', () => {
  const settings = { minutes: 1, packages: ['tree'] };
  const read = [
    'panel.profile-review',
    'panel.profile-apply',
    'node.storage',
    'node.package-install-plan',
  ];
  const first = policy([...read, 'node.save-storage'], { packages: ['tree'] });
  const second = policy([...read, 'node.package-install'], { packages: ['tree'] });
  grant(first, second);
  assert(canProfile('review', settings));
  assert(canProfile('apply', settings, 'local', ['metrics']));
  assert(canProfile('apply', settings, 'local', ['package:tree']));
  assert(!canProfile('apply', settings, 'local', ['metrics', 'package:tree']));
  assert(!canProfile('review', { packages: ['smartmontools'] }));
  second.packages = [];
  assert(!canProfile('apply', settings, 'local', ['package:tree']));
});

test('maintenance requires fleet authority and respects per-instance exclusions', () => {
  const operations = [
    'panel.care-plan',
    'panel.care-start',
    'node.overview',
    'node.projects',
    'node.backup-status',
    'node.backup-create',
    'node.backup-verify',
  ];
  const p = policy(operations, {
    rules: [{ node: 'local', operation: 'node.projects', mode: 'deny', resource: 'shop:prod' }],
  });
  grant(p);
  const plan = (id) => [{ node: 'local', backups: [id] }];
  assert(canCare('start', plan('shop:dev')));
  assert(!canCare('plan', plan('shop:prod')));
  state.access.workflows[0].all = false;
  assert(!canCare('plan', plan('shop:dev')));
  p.operations.push('panel.care-options');
  assert(canCare('options', [{ node: 'local' }]));
});

test('workflow entry stays hidden for project-only assignments and unrelated roles', () => {
  grant(policy(['node.overview']));
  assert.deepEqual(workflowAreas(), []);
  grant(policy(['panel.trigger-list'], { targets: [{ node: 'local', project: 'shop' }] }));
  assert.deepEqual(workflowAreas(), []);
  grant(policy(['panel.trigger-list']));
  assert.deepEqual(
    workflowAreas().map(([name]) => name),
    ['rules'],
  );
});
