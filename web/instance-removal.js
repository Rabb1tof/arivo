import {
  $,
  html,
  button,
  icon,
  help,
  dialog,
  close,
  facts,
  field,
  toast,
  on,
  onChange,
  onForm,
} from './components.js';
import { call, panel, state, signedIn, refresh, requestId } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { accessIssue } from './server-access.js';
import { explanation } from './access-rules.js';
import { deploying, submitTask } from './deployments.js';
import { changeCatalog } from './catalog.js';
import { bindingLabel } from './container-ports.js';
import { separateText } from './language.js';

const server = () => state.nodes.find((s) => s.id === state.node);
function blocked(s, id) {
  if (unavailable(s)) return unavailable(s);
  if (!s.local && /^v?0\.(?:[0-2]\.|3\.(?:[012](?:$|[-+])|3-))/.test(s.version))
    return 'Для удаления инстанса обновите агент до версии 0.3.3 или новее.';
  return explanation(
    accessIssue('apps', {
      node: s,
      busy: deploying(id) ? 'Дождитесь завершения текущего задания инстанса.' : '',
    }),
  );
}

export function removeButton(id, { compact = false, service = false, last = false } = {}) {
  const s = server();
  if (!id || !s || !(s.local || s.control)) return '';
  const reason = blocked(s, id);
  const label = last ? 'Удалить проект' : 'Удалить инстанс';
  const title = label + ' ' + id;
  const control = compact
    ? html`<button
        type="button"
        class="icon danger"
        data-action="remove-instance"
        data-id="${id}"
        aria-label="${title}"
        title="${title}"
        ${reason ? 'disabled' : ''}
      >
        ${icon('cleanup', 17)}
      </button>`
    : button('remove-instance', service ? title : label, {
        id,
        title,
        symbol: 'cleanup',
        kind: 'danger',
        disabled: !!reason,
      });
  return reason
    ? html`<span class="row g6">${control}${help(reason, 'Почему нельзя удалить ' + id)}</span>`
    : control;
}

function review(projects, id) {
  const p = projects.find((item) => item.id === id);
  if (!p?.runtime?.release || !Number.isSafeInteger(p.runtime.changed))
    throw Error('Инстанс недоступен. Обновите список проектов.');
  const others = projects
    .filter((item) => item.project === p.project && item.id !== id)
    .map((item) => item.instance)
    .sort();
  const local = p.local_port || p.bind || (p.method === 'systemd' && p.port);
  const ports = [
    ...(p.publish ? ['Внешний TCP ' + p.publish] : []),
    ...(local && local !== p.publish ? ['127.0.0.1:' + local] : []),
    ...(p.port && p.method !== 'systemd' ? ['В контейнере · ' + p.port] : []),
    ...(p.ports || []).map(bindingLabel),
  ];
  // Compare raw port fields, including a configured binding hidden by a live
  // port. Translated labels are presentation only. Losing a sibling would
  // turn an instance removal into a project removal.
  const key = JSON.stringify([
    p.runtime.release,
    p.runtime.changed,
    p.runtime.running,
    p.method,
    p.template,
    p.domains,
    p.publish,
    p.local_port,
    p.bind,
    p.port,
    (p.ports || []).map((b) => [b.host, b.target, b.protocol, b.public]),
    others,
  ]);
  return { p, others, ports, key };
}

function addresses(values, label) {
  if (values.length <= 4) return separateText(values, ', ');
  return html`<details>
    <summary>${label} · ${values.length}</summary>
    ${separateText(values, ', ')}
  </details>`;
}

