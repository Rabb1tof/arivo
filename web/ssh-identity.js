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
import { phrase } from './language.js';
import { state, panel, signedIn } from './client.js';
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
    if (index < 0) throw Error('Приглашение стало недоступно. Сверьте его в профиле.');
    keys.unshift(...keys.splice(index, 1));
  }
  return keys;
}

export function inviteButton(user = '') {
  return secure() && owner() && user
    ? button('ssh-invite', 'Пригласить по ссылке', { id: user, symbol: 'external' })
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
      ${offer ? '' : field('name', 'Название ключа', '', { required: true, maxLength: 64, placeholder: 'Рабочий ноутбук' })}
      <label class="field"
        >Публичный ключ SSH<textarea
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
          >Выбрать файл .pub<input type="file" accept=".pub" data-pub-file
        /></label>
        ${button('ssh-profile-generate', 'Создать пару на этом устройстве', { symbol: 'plus' })}
      </div>
      <small
        >Скачанный закрытый ключ не защищён паролем. Храните его только на своём устройстве. После
        закрытия страницы восстановить его нельзя.</small
      >
      <div class="grant-review break" role="status" data-key-fingerprint>
        Вставьте одну строку публичного ключа или выберите файл .pub. Никому не передавайте
        приватный ключ.
      </div>
      ${offer ? '' : button('ssh-profile', 'Назад к ключам')}
    `,
    offer ? 'Передать публичный ключ владельцу' : 'Сохранить публичный ключ',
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
      throw Error('Приватный ключ удалён из формы. Выберите публичный файл .pub.');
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
      throw Error('Нужна одна строка публичного ключа SSH без параметров.');
    const blob = Uint8Array.from(atob(encoded), (v) => v.charCodeAt(0));
    if (
      blob.length < algorithm.length + 8 ||
      new DataView(blob.buffer).getUint32(0) !== algorithm.length ||
      new TextDecoder().decode(blob.subarray(4, 4 + algorithm.length)) !== algorithm
    )
      throw Error('Не удалось прочитать открытый ключ SSH.');
    const hash = await crypto.subtle.digest('SHA-256', blob);
    if (!f.isConnected || sequence !== ctx.sequence) return;
    const fingerprint =
      'SHA256:' + btoa(String.fromCharCode(...new Uint8Array(hash))).replace(/=+$/, '');
    ctx.checked = { key: algorithm + ' ' + encoded, fingerprint, raw: input.value };
    paint(
      note,
      html`<small>Сверьте отпечаток · ${algorithm}</small
        ><code class="break">${fingerprint}</code>`,
    );
    save.disabled = false;
  } catch (e) {
    if (ctx.sequence === sequence)
      note.textContent =
        e.name === 'InvalidCharacterError' ? 'Проверьте содержимое файла .pub.' : e.message;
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
      if (sequence === records.get(f).sequence)
        note.textContent = 'Выберите доступный публичный файл .pub размером до 16 КиБ.';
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
  note.textContent = 'Создаём ключ на этом устройстве…';
  let pair;
  try {
    pair = await generateKeyPair();
  } catch (e) {
    if (!b.isConnected || ctx.sequence !== sequence) return;
    if (input.value) await inspectKey(f);
    else note.textContent = 'Выберите файл .pub или вставьте строку публичного ключа.';
    throw e;
  }
  if (!b.isConnected || ctx.sequence !== sequence) return;
  downloadKey(pair.privateKey);
  input.value = pair.publicKey;
  await inspectKey(f);
  toast('Закрытый ключ передан на скачивание. Убедитесь, что файл сохранён.');
});
onForm('ssh-public-key', async (data, f) => {
  const ctx = records.get(f);
  const checked = ctx.checked;
  if (!checked || checked.raw !== f.querySelector('[data-public-key]').value)
    throw Error('Проверьте отпечаток публичного ключа ещё раз.');
  const { key, fingerprint } = checked;
  if (ctx.offer) {
    const saved = await offerRequest(ctx.offer, 'submit', { key, fingerprint });
    if (!f.isConnected) return;
    if (saved.fingerprint !== fingerprint || !saved.submitted)
      throw Error('Не удалось подтвердить отправку. Свяжитесь с владельцем.');
    records.delete(f);
    offerFrame(
      'Ключ отправлен',
      html`<p>
          Передайте владельцу отпечаток через другой доверенный канал. Доступ появится только после
          его подтверждения.
        </p>
        <code class="break">${fingerprint}</code
        ><small>Ссылку нельзя использовать повторно.</small>`,
    );
    return;
  }
  if (!available(f, ctx)) throw Error('Сеанс изменился. Откройте профиль заново.');
  const saved = await request('save', { name: data.name.trim(), key, fingerprint });
  if (!available(f, ctx)) return;
  if (saved.fingerprint !== fingerprint)
    throw Error('Отпечаток не совпадает. Проверьте список ключей.');
  toast('Публичный ключ добавлен в профиль. Доступ к серверу ещё не выдан.');
  await profile();
});

function binding(row) {
  const node = state.nodes.find((n) => n.id === row.node);
  return html`<div class="grant-row">
    <div class="grow break">
      <b>${row.name} · ${row.user} · ${node ? nodeName(node) : row.node}</b>
      <small
        >${row.expired ? 'Срок истёк' : row.expires ? 'До ' + stamp(row.expires) : 'Без срока'}
        ${row.node_missing ? ' · Сервер отключён. Проверьте ключ вручную.' : ''}</small
      >
      <code class="break">${row.fingerprint}</code>
    </div>
    ${owner() && node ? button('ssh-key-target', 'К доступу SSH', { id: row.id }) : ''}
  </div>`;
}
const pendingLabel = (row) => {
  const operation = { grant: 'Выдача', rotate: 'Замена', revoke: 'Отзыв' }[row.action];
  const server = nodeName(state.nodes.find((v) => v.id === row.node) || { id: row.node });
  return html`<strong class="break">${operation} · ${row.name} · ${row.login}</strong>
    <small class="break"
      >${server} · ${row.user} ·
      ${stamp(row.created)}${row.member_missing ? ' · Участник удалён' : ''}</small
    >
    <code class="break">${row.fingerprint}</code>`;
};

export function pendingAssignments(rows, back) {
  if (!rows?.length) return '';
  const writable = secure() && owner();
  return html`<section class="col" data-ssh-unconfirmed>
    <h3 class="warn">Нужна сверка · ${rows.length}</h3>
    <small
      >${
        writable
          ? 'Ответ сервера не подтверждён. Сверка только прочитает список ключей. Команда не повторится.'
          : 'Результат действия с ключом не подтверждён. Попросите владельца панели сверить доступ на сервере.'
      }</small
    >
    ${rows.map(
      (row) =>
        html`<div class="grant-review" data-ssh-attempt>
          ${pendingLabel(row)}
          <small role="status" data-ssh-result
            >${row.busy ? 'Команда ещё выполняется.' : row.node_missing ? 'Сервер отключён. Проверьте ключ вручную.' : ''}</small
          >
          ${
            writable && !row.busy
              ? html`<div class="actions">
                  ${row.node_missing ? '' : button('ssh-check-assignment', 'Сверить с сервером', { id: row.request_id, symbol: 'rotate' })}
                  ${button('ssh-dismiss-assignment', 'Сверил вручную…', { id: row.request_id })}
                </div>`
              : ''
          }
        </div>`,
    )}
    <div>${button(back, 'Обновить список')}</div>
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
    throw Error('Откройте список назначений заново.');
  return { ctx, row };
}

