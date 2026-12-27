import {
  $,
  html,
  paint,
  field,
  button,
  toggle,
  facts,
  form,
  dialog,
  on,
  onChange,
  onForm,
} from './components.js';
import { state, call, mutate, requestId, panel } from './client.js';
import { gitURL, grantLink, branchURL } from './source-links.js';
import { nodeName } from './targets.js';

const selectors = new WeakMap();
const plans = new WeakMap();
const current = () => selectors.get($('#dependency-view'));
const key = (item) => item.source + ':' + item.name + ':' + item.version;
const sha = (s) => /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(s);
const explanation = html`<details>
  <summary>Какие версии можно изменить</summary>
  <p>
    Установленный коммит должен быть последним в выбранной ветке. Нужен доступ на чтение по HTTPS
    или SSH-ключ репозитория на GitHub.com.
  </p>
  <p>
    Python · отдельные строки пакет==1.2.3 в requirements.txt без условий, хешей и вложенных файлов.
    Наличие версии в реестре проверьте самостоятельно.
  </p>
  <p>
    npm · точные прямые зависимости и devDependencies из публичного реестра без @scope. Нужны
    package.json и package-lock.json версии 2 или 3. Изменения графа и рабочие пространства требуют
    ручной проверки.
  </p>
  <p>Остальные форматы, отчёты CI и образы доступны для просмотра.</p>
</details>`;

function controls(ctx) {
  return html`<div class="actions">
    ${button('dependency-versions', 'Указать версии · ' + ctx.picks.size, { kind: 'primary', disabled: !ctx.picks.size })}
    ${button('dependency-cancel', 'Отменить выбор')}
  </div>`;
}
// Keep selection through search and pagination, never across releases or nodes.
export function branchPicker(p, data, draw) {
  const view = $('#dependency-view');
  let ctx = selectors.get(view);
  if (
    !ctx ||
    ctx.node !== state.node ||
    ctx.data.release !== data.release ||
    ctx.data.artifact !== data.artifact
  ) {
    ctx = { p, node: state.node, picks: new Map(), active: false, view };
    selectors.set(view, ctx);
  }
  ctx.draw = draw;
  ctx.data = data;
  const observing =
    state.node !== 'local' && !state.nodes.find((n) => n.id === state.node)?.control;
  const canEdit =
    !observing &&
    data.has_git &&
    !!branchURL(p.repo) &&
    data.artifact === p.runtime.revision &&
    p.runtime.release === data.release &&
    !p.template;
  const eligible = canEdit && data.items.some((c) => c.editable);
  return {
    start: ctx.active
      ? html`<div data-branch-controls>${controls(ctx)}</div>`
      : eligible
        ? button('dependency-select', 'Изменить версии', { symbol: 'branch' })
        : '',
    info: html`${ctx.active ? html`<small role="status">Выберите до восьми пакетов. Выбор сохраняется при поиске.</small>` : ''}
    ${data.has_git && observing ? html`<small>Агент в режиме наблюдения. Для изменений Git нужен доступ к управлению сервером.</small>` : data.has_git && !branchURL(p.repo) ? html`<small>Для создания ветки на своём Git-сервере подключите репозиторий по HTTPS в настройках запуска. Обновить приложение из готового коммита можно и по SSH.</small>` : data.has_git && (!eligible || ctx.active) ? explanation : ''}`,
    row(c, index) {
      const title = html`<b class="break">${c.name} · ${c.version}</b>`;
      return ctx.active && c.editable
        ? html`<label class="row"
            ><input
              type="checkbox"
              class="switch"
              data-change="dependency-pick"
              data-id="${index}"
              ${ctx.picks.has(key(c)) ? 'checked' : ''}
            />${title}</label
          >`
        : title;
    },
    footer:
      ctx.active && data.items.length > 5
        ? html`<div data-branch-controls>${controls(ctx)}</div>`
        : '',
  };
}
on('dependency-select', () => {
  const ctx = current();
  ctx.active = true;
  ctx.draw(ctx.data);
  $('[data-change=dependency-pick]')?.focus();
});
function reset(ctx) {
  ctx.picks.clear();
  ctx.active = false;
  ctx.draw(ctx.data);
}
on('dependency-cancel', () => {
  reset(current());
  $('[data-action=dependency-select]')?.focus();
});
onChange('dependency-pick', (_, input, id) => {
  const ctx = current(),
    item = ctx.data.items[Number(id)];
  if (input.checked && ctx.picks.size === 8) {
    input.checked = false;
    throw Error('В одном предложении можно изменить до восьми пакетов.');
  }
  if (input.checked) ctx.picks.set(key(item), item);
  else ctx.picks.delete(key(item));
  for (const element of ctx.view.querySelectorAll('[data-branch-controls]'))
    paint(element, controls(ctx));
});