function removalForm({ p, others, ports }, s, label) {
  const native = p.method === 'systemd';
  return html`<form class="col" data-form="remove-instance" data-id="${p.id}">
    ${facts([
      ['Сервер', nodeName(s)],
      ['Инстанс', p.id],
      ...(p.domains.length ? [['Снять домены', addresses(p.domains, 'Все домены')]] : []),
      ...(ports.length ? [['Освободить порты', addresses(ports, 'Все порты')]] : []),
    ])}
    <p class="break">
      ${
        others.length
          ? others.length === 1
            ? html`Инстанс «${others[0]}» останется в проекте.`
            : 'Остальные инстансы проекта сохранятся.'
          : html`Это последний инстанс. Проект «${p.project}» исчезнет из списка.`
      }
      ${p.runtime.running ? 'Arivo остановит инстанс и удалит его настройки и служебные копии.' : 'Настройки и служебные копии инстанса будут удалены.'}
    </p>
    ${native ? '' : html`<small class="gold">Файлы контейнера вне томов пропадут при любом выборе.</small>`}
    <fieldset class="removal-options">
      <legend>Что делать с данными?</legend>
      <label>
        <input type="radio" name="delete_data" value="keep" required data-change="removal-choice" />
        <span
          ><b>Сохранить данные</b
          ><small
            >${native ? 'Оставить состояние и рабочие файлы системной службы.' : 'Оставить именованные тома Docker.'}</small
          ></span
        >
      </label>
      <label>
        <input
          type="radio"
          name="delete_data"
          value="purge"
          required
          data-change="removal-choice"
        />
        <span
          ><b>Удалить и данные</b
          ><small
            >Arivo безвозвратно удалит только данные, которые точно принадлежат этому
            инстансу.</small
          ></span
        >
      </label>
    </fieldset>
    <div class="row">
      <small
        >DNS и исходники
        сохранятся.${p.domains.length ? ' Домены останутся в каталоге.' : ''}</small
      >
      ${help('Исходники в /srv/arivo/sources сохранятся. При повторном развёртывании с теми же именами проекта и инстанса, способом запуска и шаблоном автоматически подключатся только каталог состояния службы (StateDirectory) или именованные тома Docker. Рабочие файлы службы останутся отдельно в прежнем каталоге.', 'Как вернуть сохранённые данные')}
    </div>
    <div role="alert" class="error"></div>
    <div class="actions end">
      ${button('close', 'Отмена')}
      <button type="submit" class="btn danger" disabled>${label}</button>
    </div>
  </form>`;
}

let lookup = 0;
on('remove-instance', async (id, source) => {
  const node = state.node;
  const s = server();
  const reason = blocked(s, id);
  if (reason) throw Error(reason);
  const ticket = ++lookup;
  const hash = location.hash;
  const menu = !!source.closest('#modal');
  const current = () =>
    ticket === lookup &&
    node === state.node &&
    hash === location.hash &&
    signedIn() &&
    source.isConnected &&
    !$('#view[aria-busy]') &&
    $('#modal').open === menu;
  if (!current()) return;
  try {
    const items = await call('projects', {}, undefined, node);
    if (!current()) return;
    const info = review(items, id);
    if (deploying(id)) throw Error(blocked(s, id));
    const label = info.others.length ? 'Удалить инстанс' : 'Удалить проект';
    dialog(label + '?', removalForm(info, s, label));
    $('#modal form').removal = { ...info, node, hash, label };
  } catch (error) {
    if (current()) throw error;
  }
});

onChange('removal-choice', (value, input) => {
  const f = input.form;
  const submit = f.querySelector('[type=submit]');
  submit.disabled = false;
  submit.textContent = f.removal.label + (value === 'purge' ? ' и данные' : '');
});
onForm('remove-instance', async ({ delete_data: choice }, f, id) => {
  const { p, key, node, hash, others } = f.removal;
  const current = () =>
    f.isConnected &&
    $('#modal').open &&
    signedIn() &&
    state.node === node &&
    location.hash === hash;
  if (!current()) return;
  if (id !== p.id || !['keep', 'purge'].includes(choice))
    throw Error('Выберите, что делать с данными.');
  const options = f.querySelector('fieldset');
  const submit = f.querySelector('[type=submit]');
  const label = submit.textContent;
  options.disabled = submit.disabled = true;
  submit.textContent = 'Проверяем…';
  try {
    const [items, servers] = await Promise.all([
      call('projects', {}, undefined, node),
      node === 'local' ? state.nodes : panel('nodes'),
    ]);
    if (!current()) return;
    const reason = blocked(
      servers.find((s) => s.id === node),
      id,
    );
    if (reason) throw Error(reason);
    if (review(items, id).key !== key)
      throw Error('Инстанс или проект изменился. Откройте удаление заново.');
    if (p.domains.length) await changeCatalog('add', p.domains, false, node);
    if (!current()) return;
    if (deploying(id)) throw Error(blocked(server(), id));
  } catch (error) {
    if (current()) throw error;
    return;
  } finally {
    options.disabled = submit.disabled = false;
    submit.textContent = label;
  }
  close();
  await submitTask(
    'remove-instance',
    {
      id,
      expected_release: p.runtime.release,
      expected_changed: p.runtime.changed,
      expected_publish: p.publish || 0,
      expected_others: others,
      previous_domains: p.domains,
      delete_data: choice === 'purge',
      confirmation: p.id,
    },
    p,
    node,
  );
});