on('ssh-check-assignment', async (id, b) => {
  const { ctx } = selectedAttempt(id, b);
  const scope = b.closest('[data-ssh-attempt]');
  const note = scope.querySelector('[data-ssh-result]');
  const buttons = scope.querySelectorAll('button');
  buttons.forEach((v) => (v.disabled = true));
  note.textContent = 'Сверяем ключи…';
  let result;
  try {
    result = await panel('ssh-identity-review', { action: 'check', request_id: id });
  } catch (e) {
    if (available(b, ctx)) note.textContent = e.message;
    return;
  } finally {
    buttons.forEach((v) => (v.disabled = false));
  }
  if (!available(b, ctx)) return;
  if (result.state !== 'confirmed') {
    note.textContent = result.message || 'Результат не подтверждён. Проверьте доступ вручную.';
    return;
  }
  toast(result.message);
  await ctx.reopen();
});

on('ssh-dismiss-assignment', (id, b) => {
  const { ctx, row } = selectedAttempt(id, b);
  dialog(
    'Завершить сверку вручную?',
    form(
      'ssh-review-dismiss',
      html`
        <div class="grant-review">${pendingLabel(row)}</div>
        <p>
          Панель уберёт только эту запись из списка сверки. Действующий доступ сохранится. Если ключ
          всё ещё на сервере, отзовите его отдельно у пользователя Linux.
        </p>
        <label class="row ssh-check"
          ><input type="checkbox" required name="verified" />
          Сверил на сервере пользователя и отпечаток ключа
        </label>
        ${button(ctx.back, 'Вернуться к списку')}
      `,
      'Убрать из сверки',
    ),
  );
  records.set($('#modal [data-form=ssh-review-dismiss]'), { ctx, row });
});
onForm('ssh-review-dismiss', async (d, f) => {
  const { ctx, row } = records.get(f);
  if (!secure() || !owner() || !available(f, ctx) || !d.verified)
    throw Error('Проверьте назначение и откройте список заново.');
  const result = await panel('ssh-identity-review', {
    action: 'dismiss',
    request_id: row.request_id,
    fingerprint: row.fingerprint,
    confirm: true,
  });
  if (!available(f, ctx)) return;
  if (result.state !== 'dismissed') throw Error('Не удалось завершить сверку. Обновите список.');
  toast(result.message);
  await ctx.reopen();
});

