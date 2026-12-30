import { relativeTime } from './format.js';
import {
  $,
  html,
  paint,
  field,
  button,
  primary,
  select,
  form,
  heading,
  card,
  stamp,
  empty,
  toggle,
  on,
  onChange,
  onForm,
  dialog,
  close,
  toast,
} from './components.js';
import { state, call, mutate, refresh, go } from './client.js';
import { nodeName } from './targets.js';
import { branchPicker } from './dependency-branch.js';
import { openDependencyUpdate, updateAction } from './dependency-update.js';

const labels = {
  attention: 'Требуют внимания',
  vendor: 'Исправление поставщика',
  review: 'Сверить вручную',
  ended: 'Поддержка завершена',
  unknown: 'Нет данных',
  available: 'Обычное обновление',
  resolved: 'Исправление учтено',
  supported: 'Срок поддержки известен',
  deferred: 'Отложены',
};
const trust = {
  vendor: 'Данные поставщика',
  package: 'Метаданные пакетов',
  report: 'Сведения из отчёта',
  conflict: 'Отчёты расходятся',
  review: 'Нужно подтверждение',
  unknown: 'Нет подтверждения',
};
const levels = { critical: 'Критическая', high: 'Высокая', medium: 'Средняя', low: 'Низкая' };
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 14) || 'Без идентификатора';
const hashes = new WeakMap();

