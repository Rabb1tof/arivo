// Public-key collection never grants access. Issuance remains a separate,
// reviewed operation of the selected Linux account on the selected server.
import {
  $,
  html,
  paint,
  form,
  field,
  on,
  onForm,
  button,
  primary,
  dialog,
  close,
  toast,
  stamp,
  confirmAction,
  empty,
} from './components.js';
import {
  eventCaption,
  phrase,
  MessageError,
  errorText,
  setText,
  joinText,
  currentLocale,
} from './language.js';
import { languagePicker } from './language-picker.js';
import { state, panel, signedIn, responseError } from './client.js';
import { nodeName } from './targets.js';
import { openSection } from './server-nav.js';
import { generateKeyPair, downloadKey } from './ssh-keygen.js';

const secure = () => isSecureContext && location.protocol === 'https:';
const owner = () => !state.member || state.access?.role === 'owner';
const selected = () => state.nodes.find((n) => n.id === state.node);
const records = new WeakMap();
let invitationToReview;
globalThis.addEventListener?.('session-ended', () => {
  invitationToReview = undefined;
});
const request = (action, data = {}, signal) => panel('ssh-identities', { action, ...data }, signal);
const guard = () => ({ node: state.node, account: state.member, login: state.owner });
const current = (ctx) =>
  signedIn() &&
  ctx.node === state.node &&
  ctx.account === state.member &&
  ctx.login === state.owner;
const available = (anchor, ctx) =>
  anchor?.isConnected && anchor.closest('dialog[open]') && current(ctx);

export async function identityOptions(node, user, signal, previous) {
  if (!secure() || !owner() || !user) return [];
  const ctx = guard();
  const review = invitationToReview;
  invitationToReview = undefined;
  const data = await request('options', { node, user, previous }, signal);
  if (!current(ctx) || state.node !== node) return [];
  const keys = [...data.keys].sort((a, b) => Number(!!b.invited) - Number(!!a.invited));
  if (!previous && review && current(review) && review.user === user) {
    const index = keys.findIndex(
      (key) => key.invited && key.id === review.id && key.fingerprint === review.fingerprint,
    );
    if (index < 0) throw new MessageError(phrase('identity.obsolete'));
    keys.unshift(...keys.splice(index, 1));
  }
  return keys;
}

export function inviteButton(user = '') {
  return secure() && owner() && user
    ? button('ssh-invite', phrase('identity.invite'), { id: user, symbol: 'external' })
    : '';
}

export function profileButton() {
  if (!state.serverTools) return '';
  return secure()
    ? button('ssh-profile', phrase('account.ssh_keys'), { symbol: 'terminal' })
    : html`<small>${phrase('account.keys_require_https')}</small>`;
}

const keyForm = (offer = false) =>
  form(
    'ssh-public-key',
    html`
      ${offer ? '' : field('name', phrase('identity.name'), '', { required: true, maxLength: 64, placeholder: phrase('identity.laptop') })}
      <label class="field"
        >${phrase('identity.public')}<textarea
          data-public-key
          spellcheck="false"
          autocomplete="off"
          rows="3"
          maxlength="16384"
          placeholder="ssh-ed25519 …"
        ></textarea>
      </label>
      <div class="actions">
        <label class="btn ssh-pub-file"
          >${phrase('identity.file')}<input type="file" accept=".pub" data-pub-file
        /></label>
        ${button('ssh-profile-generate', phrase('identity.generate'), { symbol: 'plus' })}
      </div>
      <small>${phrase('identity.download_warning')}</small>
      <div class="grant-review break" role="status" data-key-fingerprint>
        ${phrase('identity.hint')}
      </div>
      ${offer ? '' : button('ssh-profile', phrase('identity.back'))}
    `,
    offer ? phrase('identity.submit') : phrase('identity.save'),
  );