function present(title, content) {
  dialog(title, content);
  const heading = $('#modal-title');
  heading.tabIndex = -1;
  heading.focus({ preventScroll: true });
  $('#modal').scrollTop = 0;
}

function versions(ctx, previous) {
  const { p, picks } = ctx;
  const selected = [...picks.values()];
  if (!selected.length) throw Error('Выберите зависимости.');
  const npm = selected.some((c) => c.source === 'package-lock.json');
  present(
    'Новые версии',
    form(
      'dependency-branch-plan',
      html`
        <small class="break">${p.id} · ${p.repo}</small>
        ${sha(p.branch) ? field('base', 'Ветка с установленным коммитом', previous?.base || '', { required: true, placeholder: 'main', maxLength: 128 }) : html`<small class="break">Ветка · ${p.branch}</small>`}
        <p>Укажите точные версии выше текущих. Сначала покажем изменения без записи в Git.</p>
        ${selected.map(
          (c, index) =>
            html`<div class="grant-row">
              <b class="break">${c.name} · ${c.version}</b><small>${c.source}</small>
              ${field('target' + index, 'Новая версия · ' + c.name, previous?.changes[index].target || '', { required: true, maxLength: 48, placeholder: 'Например, 2.4.1' })}
              ${c.findings
                .filter((f) => f.fixed && f.state !== 'resolved')
                .slice(0, 1)
                .map((f) => html`<small class="break">Исправление по отчёту · ${f.fixed}</small>`)}
            </div>`,
        )}
        ${npm ? toggle('public_npm', 'Разрешаю проверить названия и целевые версии выбранных npm-пакетов через registry.npmjs.org', false) : ''}
        ${explanation}
        <small role="status"></small>
        <div class="actions">${button('close', 'Изменить выбор')}</div>
      `,
      'Показать изменения',
    ),
  );
  plans.set($('[data-form=dependency-branch-plan]'), { ctx, selected, npm });
}
on('dependency-versions', () => versions(current()));
on('dependency-revise', (_, el) => {
  const { ctx, query } = plans.get(el.form);
  versions(ctx, query);
});
onForm('dependency-branch-plan', async (d, f) => {
  const { ctx, selected, npm } = plans.get(f);
  if (ctx !== current() || state.node !== ctx.node) throw Error('Выберите зависимости заново.');
  if (npm && !d.public_npm) throw Error('Для npm разрешите проверку выбранных версий в реестре.');
  const query = {
    id: ctx.data.id,
    release: ctx.data.release,
    artifact: ctx.data.artifact,
    base: d.base?.trim() || ctx.p.branch,
    public_npm: !!d.public_npm,
    changes: selected.map(({ source, name, version }, i) => ({
      source,
      name,
      version,
      target: d['target' + i].trim(),
    })),
  };
  const status = f.querySelector('[role=status]');
  status.textContent = 'Сверяем коммит и готовим сравнение…';
  let review;
  try {
    review = await call('dependency-branch-plan', query, undefined, ctx.node);
  } finally {
    status.textContent = '';
  }
  if (!f.isConnected || ctx !== current() || state.node !== ctx.node) return;
  if (
    review.approval?.repo !== branchURL(ctx.p.repo) ||
    review.artifact !== query.artifact ||
    review.id !== query.id ||
    review.release !== query.release ||
    review.base !== query.base
  )
    throw Error('Источник изменился. Откройте карточку заново.');
  const name = nodeName(state.nodes.find((n) => n.id === ctx.node) || { id: ctx.node });
  const owner = !state.member || state.access?.role === 'owner';
  propose(
    { review, ctx, query, owner, request: requestId() },
    html`<small class="break">Сервер · ${name}</small>`,
  );
});

