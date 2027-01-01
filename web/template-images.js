import { button, field, html, on, reference } from './components.js';
import { phrase, MessageError } from './language.js';
import { listText } from './format.js';

const tagPattern = String.raw`[a-zA-Z0-9_][a-zA-Z0-9_.\-]{0,127}`;
const tag = new RegExp('^' + tagPattern + '$');
const digest = /^sha256:[0-9a-f]{64}$/;
const valid = (value) => typeof value === 'string' && tag.test(value);
const imageId = (value) => typeof value === 'string' && digest.test(value);
const serviceName = (value) =>
  typeof value === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(value);
const group = (template) =>
  template === 'n8n'
    ? ['app', 'runner']
    : template === 'immich'
      ? ['app', 'immich-machine-learning']
      : ['app'];
const repository = (meta, name) => (name === 'app' ? meta.repository : meta.repositories?.[name]);

function matchesGroup(meta, names) {
  const repos = meta?.repositories;
  return (
    meta?.enabled === true &&
    Array.isArray(meta.services) &&
    meta.services.length === names.length &&
    (repos == null
      ? names.length === 1
      : Object.keys(repos).length === names.length && repos.app === meta.repository) &&
    names.every((name) => {
      const repo = repository(meta, name);
      return (
        meta.services.includes(name) &&
        typeof repo === 'string' &&
        /^[a-zA-Z0-9][a-zA-Z0-9._:/-]{0,239}$/.test(repo) &&
        repo.lastIndexOf(':') <= repo.lastIndexOf('/')
      );
    })
  );
}

export function imageTag(value) {
  if (!valid(value)) throw new MessageError(phrase('template_tag.invalid'));
  return value;
}

export function tagReason(meta) {
  if (!meta) return phrase('template_tag.legacy');
  switch (meta.reason) {
    case 'source':
      return phrase('template_tag.source');
    case 'pinned':
      return phrase('template_tag.pinned');
    case 'linked':
      return phrase('template_tag.pair');
    case 'database':
      return phrase('template_tag.database');
    case 'variant':
      return phrase('template_tag.variant');
    case 'migration':
      return phrase('template_tag.migration');
    default:
      return meta.enabled ? phrase('template_tag.no_latest') : phrase('template_tag.unsupported');
  }
}

export function tagField(meta, selected) {
  if (!meta?.enabled) return html`<small>${tagReason(meta)}</small>`;
  const suggestion = meta.catalog_tag;
  const value = selected ?? (meta.latest ? 'latest' : suggestion);
  return html`<div class="col tight tag-choice">
    ${field('image_tag', phrase('template_tag.label'), value, {
      required: true,
      maxLength: 128,
      pattern: tagPattern,
      hint: phrase('template_tag.invalid'),
    })}
    <small class="break">${meta.repository}</small>
    ${meta.services.length > 1 ? html`<small class="break">${phrase('template_tag.linked', { services: listText(meta.services) })}</small>` : ''}
    <div class="actions">
      ${button('choose-image-tag', phrase('template_tag.catalog', { tag: suggestion }), { id: suggestion })}
      ${meta.latest && suggestion !== 'latest' ? button('choose-image-tag', phrase('template_tag.latest'), { id: 'latest' }) : ''}
    </div>
    <small>${meta.latest ? phrase('template_tag.explicit') : tagReason(meta)}</small>
  </div>`;
}

on('choose-image-tag', (value, b) => {
  const input = b.form.elements.image_tag;
  input.value = imageTag(value);
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});

export function imagePins(pins, choice, meta) {
  if (!choice && !pins?.length) return '';
  if (
    !Array.isArray(pins) ||
    pins.length > 32 ||
    pins.some(
      (pin) =>
        !serviceName(pin?.service) ||
        typeof pin.reference !== 'string' ||
        !pin.reference ||
        !imageId(pin.config) ||
        !imageId(pin.manifest),
    ) ||
    new Set(pins.map((pin) => pin.service)).size !== pins.length ||
    (meta
      ? !Array.isArray(meta.services) ||
        !meta.services.includes('app') ||
        !matchesGroup(meta, [...new Set(meta.services)]) ||
        !meta.services.every((name) =>
          pins.some(
            (pin) =>
              pin.service === name && pin.reference === repository(meta, name) + ':' + choice,
          ),
        )
      : !pins.some(
          (pin) => pin.service === 'app' && (!choice || pin.reference.endsWith(':' + choice)),
        ))
  )
    throw new MessageError(phrase('template_tag.unverified'));
  return html`<section class="col tight tag-pins">
    <b>${phrase('template_tag.pin_title')}</b>
    ${pins.map(
      (pin) =>
        html`<div class="col tight">
          <strong class="break">${pin.service} · ${pin.reference}</strong>
          <div>${phrase('dependency.manifest')} ${reference(pin.manifest)}</div>
          <div>${phrase('template_tag.config')} ${reference(pin.config)}</div>
        </div>`,
    )}
  </section>`;
}

