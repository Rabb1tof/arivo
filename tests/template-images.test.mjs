import assert from 'node:assert/strict';
import test from 'node:test';
import {
  checkedSelection,
  imagePins,
  imageTag,
  matchesImageOffer,
  offerTag,
  tagField,
} from '../web/template-images.js';

const id = (digit) => 'sha256:' + digit.repeat(64);
const meta = {
  enabled: true,
  latest: true,
  selected_tag: '1.2.3',
  catalog_tag: 'v0.14.3',
  repository: 'registry.test:5443/team/app',
  services: ['app'],
};
const row = {
  kind: 'image',
  name: 'app',
  node: 'edge',
  project: 'demo:prod',
  version: id('1'),
  source: meta.repository + ':1.2.3',
  template_image_tags: true,
  stale: false,
};
const offer = { kind: 'tag', version: '1.2.4', snoozed: false };
const pin = {
  service: 'app',
  reference: meta.repository + ':1.2.4',
  manifest: id('2'),
  config: id('3'),
};
const app = {
  service: 'app',
  change: 'tag',
  configuration: false,
  variables: [],
  was: [],
  needs: [],
  from: row.source,
  to: pin.reference,
  current_digest: row.version,
  next_digest: pin.config,
  manifest: pin.manifest,
};
const plan = {
  id: row.project,
  template: 'it-tools',
  template_images: meta,
  proposed_tag: '1.2.4',
  installed: 'a'.repeat(64),
  revision: 'a'.repeat(64),
  release: 'b'.repeat(32),
  plan: 'c'.repeat(64),
  expires: 2000000000,
  changed: true,
  legacy: false,
  selection_only: false,
  major: false,
  unknown_version: false,
  generated: [],
  added: [],
  blocked: [],
  services: [app],
};

test('the setup field preserves literal tags and only defaults to latest when eligible', () => {
  assert.match(tagField(meta).content, /value="latest"/);
  assert.match(tagField(meta).content, /data-id="v0.14.3"/);
  assert.match(tagField(meta, '1.2.3').content, /value="1.2.3"/);
  const variant = tagField({
    ...meta,
    latest: false,
    catalog_tag: '17.12-alpine',
    reason: 'database',
  }).content;
  assert.match(variant, /value="17.12-alpine"/);
  assert.doesNotMatch(variant, /data-id="latest"/);
  for (const disabled of [undefined, { ...meta, enabled: false, reason: 'pinned' }])
    assert.doesNotMatch(tagField(disabled).content, /name="image_tag"/);
  for (const s of ['latest', 'v0.14.3', '1.2.3', '17.12-alpine', '_beta.1', 'a'.repeat(128)])
    assert.equal(imageTag(s), s);
  for (const s of [
    '',
    undefined,
    null,
    'a'.repeat(129),
    'owner/image:1.2.3',
    '1.0 ',
    '\n1',
    '-1',
    '.1',
    '@sha256:a',
    'é',
  ])
    assert.throws(() => imageTag(s));
});

const pair = {
  ...meta,
  services: ['app', 'runner'],
  repositories: { app: meta.repository, runner: 'registry.test:5443/team/runner' },
};

test('a preview must include each coupled service and the proposed primary image', () => {
  const runner = { ...pin, service: 'runner', reference: 'registry.test:5443/team/runner:1.2.4' };
  const rendered = imagePins([pin, runner], '1.2.4', pair).content;
  for (const item of [pin.reference, pin.config, pin.manifest, runner.reference])
    assert.ok(rendered.includes(item));
  for (const pins of [
    undefined,
    [],
    [pin],
    [runner],
    [pin, pin],
    [pin, { ...runner, config: '' }],
    [pin, { ...runner, reference: 'runner:1.2.5' }],
    [pin, { ...runner, reference: 'other:1.2.4' }],
    [{ ...pin, reference: 'other:1.2.4' }, runner],
  ])
    assert.throws(() => imagePins(pins, '1.2.4', pair));
  assert.equal(checkedSelection(plan, '1.2.4'), true);
  for (const mismatch of [
    { template_images: pair },
    { proposed_tag: '1.2.5' },
    { revision: 'other' },
    { services: [{ ...app, manifest: '' }] },
    { services: [{ ...app, to: 'other:1.2.4' }] },
    { services: [app, app] },
    { services: [{ ...app, change: 'same' }] },
    { services: [{ ...app, needs: ['extra'] }] },
    { services: [{ ...app, variables: null }] },
    { services: [] },
    { selection_only: true },
    { changed: false },
    { unknown_version: undefined },
    { major: null },
    { blocked: undefined },
    { plan: '' },
  ])
    assert.equal(checkedSelection({ ...plan, ...mismatch }, '1.2.4'), false);
});

