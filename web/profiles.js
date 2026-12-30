import { dateTime, listText } from './format.js';
import { setText } from './language.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  form,
  dialog,
  close,
  on,
  onChange,
  onForm,
  button,
  primary,
  card,
  toast,
  empty,
  confirmAction,
  stamp,
} from './components.js';
import { state, panel, go, refresh } from './client.js';
import { nodeName, unavailable } from './targets.js';
import {
  memberWorkflow,
  canProfile,
  canPreviewSchedule,
  workflowWrite,
} from './workflow-access.js';

export const hasWorkflows = () => state.nodes.some((n) => n.local && n.workflows === true);

const current = new WeakMap();
const profilesRoot = () => current.get($('#profiles-page'));
const picked = (f, key) => new FormData(f).getAll(key);
const labels = {
  change: 'Можно применить',
  matched: 'Совпадает',
  manual: 'Отдельная проверка',
  excluded: 'Исключение',
};
const destinations = {
  'ssh-users': ['ssh-users', 'Доступ SSH'],
  proxy: ['proxy', 'Проверить сеть'],
  project: ['projects', 'К инстансам'],
  alerts: ['alerts', 'Оповещения'],
  cleanup: ['cleanup', 'Диски и очистка'],
  jobs: ['jobs', 'Задания'],
  backups: ['backups', 'Резервные копии'],
  system: ['components', 'Компоненты'],
  'metric-settings': ['metric-settings', 'Хранение метрик'],
};
const proxies = [
  ['', 'Не сравнивать'],
  ['none', 'Без прокси'],
  ['caddy', 'Caddy'],
  ['traefik', 'Traefik'],
];
function explain(settings) {
  const items = [];
  if (settings.minutes) items.push('Метрики каждые ' + settings.minutes + ' мин');
  if (settings.retention) items.push('Хранение ' + settings.retention + ' дн.');
  if (settings.packages?.length) items.push('Компонентов · ' + settings.packages.length);
  if (settings.thresholds) items.push('Пороги оповещений');
  if (settings.backup) items.push('Расписание копий');
  if (settings.proxy) items.push(proxies.find(([k]) => k === settings.proxy)?.[1]);
  if (settings.managed_ssh) items.push('Проверка SSH');
  return items.join(' · ');
}

export async function profiles(nodes, signal) {
  const catalog = canProfile('list');
  const list = catalog ? await panel('profile-list', {}, signal) : { profiles: [], components: [] };
  const id = memberWorkflow() ? state.node : state.tab || state.node;
  const host = nodes.find((n) => n.id === id);
  const why = host ? unavailable(host) : 'Сервер больше не подключён';
  const title = host ? nodeName(host) : id;
  const details = { ...list, node: id, title };
  return {
    view: html`<div id="profiles-page" class="col">
      ${card(
        'Профили подготовки',
        html`<div class="col">
          <p>
            Профиль сравнивает выбранные параметры с настройками одного сервера. Вы сами решаете,
            что менять.
          </p>
          ${
            memberWorkflow()
              ? ''
              : select(
                  'profile-node',
                  'Применить к серверу',
                  nodes.map((n) => [
                    n.id,
                    nodeName(n) + (unavailable(n) ? ' · ' + unavailable(n) : ''),
                  ]),
                  id,
                  'profile-node',
                )
          }
          ${why ? html`<p class="warn" role="status">${why}. Выберите другой сервер.</p>` : ''}
          ${
            !catalog
              ? canProfile('review', null, id)
                ? form(
                    'profile-by-id',
                    html`<small
                        >Вы можете сравнить профиль на этом сервере. Попросите владельца открыть
                        профиль и передать его код.</small
                      >${field('id', 'Код профиля', '', { required: true, maxLength: 36 })}`,
                    'Сравнить',
                  )
                : empty('Список профилей доступен с разрешением на все серверы.')
              : !list.profiles.length
                ? empty('На этом сервере нет доступных профилей.')
                : list.profiles.map(
                    (p) =>
                      html`<article class="list-row">
                        <div class="grow break">
                          <b>${p.settings.name}</b><small>${explain(p.settings)}</small>
                        </div>
                        <div class="actions">
                          ${canProfile('save') ? button('profile-edit', 'Изменить', { id: p.id, title: 'Изменить ' + p.settings.name }) : canProfile('delete') ? button('profile-delete', 'Удалить профиль', { id: p.id, kind: 'danger' }) : ''}
                          ${canProfile('review', p.settings, id) ? button('profile-review', 'Сравнить', { id: p.id, kind: 'primary', disabled: !!why, title: 'Сравнить ' + p.settings.name + ' с ' + title }) : html`<small>Для сравнения нужны права на все параметры профиля.</small>`}
                        </div>
                      </article>`,
                  )
          }
        </div>`,
        html`<div class="actions">
          ${memberWorkflow() ? '' : button('go', 'Серверы', { id: 'nodes' })}${canProfile('save') ? primary('profile-edit', 'Новый профиль', 'plus') : ''}
        </div>`,
      )}
      <div id="profile-comparison" aria-live="polite"></div>
    </div>`,
    mount() {
      current.set($('#profiles-page'), details);
    },
  };
}
on('profile-open', (node) => go('nodes', 'profiles', node || state.node));
onChange('profile-node', (node) => go('nodes', 'profiles', node));