async function profile() {
  if (!secure()) throw Error('Откройте панель по HTTPS.');
  const ctx = guard();
  dialog(
    phrase('account.ssh_keys'),
    html`<small role="status" data-loading-keys>Загружаем ключи…</small>`,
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
        <small
          >В профиле хранятся только публичные ключи. Для каждого сервера владелец отдельно
          подтверждает Linux-пользователя, права и срок.</small
        >
        <div>${primary('ssh-profile-add', 'Добавить ключ', 'plus')}</div>
        ${
          data.keys.length
            ? data.keys.map(
                (row) =>
                  html`<div class="grant-row">
                    <div class="grow break">
                      <b>${row.name}</b> <code class="break">${row.fingerprint}</code>
                    </div>
                    ${button('ssh-profile-remove', 'Удалить из профиля', { id: row.id, kind: 'danger' })}
                  </div>`,
              )
            : empty('Сохранённых ключей пока нет.')
        }
        ${pendingAssignments(pending, 'ssh-profile')}
        <h3>Назначения на серверах</h3>
        ${data.assignments.length ? data.assignments.map(binding) : empty('Нет подтверждённых назначений.')}
        ${
          links?.invitations?.length
            ? html`<h3>Приглашения SSH</h3>
                ${links.invitations.map(
                  (row) =>
                    html`<div class="grant-row">
                      <div class="grow break">
                        <b
                          >${row.name} · ${row.user} ·
                          ${nodeName(state.nodes.find((n) => n.id === row.node) || { id: row.node })}</b
                        >
                        <small
                          >${row.submitted ? 'Ждёт проверки' : 'Ждёт ключа'} · до
                          ${stamp(row.deadline)}</small
                        >
                        <code class="break">${row.fingerprint}</code>
                      </div>
                      <div class="actions">
                        ${row.submitted ? button('ssh-key-target', 'Проверить ключ', { id: row.id }) : ''}
                        ${button('ssh-invite-cancel', 'Отозвать приглашение', { id: row.id, kind: 'danger' })}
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
      html`<p role="alert">${e.message}</p>
        ${button('ssh-profile', 'Повторить')}`,
    );
  }
}
on('ssh-profile', profile);
on('ssh-profile-add', () => {
  dialog('Добавить ключ SSH', keyForm());
  connectForm(guard());
});
on('ssh-key-target', (id) => {
  const ctx = records.get($('#ssh-profile'));
  const target = [...ctx.assignments, ...(ctx.invitations || [])].find((row) => row.id === id);
  if (!current(ctx) || !target || !state.nodes.some((n) => n.id === target.node))
    throw Error('Сервер недоступен. Проверьте подключение и список ключей.');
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
    'Удалить из профиля?',
    html`${key.name} · <code class="break">${key.fingerprint}</code>. Выданный доступ сохранится.
      Для отключения отзовите ключ отдельно на каждом сервере.`,
    'Удалить из профиля',
    async () => {
      if (!current(ctx)) throw Error('Сеанс изменился.');
      const b = $('#modal [data-action=confirm]');
      await request('remove', { id, fingerprint: key.fingerprint });
      if (available(b, ctx)) await profile();
    },
  );
});
on('ssh-invite', (user) => {
  if (!secure() || !owner() || !user)
    throw Error('Для приглашения откройте панель владельца по HTTPS.');
  dialog(
    'Пригласить для доступа SSH',
    form(
      'ssh-invitation',
      html` <b class="break">${user} · ${nodeName(selected())}</b>
        ${field('name', 'Получатель или устройство', '', { required: true, maxLength: 64, placeholder: 'Рабочий ноутбук' })}
        <p>
          Ссылка действует 15 минут. Получатель сможет один раз передать публичный ключ. Доступ
          появится только после отдельного решения владельца.
        </p>`,
      'Создать ссылку',
    ),
  );
  records.set($('[data-form=ssh-invitation]'), { ...guard(), user });
});
onForm('ssh-invitation', async (data, f) => {
  const ctx = records.get(f);
  if (!available(f, ctx)) throw Error('Откройте пользователя заново.');
  const result = await request('invite', {
    node: ctx.node,
    user: ctx.user,
    name: data.name.trim(),
  });
  if (!available(f, ctx)) return;
  dialog(
    'Одноразовая ссылка',
    html`<div class="col">
      <strong class="break">${result.name} · ${ctx.user} · ${nodeName(selected())}</strong>
      <label class="field"
        >Действует до ${stamp(result.deadline)}
        <input data-ssh-offer-url readonly autocomplete="off" spellcheck="false"
      /></label>
      <div class="actions">
        ${primary('ssh-invite-copy', 'Скопировать ссылку')}
        ${button('ssh-invite-cancel', 'Отозвать приглашение', { id: result.id, kind: 'danger' })}
      </div>
      <small
        >Передайте ссылку только получателю. После закрытия её нельзя посмотреть снова. Ждите
        уведомления, затем сверьте отпечаток с получателем. Приглашения доступны в «Мои ключи
        SSH».</small
      >
    </div>`,
  );
  $('[data-ssh-offer-url]').value = location.origin + '/#ssh-offer/' + result.token;
});
on('ssh-invite-copy', async (_, b) => {
  const input = $('[data-ssh-offer-url]');
  try {
    await navigator.clipboard.writeText(input.value);
    if (b.isConnected) b.textContent = 'Скопировано';
  } catch {
    input.select();
    throw Error('Ссылка выделена. Скопируйте её вручную.');
  }
});
on('ssh-invite-cancel', (id) => {
  const ctx = guard();
  confirmAction(
    'Отозвать приглашение?',
    'Ссылка и ожидающий подтверждения ключ перестанут действовать. Ранее выданный доступ сохранится.',
    'Отозвать',
    async () => {
      const b = $('#modal [data-action=confirm]');
      if (!current(ctx)) throw Error('Сеанс изменился.');
      await request('cancel', { id });
      if (available(b, ctx)) await profile();
    },
  );
});