// Only the primary service of an eligible template can open an image review.
// The executor obtains the repository and all linked services from the recipe.
export function offerTag(row, offer) {
  if (
    row?.template_image_tags !== true ||
    row.kind !== 'image' ||
    row.name !== 'app' ||
    !row.project ||
    !row.node ||
    row.stale ||
    !offer ||
    offer.snoozed ||
    !imageId(row.version) ||
    typeof row.source !== 'string' ||
    row.source.includes('@')
  )
    return '';
  const split = row.source.lastIndexOf(':');
  if (split <= row.source.lastIndexOf('/')) return '';
  const current = row.source.slice(split + 1);
  if (!valid(current)) return '';
  if (offer.kind === 'direct') return imageId(offer.version) ? current : '';
  return ['tag', 'major'].includes(offer.kind) && valid(offer.version) ? offer.version : '';
}

const sameList = (before, after) =>
  before === after ||
  (Array.isArray(before) &&
    Array.isArray(after) &&
    before.length === after.length &&
    before.every((value, i) => value === after[i]));

export function checkedSelection(plan, choice, prior = {}) {
  const meta = plan?.template_images;
  const expected = prior.template || prior.r?.template || plan?.template;
  const previous = prior.meta || prior.r?.template_images;
  const names = group(expected);
  if (
    !valid(choice) ||
    !serviceName(expected) ||
    expected !== plan?.template ||
    !matchesGroup(meta, names) ||
    !valid(meta.selected_tag) ||
    (prior.id && prior.id !== plan.id) ||
    (prior.release && prior.release !== plan.release) ||
    (prior.installed && prior.installed !== plan.installed) ||
    (prior.r && prior.r.installed !== plan.installed) ||
    (previous &&
      (!matchesGroup(previous, names) ||
        previous.selected_tag !== meta.selected_tag ||
        names.some((name) => repository(previous, name) !== repository(meta, name)))) ||
    plan.proposed_tag !== choice ||
    (!plan.legacy && plan.installed !== plan.revision) ||
    !Array.isArray(plan.blocked) ||
    !Array.isArray(plan.services) ||
    !plan.services.length ||
    plan.services.length > 32 ||
    !Array.isArray(plan.added) ||
    !Array.isArray(plan.generated) ||
    plan.services.some(
      (row) =>
        !serviceName(row?.service) ||
        !Array.isArray(row.variables) ||
        !Array.isArray(row.was) ||
        !Array.isArray(row.needs),
    )
  )
    return false;
  const rows = new Map(plan.services.map((row) => [row.service, row]));
  if (rows.size !== plan.services.length || !names.every((name) => rows.has(name))) return false;
  // An unavailable companion can be shown as a blocker without a resolved digest.
  if (plan.blocked.length) return true;
  if (
    !['changed', 'selection_only', 'major', 'unknown_version', 'legacy'].every(
      (key) => typeof plan[key] === 'boolean',
    ) ||
    !Number.isSafeInteger(plan.expires) ||
    plan.expires <= 0 ||
    typeof plan.plan !== 'string' ||
    !/^[a-f0-9]{64}$/.test(plan.plan) ||
    typeof plan.revision !== 'string' ||
    !/^[a-f0-9]{64}$/.test(plan.revision) ||
    typeof plan.release !== 'string' ||
    !/^[a-f0-9]{32}$/.test(plan.release) ||
    (plan.legacy && plan.installed !== '') ||
    plan.added.length ||
    plan.generated.length ||
    plan.retired?.length ||
    plan.needs_backup ||
    !sameList(plan.volumes_before, plan.volumes_after)
  )
    return false;
  const current = rows.get('app').current_digest;
  if (
    (meta.app_digest && meta.app_digest !== current) ||
    (previous?.app_digest && previous.app_digest !== current)
  )
    return false;
  const installed = prior.r?.services?.filter((row) => row.from);
  if (
    installed &&
    (installed.length !== rows.size ||
      installed.some(
        (row) =>
          rows.get(row.service)?.from !== row.from ||
          rows.get(row.service).current_digest !== row.current_digest,
      ))
  )
    return false;
  let replacement = false;
  for (const [name, row] of rows) {
    if (
      !imageId(row.current_digest) ||
      !imageId(row.next_digest) ||
      typeof row.from !== 'string' ||
      !row.from ||
      row.configuration !== false ||
      row.variables.length ||
      !sameList(row.was, row.needs) ||
      !sameList(row.mounts_before, row.mounts_after) ||
      row.change !==
        (row.from !== row.to ? 'tag' : row.current_digest !== row.next_digest ? 'digest' : 'same')
    )
      return false;
    if (!names.includes(name)) {
      if (row.change !== 'same') return false;
      continue;
    }
    const repo = repository(meta, name);
    if (
      row.from !== repo + ':' + meta.selected_tag ||
      row.to !== repo + ':' + choice ||
      !imageId(row.manifest)
    )
      return false;
    if (row.current_digest !== row.next_digest) {
      if (row.major && !plan.major) return false;
      replacement = true;
    }
  }
  return plan.selection_only
    ? plan.changed && !replacement && !plan.major && !plan.unknown_version
    : plan.changed === replacement;
}

export function matchesImageOffer(row, offer, plan) {
  const app = plan.services?.find((svc) => svc.service === 'app');
  const choice = offerTag(row, offer);
  const service = row.image_offer_service || 'app';
  const direct = plan.services?.find((svc) => svc.service === service);
  return (
    !!choice &&
    plan.id === row.project &&
    app?.from === row.source &&
    app.current_digest === row.version &&
    plan.proposed_tag === choice &&
    (offer.kind !== 'direct' ||
      (plan.template_images?.services?.includes(service) &&
        [direct?.manifest, direct?.next_digest].includes(offer.version)))
  );
}