async function inspectKey(f) {
  const ctx = records.get(f);
  const input = f.querySelector('[data-public-key]');
  const note = f.querySelector('[data-key-fingerprint]');
  const save = f.querySelector('[type=submit]');
  save.disabled = true;
  const sequence = ++ctx.sequence;
  ctx.checked = null;
  try {
    const line = input.value.trim();
    if (/PRIVATE KEY/i.test(line)) {
      input.value = '';
      throw new MessageError(phrase('identity.cleared'));
    }
    const [algorithm, encoded] = line.split(/[ \t]+/);
    if (
      !/^(?:ssh-(?:ed25519|rsa)|ecdsa-sha2-nistp(?:256|384|521)|sk-(?:ssh-ed25519|ecdsa-sha2-nistp256)@openssh\.com)$/.test(
        algorithm,
      ) ||
      !encoded ||
      line.length > 16384 ||
      /[\r\n\0]/.test(line)
    )
      throw new MessageError(phrase('identity.single'));
    const blob = Uint8Array.from(atob(encoded), (v) => v.charCodeAt(0));
    if (
      blob.length < algorithm.length + 8 ||
      new DataView(blob.buffer).getUint32(0) !== algorithm.length ||
      new TextDecoder().decode(blob.subarray(4, 4 + algorithm.length)) !== algorithm
    )
      throw new MessageError(phrase('identity.invalid'));
    const hash = await crypto.subtle.digest('SHA-256', blob);
    if (!f.isConnected || sequence !== ctx.sequence) return;
    const fingerprint =
      'SHA256:' + btoa(String.fromCharCode(...new Uint8Array(hash))).replace(/=+$/, '');
    ctx.checked = { key: algorithm + ' ' + encoded, fingerprint, raw: input.value };
    paint(
      note,
      html`<small>${phrase('identity.algorithm', { algorithm })}</small
        ><code class="break">${fingerprint}</code>`,
    );
    save.disabled = false;
  } catch (e) {
    if (ctx.sequence === sequence)
      setText(
        note,
        e.name === 'InvalidCharacterError' ? phrase('identity.check_file') : errorText(e),
      );
  }
}
function connectForm(ctx) {
  const f = $('[data-form=ssh-public-key]');
  records.set(f, { ...ctx, sequence: 0 });
  f.querySelector('[type=submit]').disabled = true;
  const input = f.querySelector('[data-public-key]');
  input.oninput = () => inspectKey(f);
  const upload = f.querySelector('[data-pub-file]');
  upload.onchange = async () => {
    const file = upload.files[0];
    if (!file) return;
    const sequence = ++records.get(f).sequence;
    f.querySelector('[type=submit]').disabled = true;
    records.get(f).checked = null;
    const note = f.querySelector('[data-key-fingerprint]');
    try {
      if (!file.name.toLowerCase().endsWith('.pub') || file.size > 16384) throw Error();
      const value = await file.text();
      if (!f.isConnected || sequence !== records.get(f).sequence) return;
      input.value = value;
      await inspectKey(f);
    } catch {
      if (sequence === records.get(f).sequence) setText(note, phrase('identity.size'));
    }
    upload.value = '';
  };
}

