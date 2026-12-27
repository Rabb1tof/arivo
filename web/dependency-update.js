// An immutable plan and its approval live only as long as their modal.
// A dependency report never authorizes a deploy by itself.
import {
  $,
  html,
  paint,
  field,
  form,
  button,
  dialog,
  stamp,
  on,
  onForm,
  close,
  toast,
} from './components.js';
import { state, call, go, backgroundRefresh, signedIn } from './client.js';
import { deploying, submitTask } from './deployments.js';
import { nodeName } from './targets.js';

const forms = new WeakMap();
const target = (node) => nodeName(state.nodes.find((n) => n.id === node) || { id: node });
const current = (el, node) => el.isConnected && $('#modal').open && node === state.node;
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 12) || 'Нет идентификатора';

export function updateAction(p) {
  if (!(state.accessVersion >= 6)) return '';
  if (p.template) {
    return p.template === 'plainstats'
      ? button('project', 'К шаблону', { id: p.id })
      : button('recipe-review', 'Сравнить с шаблоном', { symbol: 'rotate', id: p.id });
  }
  if (!p.repo && p.method === 'systemd')
    return html`<div class="col">
      <small>Замените файл в /srv/arivo/sources/ на сервере и обновите инстанс.</small
      >${button('edit-project', 'Настройки запуска', { id: p.id })}
    </div>`;
  if (!p.runtime.running) return button('project', 'К остановленному инстансу', { id: p.id });
  return button('dependency-update', 'Обновить приложение…', {
    kind: 'primary',
    symbol: 'rotate',
    disabled: !!deploying(p.id),
  });
}

export function openDependencyUpdate(p, reference = '') {
  const node = state.node,
    git = !!p.repo,
    image = !git && p.method === 'docker';
  if (!p.runtime?.release || p.template || (!git && !image && p.method !== 'compose'))
    throw Error('Откройте настройки запуска, чтобы обновить этот инстанс.');
  if (!p.runtime.running || deploying(p.id))
    throw Error('Проверьте состояние инстанса в карточке проекта.');
  const ref = reference || (git ? p.branch : image ? p.source : '');
  dialog(
    'Обновить приложение',
    form(
      'dependency-choose',
      html`
        <b class="break">${p.id} · ${target(node)}</b>
        <small class="break">Текущий релиз · ${p.runtime.release}</small>
        ${
          git
            ? html` <p>
                  Выберите готовую версию с обновлёнными зависимостями. Arivo прочитает файлы через
                  сохранённый доступ к Git. Изменений в репозитории и запуска кода при проверке не
                  будет.
                </p>
                <small class="break">${p.repo} · ${p.branch} · ${p.runtime.revision}</small>
                ${field('reference', 'Ветка, тег или полный SHA коммита', ref, { required: true, maxLength: 128, placeholder: 'main' })}`
            : image
              ? html`<p>
                    Используйте текущий тег для проверки свежей сборки или укажите другой тег или
                    digest того же образа. Слои при проверке не скачиваются.
                  </p>
                  ${field('reference', 'Образ Docker', ref, { required: true, maxLength: 240 })}`
              : html`<p>
                  Проверим образы из сохранённого Compose. Для изменений сервисов или локальной
                  сборки откройте настройки запуска.
                </p>`
        }
        <small role="status"
          >Сначала покажем, что изменится. Применение потребует отдельного подтверждения.</small
        >
      `,
      'Проверить сборку',
    ),
  );
  const f = $('[data-form=dependency-choose]');
  forms.set(f, { p, node });
  f.elements.reference?.focus();
}

function artifacts(items) {
  return items.map(
    ({ label, current, target, manifest }) =>
      html`<details class="grant-row">
        <summary class="break">
          ${label} · ${short(current)} → ${target ? short(target) : 'Сборка из Git'}
        </summary>
        <small class="break">Сейчас · ${current || 'Идентификатор недоступен'}</small>
        ${target ? html`<small class="break">После · ${target}</small>` : ''}
        ${manifest ? html`<small class="break">Манифест · ${manifest}</small>` : ''}
      </details>`,
  );
}

function changes(diff) {
  if (!diff.available)
    return html`<p class="warn">
      ${diff.reason} Сравнение библиотек недоступно. Отчёт старой сборки не переносится.
    </p>`;
  return html`<div>
    <b>Изменений в зависимостях · ${diff.count}</b>
    <small class="break"
      >Компонентов · ${diff.before} → ${diff.after} · ${diff.files.join(', ')}</small
    >
    ${diff.rows.map(
      (row) =>
        html`<div class="grant-row">
          <b class="break">${row.name} · ${row.ecosystem}</b>
          <small class="break">${row.before || 'Добавление'} → ${row.after || 'Удаление'}</small>
        </div>`,
    )}
    ${diff.count > diff.rows.length ? html`<small>Показаны первые ${diff.rows.length} изменений.</small>` : ''}
    <small
      >Сравниваем только распознанные файлы в Git. Изменения кода и библиотек базовых образов сюда
      не входят.</small
    >
  </div>`;
}