// Deliberately separate from active applications. No remote or delegated
// request can resume a local cleanup, including through the normal delete UI.
export async function pendingRemovals(signal) {
  if (state.node !== 'local' || (state.member && state.access?.role !== 'owner')) return '';
  let items;
  try {
    ({ items } = await panel('removal-pending', {}, signal));
  } catch (error) {
    if (signal.aborted) return '';
    return html`<small class="gold"
      >Не удалось проверить незавершённые удаления. ${error.message}</small
    >`;
  }
  if (!items.length) return '';
  const enabled = server()?.snapshot?.privileges?.enabled;
  const allowed = !Array.isArray(enabled) || enabled.includes('apps');
  return html`<section class="card pad col" id="pending-removals">
    <h3>Незавершённые удаления</h3>
    <small
      >Эти инстансы уже отключены. Остатки хранятся до вашего решения. Имя можно использовать после
      завершения очистки.</small
    >
    ${!allowed ? html`<small>Администратор сервера может разрешить управление приложениями через <code>sudo arivo settings --enable apps</code>.</small>` : ''}
    ${items.map(
      (item) =>
        html`<article class="spread wrap">
          <div class="grow">
            <b class="break">${item.id}</b>
            <small
              >${item.stage} ·
              ${item.delete_data ? 'Ранее выбрано удаление данных' : 'Сохранить оставшиеся данные'}</small
            >
          </div>
          ${item.available ? button('removal-review', 'Проверить остатки', { id: item.id, disabled: !allowed }) : html`<small>Старая запись не позволяет подтвердить владельца. Проверьте остатки на сервере.</small>`}
        </article>`,
    )}
  </section>`;
}

const recoveryForms = new WeakMap();
on('removal-review', async (id, source) => {
  const hash = location.hash;
  const current = () =>
    signedIn() &&
    state.node === 'local' &&
    hash === location.hash &&
    source.isConnected &&
    !$('#modal').open;
  if (!current()) return;
  const response = await panel('removal-pending');
  if (!current()) return;
  const item = response.items.find((row) => row.id === id);
  if (!item?.available || !item.expected)
    throw Error('Список изменился. Обновите страницу проектов.');
  dialog(
    'Завершить удаление?',
    html`<form class="col" data-form="finish-removal">
      ${facts([
        ['Сервер', nodeName(server())],
        ['Инстанс', id],
        ['Этап', item.stage],
      ])}
      <p>
        ${
          item.delete_data
            ? 'Ранее выбрано удаление данных. Оставшиеся файлы и тома будут удалены безвозвратно.'
            : 'Постоянные данные сохранятся. Arivo удалит служебные файлы и освободит имя инстанса.'
        }
      </p>
      <small
        >${item.legacy ? 'Это старая запись. Разрешено только сохранение оставшихся данных. ' : ''}Часть
        объектов могла быть удалена ранее. Если владелец изменился, очистка остановится.</small
      >
      ${field('confirmation', 'Для подтверждения введите ' + id, '', { required: true, autocomplete: 'off' })}
      <div role="alert" class="error"></div>
      <div class="actions end">
        ${button('close', 'Отмена')}
        <button type="submit" class="btn danger">
          ${item.delete_data ? 'Завершить и удалить данные' : 'Завершить и сохранить данные'}
        </button>
      </div>
    </form>`,
  );
  recoveryForms.set($('#modal [data-form=finish-removal]'), {
    item,
    hash,
    request_id: requestId(),
  });
});
onForm('finish-removal', async ({ confirmation }, form) => {
  const context = recoveryForms.get(form);
  if (!context) return;
  const { item, hash, request_id } = context;
  const current = () =>
    signedIn() &&
    state.node === 'local' &&
    hash === location.hash &&
    form.isConnected &&
    $('#modal').open;
  if (!current()) return;
  if (confirmation !== item.id) throw Error('Введите точное имя инстанса.');
  const submit = form.querySelector('button[type=submit]');
  submit.disabled = true;
  submit.textContent = 'Проверяем ресурсы…';
  try {
    const result = await panel('finish-removal', {
      id: item.id,
      confirmation,
      delete_data: item.delete_data,
      expected: item.expected,
      request_id,
    });
    if (result?.ok !== true || result.id !== item.id)
      throw Error('Сервер не подтвердил завершение.');
    if (!current()) return;
    close();
    toast('Удаление завершено · ' + item.id);
    refresh();
  } catch (error) {
    if (!current()) return;
    recoveryForms.delete(form);
    dialog(
      'Проверьте остатки заново',
      html`<div class="col">
        <p role="alert">
          ${error.apiError ? error.message : 'Ответ не получен. Очистка могла завершиться.'}
        </p>
        <small>Проверьте список перед повторным решением.</small>
        ${button('go', 'Обновить список', { id: 'projects' })}
      </div>`,
    );
  }
});