on('ssh-profile-generate', async (_, b) => {
  const f = b.form;
  if (f.dataset.pending) return;
  const ctx = records.get(f);
  const sequence = ++ctx.sequence;
  const input = f.querySelector('[data-public-key]');
  const note = f.querySelector('[data-key-fingerprint]');
  ctx.checked = null;
  f.querySelector('[type=submit]').disabled = true;
  setText(note, phrase('identity.generating'));
  let pair;
  try {
    pair = await generateKeyPair();
  } catch (e) {
    if (!b.isConnected || ctx.sequence !== sequence) return;
    if (input.value) await inspectKey(f);
    else setText(note, phrase('identity.paste'));
    throw e;
  }
  if (!b.isConnected || ctx.sequence !== sequence) return;
  downloadKey(pair.privateKey);
  input.value = pair.publicKey;
  await inspectKey(f);
  toast(phrase('identity.downloaded'));
});
onForm('ssh-public-key', async (data, f) => {
  const ctx = records.get(f);
  const checked = ctx.checked;
  if (!checked || checked.raw !== f.querySelector('[data-public-key]').value)
    throw new MessageError(phrase('identity.inspect'));
  const { key, fingerprint } = checked;
  if (ctx.offer) {
    const saved = await offerRequest(ctx.offer, 'submit', { key, fingerprint });
    if (!f.isConnected) return;
    if (saved.fingerprint !== fingerprint || !saved.submitted)
      throw new MessageError(phrase('identity.uncertain'));
    records.delete(f);
    offerFrame(
      phrase('identity.sent'),
      html`<p>${phrase('identity.out_of_band')}</p>
        <code class="break">${fingerprint}</code><small>${phrase('identity.once')}</small>`,
    );
    return;
  }
  if (!available(f, ctx)) throw new MessageError(phrase('account.session_changed'));
  const saved = await request('save', { name: data.name.trim(), key, fingerprint });
  if (!available(f, ctx)) return;
  if (saved.fingerprint !== fingerprint) throw new MessageError(phrase('identity.mismatch'));
  toast(phrase('identity.added'));
  await profile();
});

// Invitations carry a generated recipient label instead of an account
// login. An actual account can have the same name as that label.
export const identityLogin = (row) =>
  row?.invited ? phrase('identity.invited_person') : row?.login;

function binding(row) {
  const node = state.nodes.find((n) => n.id === row.node);
  return html`<div class="grant-row">
    <div class="grow break">
      <b>${row.name} · ${row.user} · ${node ? nodeName(node) : row.node}</b>
      <small
        >${row.expired ? phrase('inbox.expired') : row.expires ? phrase('jail.until', { time: stamp(row.expires) }) : phrase('jail.permanent')}
        ${row.node_missing ? joinText(' · ', phrase('identity.missing')) : ''}</small
      >
      <code class="break">${row.fingerprint}</code>
    </div>
    ${owner() && node ? button('ssh-key-target', phrase('inbox.ssh'), { id: row.id }) : ''}
  </div>`;
}
const pendingLabel = (row) => {
  const operation = {
    grant: phrase('identity.grant'),
    rotate: phrase('identity.rotate'),
    revoke: phrase('identity.revoke'),
  }[row.action];
  const server = nodeName(state.nodes.find((v) => v.id === row.node) || { id: row.node });
  return html`<strong class="break">${operation} · ${row.name} · ${identityLogin(row)}</strong>
    <small class="break"
      >${server} · ${row.user} ·
      ${stamp(row.created)}${row.member_missing ? joinText(' · ', phrase('identity.removed')) : ''}</small
    >
    <code class="break">${row.fingerprint}</code>`;
};

export function pendingAssignments(rows, back) {
  if (!rows?.length) return '';
  const writable = secure() && owner();
  return html`<section class="col" data-ssh-unconfirmed>
    <h3 class="warn">${phrase('identity.outstanding', { count: rows.length })}</h3>
    <small>${writable ? phrase('identity.read_only') : phrase('identity.ask')}</small>
    ${rows.map(
      (row) =>
        html`<div class="grant-review" data-ssh-attempt>
          ${pendingLabel(row)}
          <small role="status" data-ssh-result
            >${row.busy ? phrase('identity.running') : row.node_missing ? phrase('identity.missing') : ''}</small
          >
          ${
            writable && !row.busy
              ? html`<div class="actions">
                  ${row.node_missing ? '' : button('ssh-check-assignment', phrase('identity.check'), { id: row.request_id, symbol: 'rotate' })}
                  ${button('ssh-dismiss-assignment', phrase('identity.manual'), { id: row.request_id })}
                </div>`
              : ''
          }
        </div>`,
    )}
    <div>${button(back, phrase('services.reload'))}</div>
  </section>`;
}