onForm('dependency-choose', async (d, f) => {
  const { p, node } = forms.get(f);
  if (!current(f, node)) throw Error('Проверьте выбранный сервер заново.');
  const submit = f.querySelector('[type=submit]'),
    field = f.elements.reference;
  const reference = d.reference?.trim() || '';
  if (field && !reference) throw Error('Укажите версию.');
  submit.disabled = true;
  if (field) field.readOnly = true;
  const status = f.querySelector('[role=status]');
  status.textContent = p.repo
    ? 'Проверяем доступ, коммит и состав зависимостей…'
    : 'Сверяем образы и идентификаторы сборки…';
  let plan;
  try {
    plan = await call(
      'dependency-plan',
      { id: p.id, release: p.runtime.release, reference },
      undefined,
      node,
    );
  } finally {
    submit.disabled = false;
    if (field) field.readOnly = false;
    status.textContent = '';
  }
  if (!current(f, node)) return;
  if (plan.id !== p.id || plan.release !== p.runtime.release || plan.reference !== reference)
    throw Error('Инстанс или выбранная версия изменились. Обновите отчёт.');
  const changedRef = (p.repo ? p.branch : p.method === 'docker' ? p.source : '') !== reference;
  const pinned = !!p.repo && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(reference);
  dialog(
    'План обновления',
    html`<div id="dependency-review" class="col">
      <b class="break">${p.id} · ${target(node)}</b>
      ${reference && !pinned ? html`<span class="break">${p.repo ? 'Git' : 'Docker'} · ${reference}</span>` : ''}
      ${artifacts(plan.artifacts)}
      ${
        !plan.changed
          ? html`<p role="status">Эта сборка уже запущена. Изменений не требуется.</p>`
          : html`${changes(plan.diff)}
              ${changedRef ? html`<p class="warn">${pinned ? 'Инстанс будет закреплён за этим коммитом. Чтобы снова получать обновления, выберите ветку.' : p.repo ? 'В настройках сохранится выбранная ветка или тег. Автодеплой действует только для веток.' : 'Новый адрес образа сохранится в настройках запуска.'}</p>` : ''}
              <small
                >${plan.build ? 'Arivo возьмёт проверенный коммит. Сборка может скачать внешние зависимости.' : 'Arivo использует проверенные образы.'}
                Сохранятся переменные, тома, порты и правила публикации.</small
              >
              <small
                >При переключении возможен короткий перерыв. Проверим
                запуск${plan.http ? ' и ответ HTTP' : ''}. При сбое попробуем вернуть предыдущий
                релиз.</small
              >
              ${plan.volumes ? html`<small class="warn">Подключено томов · ${plan.volumes}. Откат приложения не отменяет миграции данных. Перед обновлением сделайте резервную копию.</small>` : ''}
              <small
                >План действует до ${stamp(plan.expires)}. При изменении сборки потребуется новая
                проверка.</small
              >
              ${form('dependency-approve', '', 'Подтвердить обновление')}`
      }
      <div class="actions">
        ${button('dependency-change', 'Изменить выбор')}${button('close', 'Закрыть')}
      </div>
    </div>`,
  );
  forms.set($('#dependency-review'), { p, node, plan });
});

on('dependency-change', () => {
  const { p, node, plan } = forms.get($('#dependency-review'));
  if (node !== state.node) throw Error('Выберите сервер заново.');
  openDependencyUpdate(p, plan.reference);
});

onForm('dependency-approve', async (_, f) => {
  const review = forms.get($('#dependency-review'));
  if (!review || !current(f, review.node) || !review.plan.changed)
    throw Error('Проверьте сборку заново.');
  const { p, node, plan } = review;
  const { id, release, reference, expires } = plan;
  if (Date.now() >= expires * 1000)
    throw Error('План истёк. Нажмите «Изменить выбор» и повторите проверку.');
  dialog(
    'Обновляем приложение',
    html`<div class="col" id="dependency-progress">
      <b class="break">${id} · ${target(node)}</b>
      <p class="row" role="status">
        <i class="task-ring" aria-hidden="true"></i>Сверяем план, готовим сборку и проверяем запуск…
      </p>
      <small>Можно закрыть это окно. Результат появится в списке заданий.</small>
    </div>`,
  );
  const marker = $('#dependency-progress');
  if (state.route === 'dependencies' && state.id === id)
    paint(
      '#dependency-list',
      html`<p role="status">После завершения загрузим отчёт активной сборки.</p>`,
    );
  let result;
  try {
    result = await submitTask(
      'dependency-apply',
      { id, release, reference, expires, plan: plan.plan, confirm: true },
      p,
      node,
    );
  } catch (error) {
    if (!current(marker, node)) return;
    dialog(
      'Обновление не выполнено',
      html`<div class="col">
        <p class="break" role="alert">${error.message}</p>
        <small>Сверьте активную сборку и повторите проверку перед новой попыткой.</small>
        <div class="actions">
          ${button('dependency-fresh', 'Обновить отчёт', { id })}${button('project', 'К инстансу', { id })}
        </div>
      </div>`,
    );
    return;
  } finally {
    if (signedIn() && node === state.node && state.route === 'dependencies' && state.id === id)
      backgroundRefresh();
  }
  if (!current(marker, node)) return;
  if (result.state === 'pending') {
    close();
    toast('Запрос отправлен владельцу на подтверждение.');
    return;
  }
  dialog(
    'Приложение обновлено',
    html`<div class="col">
      <b class="break">${id} · ${target(node)}</b>
      <p role="status">Проверка запуска завершена${result.http ? ' с проверкой HTTP' : ''}.</p>
      <small class="break">Релиз · ${result.release}</small>
      <small
        >В разделе зависимостей доступны сведения текущей сборки. Если для неё нет состава, можно
        загрузить новый отчёт из CI.</small
      >
      <div class="actions">
        ${button('dependency-fresh', 'Открыть новый отчёт', { kind: 'primary', id })}${button('project', 'К инстансу', { id })}
      </div>
    </div>`,
  );
});
on('dependency-fresh', (id) => {
  close();
  go('dependencies', id);
});