async function offerRequest(token, action, data = {}) {
  if (!secure()) throw Error('Попросите владельца прислать ссылку HTTPS.');
  const response = await fetch('/api/v1/auth/ssh-offer', {
    method: 'POST',
    credentials: 'omit',
    cache: 'no-store',
    headers: { 'X-Arivo': '1', 'Content-Type': 'application/json' },
    body: JSON.stringify({ token, action, ...data }),
  });
  const result = await response.json();
  if (!response.ok) throw Error(result.error || 'Приглашение недействительно.');
  return result;
}
function offerFrame(title, content) {
  document.title = title + ' · Arivo';
  paint(
    '#view',
    html`<section class="fr-box sign-in ssh-offer">
      <div class="fr-cover">
        <div class="fr-word">
          <img alt="" width="42" height="42" src="/panel.svg" /><b>Arivo</b>
        </div>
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
  offerFrame('Приглашение SSH', html`<p role="status">Проверяем ссылку…</p>`);
  offerRequest(token, 'inspect')
    .then((info) => {
      offerFrame(
        'Передать публичный ключ',
        html`<p class="break">
            Пользователь Linux · ${info.user}. Отправьте ключ до ${stamp(info.deadline)}. Владелец
            отдельно подтвердит доступ.
          </p>
          ${keyForm(true)}`,
      );
      connectForm({ offer: token });
    })
    .catch((e) =>
      offerFrame('Не удалось открыть приглашение', html`<p role="alert">${e.message}</p>`),
    );
  return true;
}