export function trackAssignments(rows, reopen, back) {
  if (rows?.length)
    records.set($('#modal [data-ssh-unconfirmed]'), { ...guard(), rows, reopen, back });
}

function selectedAttempt(id, b) {
  const ctx = records.get(b.closest('[data-ssh-unconfirmed]'));
  const row = ctx?.rows.find((v) => v.request_id === id);
  if (!secure() || !owner() || !row || row.busy || !available(b, ctx))
    throw new MessageError(phrase('identity.reopen'));
  return { ctx, row };
}

on('ssh-check-assignment', async (id, b) => {
  const { ctx } = selectedAttempt(id, b);
  const scope = b.closest('[data-ssh-attempt]');
  const note = scope.querySelector('[data-ssh-result]');
  const buttons = scope.querySelectorAll('button');
  buttons.forEach((v) => (v.disabled = true));
  setText(note, phrase('identity.checking'));
  let result;
  try {
    result = await panel('ssh-identity-review', { action: 'check', request_id: id });
  } catch (e) {
    if (available(b, ctx)) setText(note, errorText(e));
    return;
  } finally {
    buttons.forEach((v) => (v.disabled = false));
  }
  if (!available(b, ctx)) return;
  if (result.state !== 'confirmed') {
    setText(note, eventCaption(result) || result.message || phrase('identity.unknown'));
    return;
  }
  toast(eventCaption(result) || result.message);
  await ctx.reopen();
});

on('ssh-dismiss-assignment', (id, b) => {
  const { ctx, row } = selectedAttempt(id, b);
  dialog(
    phrase('identity.finish'),
    form(
      'ssh-review-dismiss',
      html`
        <div class="grant-review">${pendingLabel(row)}</div>
        <p>${phrase('identity.dismiss_notice')}</p>
        <label class="row ssh-check"
          ><input type="checkbox" required name="verified" />
          ${phrase('identity.verified')}
        </label>
        ${button(ctx.back, phrase('identity.return'))}
      `,
      phrase('identity.dismiss'),
    ),
  );
  records.set($('#modal [data-form=ssh-review-dismiss]'), { ctx, row });
});
onForm('ssh-review-dismiss', async (d, f) => {
  const { ctx, row } = records.get(f);
  if (!secure() || !owner() || !available(f, ctx) || !d.verified)
    throw new MessageError(phrase('identity.review'));
  const result = await panel('ssh-identity-review', {
    action: 'dismiss',
    request_id: row.request_id,
    fingerprint: row.fingerprint,
    confirm: true,
  });
  if (!available(f, ctx)) return;
  if (result.state !== 'dismissed') throw new MessageError(phrase('identity.unfinished'));
  toast(eventCaption(result) || result.message);
  await ctx.reopen();
});

