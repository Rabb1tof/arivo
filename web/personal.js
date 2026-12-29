// Saved drafts contain only the fields safe to reuse. Form inputs live on the
// selected destination and follow the same deployment path as a new project.
import {
  $,
  html,
  form,
  field,
  button,
  on,
  onForm,
  card,
  heading,
  empty,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  stamp,
} from './components.js';
import { panel, call, state, go, refresh } from './client.js';
import { nodeName, unavailable } from './targets.js';

const methods = { docker: 'Docker', compose: 'Docker Compose', systemd: 'Программа systemd' };
const names = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const reviews = new WeakMap();
const visible = (el, node) => el.isConnected && $('#modal').open && node === state.node;

function summary(recipe) {
  const c = recipe.config;
  const rows = [
    ['Запуск', methods[c.method]],
    ...(c.repo
      ? [
          ['Git', c.repo],
          ['Ветка или версия', c.branch],
          ['Каталог', c.directory || 'Корень'],
        ]
      : []),
    [
      'Источник',
      c.compose_yaml ? 'Копия Compose без введённых значений' : c.source || 'Команда запуска',
    ],
    ...(c.build || recipe.require_build ? [['Сборка', c.build || 'Ввести заново']] : []),
    ...(c.start || recipe.require_start ? [['Команда', c.start || 'Ввести заново']] : []),
    ...(recipe.services.length ? [['Сервисы', recipe.services.join(', ')]] : []),
    ...(recipe.volumes.length ? [['Новые тома', recipe.volumes.join(', ')]] : []),
    ['Порт приложения', c.port || 'Без порта'],
    ['CPU', c.cpu ? c.cpu + ' vCPU' : 'Без лимита'],
    ['ОЗУ', c.memory ? c.memory + ' МиБ' : 'Без лимита'],
    ...(c.log_rotation
      ? [['Логи Docker', c.log_rotation.size_mib + ' МиБ × ' + c.log_rotation.files]]
      : []),
    [
      'Перезапуск',
      { 'on-failure': 'При ошибке', always: 'Всегда', no: 'Вручную' }[c.restart] || 'По умолчанию',
    ],
    ...(c.health ? [['Проверка HTTP', c.health]] : []),
    ...(recipe.git_access || recipe.registries.length
      ? [
          [
            'Подключить заново',
            [...(recipe.git_access ? ['Git'] : []), ...recipe.registries].join(', '),
          ],
        ]
      : []),
  ];
  return html`<div class="col">
    ${facts(rows)}
    ${
      Object.keys(recipe.fields).length
        ? html`<details open>
            <summary>Переменные без значений · ${Object.keys(recipe.fields).length}</summary>
            ${facts(Object.entries(recipe.fields))}
          </details>`
        : ''
    }
    ${
      c.compose_yaml
        ? html`<details>
            <summary>Посмотреть Compose</summary>
            <pre class="personal-file">${c.compose_yaml}</pre>
          </details>`
        : ''
    }
    ${recipe.domain ? html`<small>Для запуска нужен новый домен HTTPS.</small>` : ''}
    ${recipe.require_build || recipe.require_start ? html`<small class="warn">В собственных командах могут быть секреты. Введите их заново в «Профи».</small>` : ''}
    <small
      >Доступы, значения переменных, адреса, открытые порты и данные томов не переносим. Работа
      исходного инстанса не изменится.</small
    >
  </div>`;
}

export function personalButton(p) {
  if (
    [
      'wg-easy',
      'amneziawg',
      'telemt',
      'gost',
      '3x-ui',
      'outline',
      'plainstats',
      'adminer',
      'headscale',
      'adguard-home',
    ].includes(p.template)
  )
    return '';
  const reason = unavailable(state.nodes.find((n) => n.id === state.node));
  if (reason || !(state.accessVersion >= 6) || !p.runtime?.release) return '';
  return button('personal-preview', 'Сохранить как шаблон', { id: p.id + '@' + p.runtime.release });
}
on('personal-preview', async (value) => {
  const [id, release] = value.split('@'),
    node = state.node;
  dialog(
    'Личный шаблон',
    html`<p id="personal-wait" role="status">Проверяем настройки и удаляем секретные значения…</p>`,
  );
  const marker = $('#personal-wait');
  let draft;
  try {
    draft = await call('personal-preview', { id, release }, undefined, node);
  } catch (e) {
    if (visible(marker, node))
      dialog(
        'Нельзя сохранить шаблон',
        html`<p role="alert" class="break">${e.message}</p>
          ${button('close', 'Закрыть')}`,
      );
    return;
  }
  if (!visible(marker, node)) return;
  if (draft.id !== id || draft.release !== release)
    throw Error('Инстанс изменился. Обновите страницу.');
  dialog(
    'Сохранить как шаблон',
    form(
      'personal-save',
      html` <small class="break">${names(node)} · ${id}</small>
        ${field('name', 'Название шаблона', id.replace(':', ' ').slice(0, 64), { required: true, maxLength: 64 })}
        ${summary(draft.recipe)}
        <small role="status"></small>`,
      'Сохранить шаблон',
    ),
  );
  const f = $('[data-form=personal-save]');
  reviews.set(f, { node, id, release, plan: draft.plan });
  f.elements.name.focus();
});
onForm('personal-save', async (d, f) => {
  const prior = reviews.get(f);
  if (!prior || prior.node !== state.node) throw Error('Проверьте выбранный сервер заново.');
  const status = f.querySelector('[role=status]');
  status.textContent = 'Повторно сверяем состав шаблона…';
  let saved;
  try {
    saved = await panel('personal-save', { ...prior, name: d.name.trim(), confirm: true });
  } finally {
    status.textContent = '';
  }
  if (!visible(f, prior.node)) return;
  dialog(
    'Шаблон сохранён',
    html`<div class="col">
      <p class="break">
        ${saved.name} доступен в разделе «Проекты → Шаблоны → Мои» на всех ваших серверах.
      </p>
      <div class="actions">
        ${button('personal-templates', 'Мои шаблоны', { kind: 'primary' })}${button('close', 'К инстансу')}
      </div>
    </div>`,
  );
});
on('personal-templates', () => go('templates', 'mine'));
on('personal-new', (id) => go('deploy', id, 'mine'));
on('personal-detail', async (id, b) => {
  const saved = await panel('personal-template', { id });
  if (!b.isConnected) return;
  dialog(
    'Личный шаблон',
    html`<div class="col">
      <b class="break">${saved.name}</b>
      ${summary(saved.recipe)}
      <div class="actions">
        ${button('personal-new', 'Настроить запуск', { kind: 'primary', id })}
        ${button('personal-remove', 'Удалить шаблон', { id, kind: 'danger' })}
      </div>
    </div>`,
  );
  reviews.set($('[data-action=personal-remove]'), saved);
});
on('personal-remove', (id, b) => {
  const saved = reviews.get(b);
  if (!saved || saved.id !== id) throw Error('Откройте шаблон заново.');
  confirmAction(
    'Удалить личный шаблон?',
    html`Удалим только шаблон «${saved.name}». Запущенные инстансы и тома сохранятся.`,
    'Удалить шаблон',
    async () => {
      await panel('personal-delete', { id, plan: saved.plan, confirm: true });
      close();
      if (state.route === 'templates') refresh();
      toast('Шаблон удалён. Инстансы не изменены.');
    },
  );
});