on('profile-edit', (id) => {
  const ctx = profilesRoot();
  const entry = ctx.profiles.find((p) => p.id === id);
  const s = entry?.settings || {};
  const thresholds = s.thresholds || [85, 90, 90];
  dialog(
    entry ? 'Изменить профиль' : 'Новый профиль',
    form(
      'profile-save',
      html`
        ${
          entry
            ? html`<details>
                <summary>Код профиля для сравнения</summary>
                <code class="break">${entry.id}</code>
              </details>`
            : ''
        }
        <small
          >Пустые поля сохраняют текущие настройки. Пароли, ключи и данные приложений в профиль не
          входят.</small
        >
        ${field('name', 'Название', s.name || '', { required: true, maxLength: 80, placeholder: 'Рабочие серверы' })}
        <div class="grid2">
          ${select(
            'minutes',
            'Запись метрик',
            [
              ['', 'Не менять'],
              [1, 'Каждую минуту'],
              [5, 'Каждые 5 минут'],
            ],
            s.minutes || '',
          )}
          ${field('retention', 'Хранить до очистки, дней', s.retention || '', { type: 'number', min: 1, max: 3650, placeholder: 'Не менять', hint: 'Все четыре срока в настройках очистки. Удаление не включается.' })}
        </div>
        <details class="workflow-details">
          <summary>Системные компоненты</summary>
          <small>Выберите до 12 пакетов. Сравнение покажет, какие из них можно установить.</small>
          <div class="grant-choices">
            ${ctx.components.map(
              (n) =>
                html`<label>
                  <input
                    type="checkbox"
                    name="packages"
                    value="${n}"
                    ${s.packages?.includes(n) ? 'checked' : ''}
                  />
                  <span class="break">${n}</span></label
                >`,
            )}
          </div>
        </details>
        ${toggle('alerts', 'Задать пороги оповещений', !!s.thresholds, 'profile-toggle', 'profile-alerts')}
        <div id="profile-alerts" class="col" ${s.thresholds ? '' : 'hidden'}>
          <div class="workflow-fields">
            ${['CPU, %', 'Память, %', 'Диск, %'].map((label, i) => field('threshold' + i, label, thresholds[i], { type: 'number', min: 1, max: 100, required: true }))}
          </div>
          <small>Получатели и параметры доставки остаются на целевом сервере.</small>
        </div>
        ${toggle('backup', 'Запланировать копии', !!s.backup, 'profile-toggle', 'profile-backup')}
        <div id="profile-backup" class="col" ${s.backup ? '' : 'hidden'}>
          <small
            >При сравнении выберите местный инстанс Compose. Хранилище на нём должно быть
            настроено.</small
          >
          ${field('cron', 'Пять полей cron', s.backup?.cron || '0 5 * * *', { required: true, maxLength: 160, hint: 'Минуты, часы, день месяца, месяц, день недели. Например, 0 5 * * * запускает копирование каждый день в 05:00.' })}
          ${field('zone', 'Часовой пояс', s.backup?.zone || Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC', { required: true, maxLength: 80 })}
          ${toggle('verify', 'Проверять восстановление копии', s.backup?.verify ?? true)}
          ${canPreviewSchedule() ? button('profile-schedule', 'Ближайшие запуски') : ''}
          <small id="profile-dates" role="status"></small>
        </div>
        <details class="workflow-details" ${s.managed_ssh || s.proxy ? 'open' : ''}>
          <summary>Сеть и SSH · только проверка</summary>
          <div class="col">
            ${select('proxy', 'Ожидаемый прокси', proxies, s.proxy || '')}
            ${toggle('managed_ssh', 'Проверить готовность временного доступа по SSH', !!s.managed_ssh)}
            <small>Доступ и сеть меняются отдельно с проверкой соединения.</small>
          </div>
        </details>
        ${entry && canProfile('delete') ? html`<div>${button('profile-delete', 'Удалить профиль', { kind: 'danger', id })}</div>` : ''}
      `,
      'Сохранить профиль',
      id,
    ),
  );
  const f = $('[data-form=profile-save]');
  current.set(f, { ctx, entry });
  for (const item of f.querySelectorAll('[data-change=profile-toggle]')) showSection(item);
  f.addEventListener('input', () => {
    f.querySelector('#profile-dates').textContent = '';
  });
});
function showSection(el) {
  const area = $('#' + el.dataset.id);
  area.hidden = !el.checked;
  for (const control of area.querySelectorAll('input,button')) control.disabled = !el.checked;
}
onChange('profile-toggle', (_, el) => showSection(el));
on('profile-schedule', async (_, b) => {
  const el = b.form.elements;
  const data = { cron: el.cron.value, zone: el.zone.value };
  const r = await panel('job-preview', data);
  if (!b.isConnected || data.cron !== el.cron.value || data.zone !== el.zone.value) return;
  const options = {
    timeZone: data.zone,
    dateStyle: 'short',
    timeStyle: 'short',
  };
  setText($('#profile-dates'), listText(r.next.map((t) => dateTime(t, options))));
});
onForm('profile-save', async (d, f, id) => {
  const { entry, ctx } = current.get(f);
  const request = {
    ...(entry ? { id, revision: entry.revision } : {}),
    settings: {
      name: d.name.trim(),
      packages: picked(f, 'packages'),
      ...(d.minutes ? { minutes: Number(d.minutes) } : {}),
      ...(d.retention ? { retention: Number(d.retention) } : {}),
      ...(d.proxy ? { proxy: d.proxy } : {}),
      managed_ssh: !!d.managed_ssh,
      ...(d.alerts ? { thresholds: [0, 1, 2].map((n) => Number(d['threshold' + n])) } : {}),
      ...(d.backup
        ? { backup: { cron: d.cron.trim(), zone: d.zone.trim(), verify: !!d.verify } }
        : {}),
    },
  };
  if (!(await workflowWrite('profile-save', request))) return;
  if (!f.isConnected || profilesRoot() !== ctx) return;
  close();
  toast('Профиль сохранён. Теперь сравните его с сервером.');
  refresh();
});
on('profile-delete', (id) => {
  const entry = profilesRoot().profiles.find((p) => p.id === id);
  confirmAction(
    'Удалить профиль?',
    entry.settings.name +
      '. Серверы и созданные задания сохранят настройки. Исключения профиля будут удалены.',
    'Удалить',
    async () => {
      if (!(await workflowWrite('profile-delete', { id, revision: entry.revision, confirm: true })))
        return;
      refresh();
    },
  );
});