async function profile() {
  if (!secure()) throw new MessageError(phrase('identity.https'));
  const ctx = guard();
  dialog(
    phrase('account.ssh_keys'),
    html`<small role="status" data-loading-keys>${phrase('identity.loading')}</small>`,
  );
  const anchor = $('[data-loading-keys]');
  try {
    const [data, links] = await Promise.all([
      request('list'),
      owner() ? request('invitations') : null,
    ]);
    if (!available(anchor, ctx)) return;
    const pending = [...(data.pending || []), ...(links?.pending_invites || [])];
    dialog(
      phrase('account.ssh_keys'),
      html`<div id="ssh-profile" class="col">
        <small>${phrase('identity.profile')}</small>
        <div>${primary('ssh-profile-add', phrase('identity.add'), 'plus')}</div>
        ${
          data.keys.length
            ? data.keys.map(
                (row) =>
                  html`<div class="grant-row">
                    <div class="grow break">
                      <b>${row.name}</b> <code class="break">${row.fingerprint}</code>
                    </div>
                    ${button('ssh-profile-remove', phrase('identity.remove'), { id: row.id, kind: 'danger' })}
                  </div>`,
              )
            : empty(phrase('identity.empty'))
        }
        ${pendingAssignments(pending, 'ssh-profile')}
        <h3>${phrase('identity.assigned')}</h3>
        ${data.assignments.length ? data.assignments.map(binding) : empty(phrase('identity.no_assignments'))}
        ${
          links?.invitations?.length
            ? html`<h3>${phrase('identity.invitations')}</h3>
                ${links.invitations.map(
                  (row) =>
                    html`<div class="grant-row">
                      <div class="grow break">
                        <b
                          >${row.name} · ${row.user} ·
                          ${nodeName(state.nodes.find((n) => n.id === row.node) || { id: row.node })}</b
                        >
                        <small
                          >${phrase('identity.invitation_state', { state: row.submitted ? phrase('identity.waiting') : phrase('identity.need_key'), time: stamp(row.deadline) })}</small
                        >
                        <code class="break">${row.fingerprint}</code>
                      </div>
                      <div class="actions">
                        ${row.submitted ? button('ssh-key-target', phrase('identity.inspect_key'), { id: row.id }) : ''}
                        ${button('ssh-invite-cancel', phrase('clients.expire'), { id: row.id, kind: 'danger' })}
                      </div>
                    </div>`,
                )}`
            : ''
        }
      </div>`,
    );
    records.set($('#ssh-profile'), { ...ctx, ...data, ...links });
    trackAssignments(pending, profile, 'ssh-profile');
  } catch (e) {
    if (!available(anchor, ctx)) return;
    dialog(
      phrase('account.ssh_keys'),
      html`<p role="alert">${errorText(e)}</p>
        ${button('ssh-profile', phrase('action.retry'))}`,
    );
  }
}
on('ssh-profile', profile);
on('ssh-profile-add', () => {
  dialog(phrase('identity.add_ssh'), keyForm());
  connectForm(guard());
});
on('ssh-key-target', (id) => {
  const ctx = records.get($('#ssh-profile'));
  const target = [...ctx.assignments, ...(ctx.invitations || [])].find((row) => row.id === id);
  if (!current(ctx) || !target || !state.nodes.some((n) => n.id === target.node))
    throw new MessageError(phrase('identity.unavailable'));
  invitationToReview = target.submitted
    ? {
        ...guard(),
        node: target.node,
        user: target.user,
        id: target.id,
        fingerprint: target.fingerprint,
      }
    : undefined;
  close();
  openSection(target.node, 'ssh-users', target.user);
});
on('ssh-profile-remove', (id) => {
  const ctx = records.get($('#ssh-profile'));
  const key = ctx.keys.find((row) => row.id === id);
  confirmAction(
    phrase('identity.remove_title'),
    html`${key.name} · <code class="break">${key.fingerprint}</code>.
      ${phrase('identity.keep_access')}`,
    phrase('identity.remove'),
    async () => {
      if (!current(ctx)) throw new MessageError(phrase('identity.session'));
      const b = $('#modal [data-action=confirm]');
      await request('remove', { id, fingerprint: key.fingerprint });
      if (available(b, ctx)) await profile();
    },
  );
});
on('ssh-invite', (user) => {
  if (!secure() || !owner() || !user) throw new MessageError(phrase('identity.owner_https'));
  dialog(
    phrase('identity.for_ssh'),
    form(
      'ssh-invitation',
      html` <b class="break">${user} · ${nodeName(selected())}</b>
        ${field('name', phrase('identity.recipient'), '', { required: true, maxLength: 64, placeholder: phrase('identity.laptop') })}
        <p>${phrase('identity.fifteen')}</p>`,
      phrase('identity.link'),
    ),
  );
  records.set($('[data-form=ssh-invitation]'), { ...guard(), user });
});
onForm('ssh-invitation', async (data, f) => {
  const ctx = records.get(f);
  if (!available(f, ctx)) throw new MessageError(phrase('identity.reopen_user'));
  const result = await request('invite', {
    node: ctx.node,
    user: ctx.user,
    name: data.name.trim(),
  });
  if (!available(f, ctx)) return;
  dialog(
    phrase('identity.one_time'),
    html`<div class="col">
      <strong class="break">${result.name} · ${ctx.user} · ${nodeName(selected())}</strong>
      <label class="field"
        >${phrase('identity.valid_until', { time: stamp(result.deadline) })}
        <input data-ssh-offer-url readonly autocomplete="off" spellcheck="false"
      /></label>
      <div class="actions">
        ${primary('ssh-invite-copy', phrase('identity.copy'))}
        ${button('ssh-invite-cancel', phrase('clients.expire'), { id: result.id, kind: 'danger' })}
      </div>
      <small>${phrase('identity.share', { section: phrase('account.ssh_keys') })}</small>
    </div>`,
  );
  $('[data-ssh-offer-url]').value = location.origin + '/#ssh-offer/' + result.token;
});
on('ssh-invite-copy', async (_, b) => {
  const input = $('[data-ssh-offer-url]');
  try {
    await navigator.clipboard.writeText(input.value);
    if (b.isConnected) setText(b, phrase('action.copied'));
  } catch {
    input.select();
    throw new MessageError(phrase('identity.selection'));
  }
});
on('ssh-invite-cancel', (id) => {
  const ctx = guard();
  confirmAction(
    phrase('identity.cancel_title'),
    phrase('identity.cancel_details'),
    phrase('identity.cancel'),
    async () => {
      const b = $('#modal [data-action=confirm]');
      if (!current(ctx)) throw new MessageError(phrase('identity.session'));
      await request('cancel', { id });
      if (available(b, ctx)) await profile();
    },
  );
});