export async function savedTemplates(signal) {
  const { items } = await panel('personal-templates', {}, signal);
  return {
    view: html`<div class="col">
      ${heading('Мои шаблоны · ' + items.length, button('go', 'Официальный каталог', { id: 'templates' }))}
      ${
        !items.length
          ? empty(
              'Откройте готовый инстанс и нажмите «Сохранить как шаблон». Секреты и содержимое томов останутся на исходном сервере.',
              button('go', 'К проектам', { id: 'projects' }),
            )
          : html`<div class="recipe-grid">
              ${items.map((item) =>
                card(
                  html`<span class="break">${item.name}</span>`,
                  html`<div class="col">
                    <small
                      >${methods[item.method]}${item.git ? ' · Git' : ''} ·
                      ${stamp(item.created)}</small
                    >
                    <small class="break">${names(item.node)} · ${item.origin}</small>
                    <small>Переменных · ${item.secrets.length} · Томов · ${item.volumes}</small>
                    <div class="actions">
                      ${button('personal-new', 'Развернуть', { kind: 'primary', id: item.id })}
                      ${button('personal-detail', 'Состав и удаление', { id: item.id })}
                    </div>
                  </div>`,
                ),
              )}
            </div>`
      }
    </div>`,
  };
}

export function freshDraft(saved, items) {
  const c = saved.recipe.config;
  let project = c.project;
  for (let n = 2; items.some((p) => p.project === project); n++)
    project = c.project.slice(0, 32).replace(/-+$/, '') + '-' + n;
  return { ...c, project, variables: [], inline_compose: !!c.compose_yaml };
}
export function freshFields(saved) {
  const r = saved.recipe;
  return html`<div class="launch-profile col">
    <strong class="break">Мой шаблон · ${saved.name}</strong>
    <small
      >Создадим независимый инстанс. Укажите новый адрес при необходимости. Открытые порты и данные
      прежней установки не переносятся.</small
    >
    ${r.volumes.length ? html`<small class="break">Создадим пустые тома · ${r.volumes.join(', ')}</small>` : ''}
    ${r.git_access || r.registries.length ? html`<p>Выберите разрешённое подключение на выбранном сервере через настройки Git или реестра ниже. Исходные ключи не копируются.</p>` : ''}
    ${r.require_build || r.require_start ? html`<small class="warn">Введите свои команды сборки или запуска заново в «Профи».</small>` : ''}
    ${r.domain ? html`<small>Нужен новый основной домен HTTPS.</small>` : ''}
    ${
      Object.keys(r.fields).length
        ? html`<strong>Новые значения</strong>
            ${Object.entries(r.fields).map(([k, label]) => field('personal.' + k, k + ' · ' + label, '', { type: 'password', required: true, autocomplete: 'new-password', maxLength: 4096 }))}`
        : ''
    }
  </div>`;
}
export function setupPersonal(f, saved) {
  const r = saved.recipe;
  f.personal = r;
  f.personalKeys = new Set([...Object.keys(r.fields), ...r.derived]);
  f.elements.yaml.value = r.config.compose_yaml || '';
  f.elements.start.required = r.require_start;
  f.elements.build.required = r.require_build;
  f.elements.method.disabled = true;
}

export function personalEnv(f, values, domain) {
  const r = f.personal;
  if (!r) return values;
  const result = new Map(Object.entries(values));
  for (const key of f.personalKeys) {
    if (result.has(key)) throw Error('Укажите ' + key + ' только один раз в параметрах шаблона.');
  }
  if (r.domain && !domain) throw Error('Для этого шаблона нужен новый домен и прокси с HTTPS.');
  for (const key of r.derived) result.set(key, key === 'ARIVO_DOMAIN' ? domain : String(!domain));
  for (const key of Object.keys(r.fields)) {
    const value = f.elements.namedItem('personal.' + key).value;
    if (!value) throw Error('Задайте новое значение ' + key + '.');
    result.set(key, value);
  }
  return Object.fromEntries(result);
}