function guidance(review) {
  const { approval, provider, installation } = review;
  const repo = gitURL(approval.repo);
  if (!repo.startsWith('https://')) throw Error('Нужен адрес Git по HTTPS.');
  const grant = grantLink({ kind: 'git', target: repo, provider, base: installation });
  const suggestions = {
    github: 'Выберите только этот репозиторий и Contents → Read and write.',
    gitlab: 'Выберите токен проекта с правом write_repository.',
    gitea: 'Разрешите запись репозитория и укажите логин владельца токена.',
    forgejo: 'Разрешите запись репозитория и укажите логин владельца токена.',
  };
  let href =
    provider === 'gitlab' ? repo.replace(/\.git$/, '') + '/-/settings/access_tokens' : grant.href;
  if (provider === 'github' && new URL(repo).origin === 'https://github.com') {
    const owner = new URL(repo).pathname.split('/')[1];
    href =
      'https://github.com/settings/personal-access-tokens/new?' +
      new URLSearchParams({
        name: 'Arivo dependencies',
        target_name: owner,
        expires_in: '1',
        contents: 'write',
      });
  }
  return html`<small>
    <a target="_blank" rel="noopener noreferrer" href="${href}"
      >${suggestions[provider] ? 'Создать отдельный токен' : 'Открыть Git-сервер'} ↗</a
    >
    ${suggestions[provider] || 'Выдайте токен с правом записи только этого репозитория.'} Укажите
    короткий срок действия и отзовите токен после записи.</small
  >`;
}

function diff(file) {
  const row = (line) =>
    html`<div class="dependency-diff">
      <small class="break">${line.name}${line.field === '==' ? '' : ' · ' + line.field}</small>
      <code class="break">− ${line.before}</code>
      <code class="break">+ ${line.after}</code>
    </div>`;
  const metadata = (line) => / · (resolved|integrity)$/.test(line.field);
  const more = file.lines.filter(metadata);
  return html`<div class="grant-row">
    <b class="break">${file.path}</b>
    ${file.lines.filter((l) => !metadata(l)).map(row)}
    ${
      more.length
        ? html`<details>
            <summary>Адреса архивов и SHA-512</summary>
            ${more.map(row)}
          </details>`
        : ''
    }
  </div>`;
}

function propose(ticket, header) {
  const { review, owner, row } = ticket;
  const { approval } = review;
  present(
    'Проверьте изменения',
    form(
      'dependency-publish',
      html`
        ${header}
        ${facts([
          ['Инстанс', review.id],
          ['Репозиторий', approval.repo],
          ['Исходная ветка', review.base],
          ['Коммит', review.artifact],
          ['Новая ветка', approval.branch],
        ])}
        ${review.diff.map(diff)}
        <small
          >Показаны только изменяемые значения. Arivo сохранит исходную ветку и работающую версию.
          Внешний CI может запуститься по правилам репозитория.</small
        >
        ${
          owner
            ? html`<b>Доступ на одну запись</b>
                <small
                  >Токен получит выбранный сервер. Панель не сохранит его и не изменит права ключа
                  развёртывания.</small
                >
                ${guidance(review)}
                ${!window.isSecureContext ? html`<small class="warn">Соединение с панелью без шифрования. Для передачи токена используйте HTTPS.</small>` : ''}
                ${field('login', 'Логин Git', review.provider === 'gitlab' ? 'oauth2' : '', { required: true, maxLength: 160 })}
                ${field('token', 'Токен для записи', '', { type: 'password', required: true, maxLength: 8192, autocomplete: 'new-password' })} `
            : html`<small>Токен для записи укажет владелец, когда одобрит запрос.</small>`
        }
        ${toggle('confirm', 'Сверил репозиторий, исходный коммит, файлы и имя новой ветки', false, 'dependency-consent')}
        <small role="status"></small>
        <div class="actions">
          ${row ? button('decide-no', 'Отклонить', { id: row.operation_id }) : button('dependency-revise', 'Изменить версии')}
        </div>
      `,
      owner ? 'Создать ветку' : 'Запросить у владельца',
    ),
  );
  plans.set($('[data-form=dependency-publish]'), ticket);
}