async function offerRequest(token, action, data = {}) {
  if (!secure()) throw new MessageError(phrase('identity.secure_link'));
  const response = await fetch('/api/v1/auth/ssh-offer', {
    method: 'POST',
    credentials: 'omit',
    cache: 'no-store',
    headers: {
      'X-Arivo': '1',
      'Content-Type': 'application/json',
      'X-Arivo-Language': currentLocale(),
    },
    body: JSON.stringify({ token, action, ...data }),
  });
  const result = await response.json();
  if (!response.ok) throw responseError(result, phrase('identity.invalid_link'));
  return result;
}
function offerFrame(title, content) {
  setText($('title'), joinText(title, ' · Arivo'));
  paint(
    '#view',
    html`<section class="fr-box sign-in ssh-offer">
      <div class="fr-cover">
        <div class="fr-word">
          <img alt="" width="42" height="42" src="/panel.svg" /><b>Arivo</b>
        </div>
        ${languagePicker('invitation')}
      </div>
      <div>
        <div id="firstRunForm">
          <h1>${title}</h1>
          ${content}
        </div>
      </div>
    </section>`,
  );
}
export function openSshOffer() {
  if (!location.hash.startsWith('#ssh-offer/')) return false;
  const token = location.hash.slice('#ssh-offer/'.length);
  history.replaceState(null, '', location.pathname);
  offerFrame(
    phrase('identity.offer'),
    html`<p role="status">${phrase('identity.checking_link')}</p>`,
  );
  offerRequest(token, 'inspect')
    .then((info) => {
      offerFrame(
        phrase('identity.send'),
        html`<p class="break">
            ${phrase('identity.deadline', { user: info.user, time: stamp(info.deadline) })}
          </p>
          ${keyForm(true)}`,
      );
      connectForm({ offer: token });
    })
    .catch((e) =>
      offerFrame(phrase('identity.unavailable_link'), html`<p role="alert">${errorText(e)}</p>`),
    );
  return true;
}