test('tag reviews bind linked repositories, prior choices and unchanged supporting services', () => {
  const runner = {
    ...app,
    service: 'runner',
    from: pair.repositories.runner + ':1.2.3',
    to: pair.repositories.runner + ':1.2.4',
  };
  const db = {
    ...app,
    service: 'db',
    change: 'same',
    from: 'postgres:17.12-alpine',
    to: 'postgres:17.12-alpine',
    current_digest: id('5'),
    next_digest: id('5'),
    manifest: '',
  };
  const linked = { ...plan, template: 'n8n', template_images: pair, services: [app, runner, db] };
  const prior = { template: 'n8n', meta: pair, r: linked };
  const check = (delta) => checkedSelection({ ...linked, ...delta }, '1.2.4', prior);
  assert(check({}));
  for (const delta of [
    { template: 'other' },
    { template_images: meta, services: [app, db] },
    { template_images: { ...pair, services: ['app', 'app'] } },
    { template_images: { ...pair, selected_tag: '1.2.2' } },
    { template_images: { ...pair, app_digest: id('9') } },
    {
      template_images: { ...pair, repositories: { ...pair.repositories, runner: 'other' } },
      services: [app, { ...runner, from: 'other:1.2.3', to: 'other:1.2.4' }, db],
    },
    { services: [app, runner] },
    { services: [app, runner, runner] },
    { services: [app, { ...runner, to: 'other:1.2.4' }, db] },
    { services: [app, runner, { ...db, to: 'postgres:18' }] },
    { services: [app, runner, { ...db, next_digest: id('6') }] },
    { services: [app, runner, { ...db, configuration: true }] },
    { services: [app, runner, { ...db, current_digest: id('6'), next_digest: id('6') }] },
  ])
    assert.equal(check(delta), false);
  assert(!checkedSelection({ ...linked, template_images: meta, services: [app] }, '1.2.4'));
  const same = {
    ...plan,
    selection_only: true,
    services: [{ ...app, next_digest: app.current_digest }],
  };
  assert(checkedSelection(same, '1.2.4'));
  for (const delta of [{ major: true }, { unknown_version: true }, { changed: false }])
    assert(!checkedSelection({ ...same, ...delta }, '1.2.4'));
  assert(check({ blocked: ['unavailable'], services: [app, { ...runner, manifest: null }, db] }));
});

test('maintenance selects only a current primary offer for the original instance and repository', () => {
  assert.equal(offerTag(row, offer), '1.2.4');
  assert.equal(offerTag(row, { ...offer, kind: 'major', version: '2.0.0' }), '2.0.0');
  for (const bad of [
    { stale: true },
    { template_image_tags: false },
    { kind: 'template' },
    { name: 'db' },
    { source: 'registry.test:5443/app' },
    { source: row.source + '@' + id('1') },
    { project: '' },
    { node: '' },
  ])
    assert.equal(offerTag({ ...row, ...bad }, offer), '');
  assert.equal(offerTag(row, { ...offer, snoozed: true }), '');
  assert.equal(offerTag(row, { ...offer, version: 'other:1.2.5' }), '');
  assert.equal(matchesImageOffer(row, offer, plan), true);
  for (const bad of [{ source: 'different:1.2.3' }, { version: id('2') }, { project: 'demo:test' }])
    assert.equal(matchesImageOffer({ ...row, ...bad }, offer, plan), false);
});

test('a linked digest offer keeps the saved tag and matches the exact companion digest', () => {
  const linked = { ...row, image_offer_service: 'runner' };
  const direct = { kind: 'direct', version: id('4') };
  const proposed = {
    ...plan,
    proposed_tag: '1.2.3',
    template_images: { ...meta, services: ['app', 'runner'] },
    services: [app, { service: 'runner', manifest: id('4') }],
  };
  assert.equal(offerTag(linked, direct), '1.2.3');
  assert.equal(matchesImageOffer(linked, direct, proposed), true);
  assert.equal(matchesImageOffer(row, direct, proposed), false);
  assert.equal(matchesImageOffer(linked, direct, { ...proposed, template_images: meta }), false);
  assert.equal(matchesImageOffer(linked, { ...direct, version: id('5') }, proposed), false);
});