export function reviewDependencyBranch(row, server, after) {
  propose(
    { review: row.summary.git_change, row, owner: true, after },
    html` ${facts([
      ['Запросил', row.actor],
      ['Сервер', server],
    ])}`,
  );
}

function showResult(review, out, canChoose) {
  const { approval } = review;
  if (!out.verified || out.branch !== approval.branch || !sha(out.commit))
    throw Error('Перед повтором проверьте новую ветку в Git.');
  let compare = '';
  if (review.compare) {
    const repo = new URL(gitURL(approval.repo)),
      url = new URL(review.compare);
    if (
      url.protocol === 'https:' &&
      url.origin === repo.origin &&
      !url.username &&
      !url.password &&
      url.pathname.startsWith(repo.pathname.replace(/\.git$/, '') + '/')
    )
      compare = url.href;
  }
  present(
    'Ветка создана',
    html`<div class="col">
      <b class="break">${out.branch}</b>
      <code class="break">${out.commit}</code>
      <p>Работающая версия осталась прежней. Проверьте изменения и результаты CI в репозитории.</p>
      ${!out.base_current ? html`<p class="warn">Исходная ветка уже изменилась. Сверьте изменения в Git перед объединением.</p>` : ''}
      ${compare ? html`<a href="${compare}" rel="noopener noreferrer" target="_blank">${review.provider === 'gitlab' ? 'Открыть создание MR' : 'Открыть создание PR'} ↗</a>` : html`<small>Откройте созданную ветку в Git для проверки и объединения.</small>`}
      ${
        canChoose && out.base_current
          ? html`<small
                >Чтобы развернуть именно эту версию, выберите коммит и подтвердите обновление
                отдельно. Привязка к SHA отключит отслеживание ветки.</small
              >
              <div class="actions">
                ${button('dependency-update', 'Выбрать этот коммит', { id: out.commit })}
              </div>`
          : ''
      }
      <div class="actions end">${button('close', 'Готово', { kind: 'primary' })}</div>
    </div>`,
  );
}

onChange('dependency-consent', (_, input) => {
  if (input.checked) input.form.querySelector('[role=alert]').textContent = '';
});
onForm('dependency-publish', async (d, f) => {
  const { ctx, review, query, owner, request, row, after } = plans.get(f);
  if (!d.confirm) throw Error('Сначала подтвердите репозиторий и изменения.');
  if (!row && (ctx !== current() || state.node !== ctx.node))
    throw Error('Выберите нужный сервер и откройте зависимости заново.');
  const auth = { confirm: true };
  if (owner) {
    auth.write = { login: d.login.trim(), token: d.token };
    f.elements.token.value = '';
  }
  const status = f.querySelector('[role=status]');
  const actions = f.querySelectorAll('button');
  status.textContent = owner ? 'Проверяем основу и создаём ветку…' : 'Отправляем на согласование…';
  actions.forEach((b) => (b.disabled = true));
  try {
    const result = row
      ? await panel('decision', { id: row.operation_id, approve: true, ...auth })
      : await mutate(
          'dependency-branch',
          { ...query, approval: review.approval, ...auth },
          ctx.node,
          { requestId: request },
        );
    if (!f.isConnected) return;
    if (row) {
      after();
      showResult(review, result.result, false);
      return;
    }
    if (ctx !== current() || state.node !== ctx.node) return;
    reset(ctx);
    if (!owner) {
      present('Запрос отправлен', html`<p>Проверьте решение владельца в уведомлениях.</p>`);
      return;
    }
    showResult(review, result, true);
  } catch (error) {
    // Preserve the request ID across a lost HTTP response. A definite rejection
    // can be corrected with a fresh token and must get its own request.
    if (!row && error.apiError) plans.get(f).request = requestId();
    throw error;
  } finally {
    status.textContent = '';
    actions.forEach((b) => (b.disabled = false));
  }
});