export async function dependencies(top, p, signal) {
  const initial = await call('dependencies', { id: p.id }, signal);
  if (initial.release !== p.runtime.release)
    throw Error('Релиз сменился во время проверки. Обновите карточку.');
  const title = (row) => row.label + ' · ' + short(row.artifact) + ' · ' + row.count;
  let current = initial;
  let generation = 0;
  function draw(data) {
    current = data;
    const picker = branchPicker(p, data, draw);
    paint(
      '#dependency-list',
      html`<div class="col">
        <small class="break">${data.artifact}</small>
        ${data.warnings.map((w) => html`<small class="warn">${w}</small>`)}
        ${
          data.reported
            ? html`
                <small>${data.files.join(' · ')} · ${stamp(data.checked)}</small>
                <div class="spread wrap">
                  <span role="status">Найдено · ${data.total}</span>${picker.start}
                </div>
                ${picker.info}
                ${data.items.map(
                  (c, index) =>
                    html`<div class="grant-row">
                      ${picker.row(c, index)}
                      <small>${c.ecosystem} · ${c.source}</small>
                      ${c.findings.map((f) => html`<small class="break ${f.state === 'resolved' ? '' : 'warn'}">${f.code} · ${labels[f.state]} · ${f.fixed ? 'Исправление в ' + f.fixed : 'Версия исправления неизвестна'}</small>`)}
                    </div>`,
                )}
                ${pager('dependency-page', data)} ${picker.footer}
              `
            : empty(
                'Для этой сборки нет отчёта. Загрузите SBOM из CI или разверните проект из Git с lock-файлом.',
              )
        }
      </div>`,
    );
  }
  async function load(offset = 0) {
    const f = $('[data-form=dependency-filter]');
    const ticket = ++generation;
    const reply = await call(
      'dependencies',
      {
        id: p.id,
        artifact: f.elements.artifact.value,
        query: f.elements.query.value.trim(),
        offset,
      },
      signal,
    );
    if (f.isConnected && ticket === generation) {
      if (reply.release !== initial.release) return refresh();
      draw(reply);
    }
  }
  return {
    view: html`${top}
      <div id="dependency-view">
        ${card(
          'Зависимости · ' + p.id,
          html`<div class="col">
            ${form(
              'dependency-filter',
              html`<div class="grid2">
                ${select(
                  'artifact',
                  'Сборка',
                  initial.artifacts.map((row) => [row.artifact, title(row)]),
                  initial.artifact,
                  'dependency-filter',
                )}
                ${field('query', 'Поиск компонента', '', { type: 'search', maxLength: 100, placeholder: 'Название библиотеки' })}
              </div>`,
              'Найти',
            )}
            <div class="actions">
              ${updateAction(p)}
              ${initial.artifact ? button('dependency-add', 'Загрузить отчёт', { symbol: 'plus' }) : ''}
              ${initial.has_git ? button('dependency-pr', 'Найти PR и MR', { symbol: 'branch' }) : ''}
              ${button('insights-open', 'Безопасность', { symbol: 'security' })}
            </div>
            <div id="dependency-links"></div>
            <div id="dependency-list"></div>
          </div>`,
        )}
      </div>`,
    mount() {
      draw(initial);
      hashes.set($('#dependency-view'), { load, p, current: () => current });
    },
  };
}
function pager(key, data) {
  if (data.total <= 100) return '';
  return html`<div class="actions">
    ${button(key, 'Назад', { id: Math.max(0, data.offset - 100), disabled: !data.offset })}
    <small>${data.offset + 1}–${Math.min(data.total, data.offset + 100)} из ${data.total}</small>
    ${button(key, 'Далее', { id: data.offset + 100, disabled: data.offset + 100 >= data.total })}
  </div>`;
}
const deps = () => hashes.get($('#dependency-view'));
onForm('dependency-filter', () => deps().load());
onChange('dependency-filter', () => deps().load());
on('dependency-page', (i) => deps().load(Number(i)));
on('dependency-open', (id) => go('dependencies', id));
on('dependency-update', (commit) => {
  const page = deps();
  if (!page || (commit && (!page.p.repo || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(commit))))
    throw Error('Для обновления откройте зависимости выбранного проекта и проверьте коммит.');
  openDependencyUpdate(page.p, commit || '');
});
on('dependency-add', () => {
  const data = deps().current();
  dialog(
    'Отчёт состава',
    form(
      'attach-components',
      html` <small>Целевая сборка · ${data.id}</small><code class="break">${data.artifact}</code>
        <p>Подойдут CycloneDX JSON, SPDX 2 JSON, Trivy JSON и arivo.ci.v1. Размер до 640 КиБ.</p>
        <label class="field"
          >Отчёт из CI<input required name="file" type="file" accept=".json,application/json"
        /></label>
        ${toggle('confirm', 'Сверил коммит или digest отчёта с выбранной сборкой', false)}
        <small>Новый отчёт заменит загруженный ранее для этой сборки.</small>`,
      'Загрузить',
    ),
  );
  hashes.set($('[data-form=attach-components]'), data);
});
onForm('attach-components', async (d, f) => {
  const data = hashes.get(f);
  if (!d.confirm) throw Error('Сначала подтвердите соответствие сборки.');
  if (!d.file || d.file.size > 640 * 1024) throw Error('Выберите файл JSON до 640 КиБ.');
  let report;
  try {
    report = JSON.parse(await d.file.text());
  } catch {
    throw Error('Файл не является отчётом в формате JSON.');
  }
  if (!f.isConnected) return;
  const result = await mutate('dependency-attach', {
    id: data.id,
    artifact: data.artifact,
    release: data.release,
    document: report,
    confirm: true,
  });
  if (f.isConnected) {
    close();
    await deps().load();
  }
  toast('Компонентов в отчёте · ' + result.count);
});
on('dependency-pr', async (_, b) => {
  const { p } = deps();
  const data = await mutate('dependency-requests', { id: p.id });
  if (!b.isConnected) return;
  const valid = data.items.filter((r) => {
    try {
      const u = new URL(r.link);
      return (
        u.origin === new URL(p.repo).origin &&
        u.protocol === 'https:' &&
        !u.username &&
        !u.password &&
        !u.search &&
        !u.hash
      );
    } catch {
      return false;
    }
  });
  paint(
    '#dependency-links',
    html`<div class="col">
      <b>Открытые предложения обновлений</b>
      ${valid.length ? valid.map((r) => html`<a class="break" href="${r.link}" target="_blank" rel="noopener noreferrer">${r.author} #${r.number} · ${r.branch || 'Открыть изменение'}</a>`) : html`<small>Открытые предложения для этой ветки не найдены.</small>`}
      ${data.limited ? html`<small>Проверены первые 100 предложений.</small>` : ''}
    </div>`,
  );
});

function line(r) {
  const needs = ['vendor', 'review', 'ended'].includes(r.status);
  return html`<article class="grant-row">
    <div class="spread wrap">
      <b class="break">${r.name} · ${r.version || short(r.artifact)}</b>
      <span class="${needs ? 'warn' : ''}">${labels[r.status]}</span>
    </div>
    <small class="break"
      >${r.code} · ${r.source} · ${trust[r.confidence] || 'Нет подтверждения'}</small
    >
    ${r.fixed ? html`<span class="break">${r.status === 'available' ? 'Предложена версия' : 'Версия с исправлением'} · ${r.fixed}${r.held ? ' · удерживается' : ''}</span>` : ''}
    ${r.until ? html`<span>Стандартная поддержка до ${r.until}</span><small>Расширенные подписки и исключения отдельных пакетов учитываются поставщиком отдельно.</small>` : ''}
    ${levels[r.severity] ? html`<small>Важность по отчёту · ${levels[r.severity]}</small>` : ''}
    ${r.deferred ? html`<small class="break">Отложено до ${stamp(r.deferred.until)} · ${r.deferred.reason}</small>` : ''}
    <div class="actions">
      ${r.instances.map((id) => button('dependency-open', id, { id }))}
      ${r.deferred ? button('advisory-resume', 'Вернуть', { id: r.key }) : needs ? button('advisory-mute', 'Отложить', { id: r.key }) : ''}
    </div>
  </article>`;
}
const securityScans = new Set();
function sourceState(report) {
  const checks = report.instance_checks || [];
  const stopped = checks.filter((c) => c.stopped),
    unavailable = checks.filter((c) => !c.stopped && c.unavailable);
  const server = report.vendor || 'Поставщик';
  const local = report.vendor_state === 'local';
  const message =
    report.vendor_state === 'checked'
      ? server +
        ' · получены бюллетени для ' +
        (report.series || 'этой системы') +
        ' · записей ' +
        report.notices
      : report.vendor_state === 'unsupported'
        ? 'Для этой ОС используются данные пакетного менеджера.'
        : local
          ? 'Использованы локальные данные. Запрос бюллетеней выключен для этой проверки.'
          : '';
  const warnings = report.warnings
    .filter((w) => !w.startsWith('Срок относится'))
    .map((w) =>
      w.startsWith('Инстансов без ответа')
        ? 'Состав части инстансов не удалось проверить. Повторите проверку, чтобы увидеть названия.'
        : w,
    );
  return html`<div class="col" data-security-sources>
    ${message ? html`<small>${message}</small>` : ''}
    ${report.vendor_error ? html`<div class="warn" role="status">${report.vendor_error}</div>` : ''}
    ${warnings.map((w) => html`<small class="warn">${w}</small>`)}
    ${
      unavailable.length
        ? html`<div class="col">
            <b class="warn">Не удалось прочитать состав · ${unavailable.length}</b>
            <small
              >Это не проверка доступности. Откройте карточку инстанса и проверьте данные
              сборки.</small
            >
            <div class="actions">
              ${unavailable.map((row) => button('project', row.id, { id: row.id }))}
            </div>
          </div>`
        : ''
    }
    ${
      stopped.length
        ? html`<div class="spread wrap">
            <div>
              <b>Остановлены · ${stopped.length}</b>
              <p>Проверяются сохранённые сведения о сборках. Приложения не запускались.</p>
            </div>
            <div class="actions">
              ${stopped.map((row) => button('project', row.id + (row.unavailable ? ' · нет состава' : ''), { id: row.id }))}
            </div>
          </div>`
        : ''
    }
  </div>`;
}
const currentScan = () => securityScans.has(state.node);
function scanActivity() {
  const el = $('#advisory-activity');
  const button = $('[data-action=advisory-scan]');
  if (!el || !button) return;
  button.disabled = currentScan();
  el.hidden = !currentScan();
}
export async function advisories(signal) {
  const data = await call('advisories', {}, signal);
  let ticket = 0;
  function draw(r) {
    paint(
      '#advisory-list',
      html`<div class="col">
        <small role="status"
          >Найдено · ${r.total} · требуют внимания
          ${(r.totals.vendor || 0) + (r.totals.review || 0) + (r.totals.ended || 0)} · отложено
          ${r.totals.deferred || 0}</small
        >
        ${r.items.length ? r.items.map(line) : empty(r.checked ? 'Подходящих записей нет. Измените фильтр или проверьте наличие отчётов.' : 'Проверка ещё не проводилась. Начните со сведений системы и отчётов приложений.')}
        ${pager('advisory-page', r)}
      </div>`,
    );
  }
  async function load(offset = 0) {
    const f = $('[data-form=advisory-filter]');
    const id = ++ticket;
    const reply = await call(
      'advisories',
      { ...Object.fromEntries(new FormData(f)), offset },
      signal,
    );
    if (id === ticket && f.isConnected) draw(reply);
  }
  return {
    view: html`<div id="advisory-view" class="col">
      ${heading('Безопасность · ' + nodeName(state.nodes.find((n) => n.id === state.node) || { id: state.node }), button('go', 'К обновлениям', { id: 'updates' }))}
      ${card(
        'Исправления и поддержка',
        html`<div class="col">
          <p>${data.checked ? 'Проверено ' + stamp(data.checked) : 'Нет свежей проверки'}</p>
          <div class="actions">
            ${primary('advisory-scan', 'Проверить', 'rotate')}${button('os-updates', 'Системные пакеты')}
          </div>
          <small
            >Для Ubuntu и Debian можно получить последние бюллетени поставщика. Список пакетов
            сервера останется на вашем узле. Отчёт CI требует сверки с текущей сборкой.</small
          >
          <div id="advisory-activity" class="row" role="status" hidden>
            <i class="task-ring" aria-hidden="true"></i>Проверяем пакеты и сборки на сервере…
          </div>
          ${sourceState(data)}
          ${form(
            'advisory-filter',
            html`<div class="grid2">
              ${select('status', 'Показать', [['', 'Все сведения'], ...Object.entries(labels)], '', 'advisory-filter')}
              ${field('query', 'Поиск', '', { type: 'search', maxLength: 100, placeholder: 'Компонент или номер бюллетеня' })}
            </div>`,
            'Найти',
          )}
          <div id="advisory-list"></div>
        </div>`,
      )}
    </div>`,
    mount() {
      draw(data);
      hashes.set($('#advisory-view'), load);
      scanActivity();
    },
  };
}
const reload = (offset = 0) => hashes.get($('#advisory-view'))(offset);
on('insights-open', () => go('updates', 'security'));
on('advisory-page', (i) => reload(Number(i)));
onForm('advisory-filter', () => reload());
onChange('advisory-filter', () => reload());
on('advisory-scan', () =>
  dialog(
    'Проверить сведения',
    form(
      'advisory-check',
      html`<p>
          Сопоставим установленные версии, сведения пакетного менеджера и привязанные к ним отчёты
          CI.
        </p>
        ${toggle('vendor', 'Запросить последние бюллетени Ubuntu или Debian', false)}
        <small>При проблемах со связью останется локальная проверка. Ничего не установится.</small
        ><span role="status"></span>`,
      'Начать проверку',
    ),
  ),
);
onForm('advisory-check', async (d, f) => {
  const node = state.node;
  if (securityScans.has(node)) return;
  securityScans.add(node);
  scanActivity();
  const status = f.querySelector('[role=status]'),
    submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  paint(
    status,
    html`<span class="row"
      ><i class="task-ring" aria-hidden="true"></i
      >${d.vendor ? 'Читаем бюллетени и сверяем пакеты…' : 'Сверяем пакеты и данные сборок…'}</span
    >`,
  );
  let response;
  try {
    response = await mutate('advisory-check', { vendor: !!d.vendor }, node);
  } finally {
    securityScans.delete(node);
    if (submit.isConnected) {
      submit.disabled = false;
      status.textContent = '';
    }
    if (state.node === node) scanActivity();
  }
  if (f.isConnected) close();
  if (state.node === node && state.route === 'updates' && state.id === 'security') {
    if (!$('#modal').open) refresh();
    toast(
      response.vendor_state === 'unavailable'
        ? 'Проверка завершена частично. Бюллетени недоступны.'
        : 'Проверка завершена · записей ' + response.count,
    );
  }
});
on('advisory-mute', (key) =>
  dialog(
    'Отложить предупреждение',
    form(
      'advisory-delay',
      html` ${select(
          'days',
          'Когда вернуть',
          [
            [1, 'Завтра'],
            [7, 'Через неделю'],
            [30, relativeTime(30, 'day')],
          ],
          7,
        )}
        ${field('reason', 'Причина', '', { required: true, maxLength: 220, placeholder: 'Ожидаем согласованное окно' })}
        <small
          >Причина видна пользователям с доступом к этому разделу. Не вставляйте секреты.</small
        >`,
      'Отложить',
      key,
    ),
  ),
);
onForm('advisory-delay', async (d, _, key) => {
  await mutate('advisory-defer', {
    key,
    reason: d.reason,
    until: Math.floor(Date.now() / 1000) + Number(d.days) * 86400,
  });
  close();
  await reload();
});
on('advisory-resume', async (key) => {
  await mutate('advisory-defer', { key, resume: true });
  await reload();
});