function item(row) {
  const enabled = row.state === 'change';
  const path = destinations[row.link];
  const link = row.state === 'manual' && path && (!memberWorkflow() || row.link === 'ssh-users');
  return html`<article class="workflow-change">
    <div class="grow break">
      <strong>${row.label}</strong>
      <div>${row.before} ${row.state === 'matched' ? '' : ' → ' + row.desired}</div>
      ${row.reason ? html`<small>${row.reason}</small>` : ''}
    </div>
    ${
      enabled
        ? html`<label class="row"
            ><input
              type="checkbox"
              name="only"
              value="${row.key}"
              aria-label="Применить · ${row.label}"
            />Применить</label
          >`
        : link
          ? button('profile-open-check', path[1], { id: row.link })
          : html`<small>${labels[row.state]}</small>`
    }
  </article>`;
}
async function compare(ctx, id, instance = '') {
  const section = $('#profile-comparison');
  if (!section || profilesRoot() !== ctx) return;
  const key = {};
  ctx.ticket = key;
  paint(section, html`<p role="status">Сравниваем с ${ctx.title}…</p>`);
  let response;
  try {
    response = await panel('profile-review', { node: ctx.node, id, instance });
  } catch (e) {
    if (key === ctx.ticket && section.isConnected) {
      paint(section, html`<p role="alert" class="warn">${e.message}</p>`);
    }
    return;
  }
  if (key !== ctx.ticket || !section.isConnected || profilesRoot() !== ctx) return;
  const settings = response.profile.settings;
  const rows = response.rows.map((r) =>
    r.state === 'change' && !canProfile('apply', settings, ctx.node, [r.key], instance)
      ? {
          ...r,
          state: 'manual',
          link: '',
          reason: 'Доступно только сравнение. Для изменения нужны дополнительные права.',
        }
      : r,
  );
  const available = rows.filter((r) => r.state === 'change');
  const warnings = rows.filter((r) => r.state === 'manual');
  const done = rows.filter((r) => ['matched', 'excluded'].includes(r.state));
  const context = {
    ctx,
    id,
    instance,
    response,
    request: { node: ctx.node, id, instance, created: response.created, plan: response.plan },
  };
  paint(
    section,
    card(
      response.profile.settings.name + ' · ' + ctx.title,
      html`
        <small
          >Сравнение · ${stamp(response.created)}.
          ${available.length ? 'Изменений на выбор · ' + available.length : 'Нет изменений для применения.'}</small
        >
        ${response.profile.settings.backup && response.instances.length ? select('instance', 'Резервные копии для инстанса', [['', 'Выберите на этом сервере'], ...response.instances.map((i) => [i, i])], instance, 'profile-instance') : ''}
        ${form(
          'apply-profile',
          html`
            ${available.map(item)}
            ${
              warnings.length
                ? html`<h3>Нужна отдельная проверка</h3>
                    ${warnings.map(item)}`
                : ''
            }
            ${
              done.length
                ? html`<details class="workflow-details">
                    <summary>Совпадения и исключения · ${done.length}</summary>
                    ${done.map(item)}
                  </details>`
                : ''
            }
            <div class="actions">
              ${canProfile('exceptions', settings, ctx.node, [], instance) ? button('profile-exceptions', 'Местные исключения') : ''}${button('profile-refresh', 'Сравнить заново', { symbol: 'rotate' })}
            </div>
          `,
          available.length ? 'Проверить выбранное' : '',
        )}
      `,
    ),
  );
  current.set(section, context);
  section.scrollIntoView({ block: 'start' });
}
onForm('profile-by-id', (d) => compare(profilesRoot(), d.id.trim()));
on('profile-review', (id) => compare(profilesRoot(), id));
const compared = () => current.get($('#profile-comparison'));
on('profile-refresh', () => {
  const { ctx, id, instance } = compared();
  return compare(ctx, id, instance);
});
onChange('profile-instance', (id) => compare(compared().ctx, compared().id, id));
on('profile-open-check', (key) => {
  const { ctx } = compared();
  const path = destinations[key];
  if (!path) return;
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node: ctx.node, route: path[0], id: '' } }),
  );
});
on('profile-exceptions', () => {
  const p = compared();
  dialog(
    'Местные исключения',
    form(
      'profile-skip',
      html`<p>
          Параметры, которые нужно оставить на ${p.ctx.title}, даже если они отличаются от профиля.
        </p>
        <div class="grant-choices">
          ${p.response.rows.map(
            (r) =>
              html`<label>
                <input
                  type="checkbox"
                  name="skip"
                  value="${r.key}"
                  ${p.response.exceptions.includes(r.key) ? 'checked' : ''}
                /><span class="break">${r.label}</span>
              </label>`,
          )}
        </div>`,
      'Сохранить исключения',
    ),
  );
  current.set($('[data-form=profile-skip]'), p);
});
onForm('profile-skip', async (_, f) => {
  const p = current.get(f);
  if (p !== compared()) throw Error('Сравнение изменилось. Откройте его заново.');
  if (!(await workflowWrite('profile-exceptions', { ...p.request, exceptions: picked(f, 'skip') })))
    return;
  if (!f.isConnected) return;
  close();
  await compare(p.ctx, p.id, p.instance);
});
onForm('apply-profile', (_, f) => {
  const p = compared();
  const only = picked(f, 'only');
  if (!only.length) throw Error('Отметьте хотя бы одно изменение.');
  if (!canProfile('apply', p.response.profile.settings, p.ctx.node, only, p.instance))
    throw Error(
      'Для выбранных настроек нужны права в одном назначении. Примените их по отдельности.',
    );
  const selected = p.response.rows.filter((r) => only.includes(r.key));
  dialog(
    'Применить профиль · ' + p.ctx.title,
    form(
      'profile-confirm',
      html`
        ${selected.map((r) => html`<div class="grant-row break"><b>${r.label}</b><span>${r.before} → ${r.desired}</span>${r.reason ? html`<small>${r.reason}</small>` : ''}</div>`)}
        <small
          >После каждого шага результат проверяется. При ошибке следующие изменения не
          применятся.</small
        >
        ${selected.some((r) => r.impact) ? toggle('impact', 'Учитываю возможный простой и перезапуск служб', false) : ''}
      `,
      memberWorkflow() ? 'Отправить владельцу' : 'Применить выбранное',
    ),
  );
  current.set($('[data-form=profile-confirm]'), { p, only });
});
onForm('profile-confirm', async (d, f) => {
  const { p, only } = current.get(f);
  if (p !== compared() || p.ctx !== profilesRoot())
    throw Error('Сервер или профиль изменился. Сравните заново.');
  const result = await workflowWrite('profile-apply', {
    ...p.request,
    only,
    impact: !!d.impact,
    confirm: true,
  });
  if (!result || !f.isConnected) return;
  close();
  toast('Применено и проверено · ' + result.applied);
  await compare(p.ctx, p.id, p.instance);
});
