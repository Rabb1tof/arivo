import { searchKey } from './format.js';
import { $, html, paint, icon, stamp, close } from './components.js';
import { state, call, stream } from './client.js';
import { LogSelection, logId, parseLogLine, compareLogRows } from './log-selection.js';
import { downloadDialog } from './downloads.js';

export function pickerHeader(scope) {
  return html`<div class="col tight">
    <div class="spread wrap">
      <b class="break">${scope.name}</b>
      <button type="button" class="btn" id="log-rescan">
        ${icon('rotate', 16)} Сверить состав
      </button>
    </div>
    <div id="log-picker" class="log-picker"></div>
    <div class="spread wrap">
      <label class="row"><input type="checkbox" class="switch" id="log-follow" />Следить</label>
      <small id="log-capacity" role="status"></small>
    </div>
    <div class="warn break" id="log-gaps" role="status"></div>
    <small
      >Только stdout и stderr Docker. Для файлов приложения проверьте его настройки журналирования.
      Последние 250 строк на источник, до 96 КиБ за чтение.</small
    >
  </div>`;
}

export const periodPicker = (scope) =>
  html`<select id="log-duration" aria-label="Интервал журнала">
    ${scope.at ? html`<option value="event">${stamp(scope.at)} ± 1 мин</option>` : ''}
    <option value="900">15 минут</option>
    <option value="3600">1 час</option>
    <option value="21600">6 часов</option>
    <option value="86400">24 часа</option>
  </select>`;

// The old, single-source viewer and this picker share the same toolbar.
// Pending batches and live readers are owned by this one mounted view.
export function selectedJournal(view, scope, sources, node) {
  const choice = new LogSelection(scope.items, sources, scope.logical);
  const readers = new Map(),
    revocations = new Set();
  let active = 0,
    seq = 0,
    paused = false,
    follow = false,
    disposed = false,
    atBottom = true;
  let free = scope.free ?? 4,
    timer,
    polling,
    controller,
    notice = scope.warning || '',
    tail = 250;
  const live = (r) => !disposed && node === state.node && readers.get(logId(r.s)) === r;
  const running = () => [...readers.values()].filter((r) => r.s.running && !r.rejected);
  const groupRows = () => {
    const root = $('#log-picker');
    const opened = new Set([...root.querySelectorAll('details[open]')].map((e) => e.dataset.group));
    const key = document.activeElement?.dataset.pick;
    const picked = choice.selected();
    paint(
      root,
      html`<label class="row"><input type="checkbox" data-pick="all" />Все сервисы</label> ${[
          ...choice.groups.values(),
        ].map(
          (g) =>
            html`<div>
              <label class="row"
                ><input type="checkbox" data-pick="${g.key}" /><span class="break"
                  >${g.name}${g.items.length > 1 ? ' · ' + g.items.length : ''}</span
                ></label
              >
              ${
                g.items.length > 1
                  ? html`<details data-group="${g.key}" ${opened.has(g.key) ? 'open' : ''}>
                      <summary>Реплики</summary>
                      ${g.items.map((s) => html`<label class="row"><input type="checkbox" data-pick="${logId(s)}" data-role="${g.key}" ${choice.has(s) ? 'checked' : ''} /><span class="break">${s.name} · ${logId(s).slice(0, 12)}</span></label>`)}
                    </details>`
                  : ''
              }
            </div>`,
        )}
        ${choice.items.length ? '' : html`<small>Нет доступных источников</small>`}`,
    );
    for (const input of root.querySelectorAll('input')) {
      const k = input.dataset.pick;
      if (!input.dataset.role) {
        const all = k === 'all' ? choice.items : choice.groups.get(k).items;
        const count = k === 'all' ? picked.length : all.filter((s) => choice.has(s)).length;
        input.checked = count > 0 && count === all.length;
        input.indeterminate = count > 0 && count < all.length;
        input.disabled = !all.length;
      }
      if (k === key) input.focus({ preventScroll: true });
    }
  };
  function status() {
    const items = [...readers.values()];
    const count = running().length;
    const watching = items.filter((r) => r.stop).length;
    const loaded = items.filter((r) => r.loaded && !r.rejected).length;
    const save = $('#save-logs');
    if (save) {
      save.disabled = !loaded || items.some((r) => !r.loaded && !r.rejected);
      save.title =
        loaded === items.length
          ? 'Скачать выбранные источники'
          : 'Доступно для выгрузки · ' + loaded + ' из ' + items.length;
    }
    const toggle = $('#log-follow');
    toggle.disabled = !count || $('#log-duration').value === 'event';
    toggle.checked = follow && !toggle.disabled;
    $('#log-capacity').textContent =
      'Работают · ' + count + ' · следим · ' + watching + ' из 4 · свободно при проверке · ' + free;
    const gaps = items
      .filter((r) => r.error || r.partial)
      .map((r) => r.s.name + ' · ' + (r.error || 'показана часть истории'));
    if (count > 4)
      gaps.unshift(
        'История доступна. Для наблюдения выберите не более четырёх работающих контейнеров.',
      );
    $('#log-gaps').textContent = [notice, ...gaps].filter(Boolean).join(' · ');
    $('#live').textContent = !items.length
      ? 'Выберите сервисы'
      : paused || document.hidden
        ? 'Пауза'
        : 'История · ' + loaded + ' из ' + items.length;
  }
  function show() {
    clearTimeout(timer);
    timer = undefined;
    if (disposed || node !== state.node) return;
    const box = $('#log-window');
    const q = searchKey($('#log-search').value),
      level = $('#log-level').value;
    const rows = [...readers.values()].flatMap((r) => r.rows);
    const matches = rows
      .filter((r) => (!level || level === r.level) && (!q || searchKey(r.text).includes(q)))
      .sort(compareLogRows);
    const visible = matches.slice(-1000);
    $('#line-count').textContent = visible.length + ' / ' + rows.length;
    const original = box.scrollTop;
    const first =
      !atBottom &&
      Array.from(box.children).find(
        (e) => e.getBoundingClientRect().bottom >= box.getBoundingClientRect().top,
      );
    const top = first && first.getBoundingClientRect().top;
    paint(
      box,
      html`${visible.map(
        (r) =>
          html`<div class="line" data-seq="${r.seq}">
            <time
              >${r.ts == null ? 'Без времени' : new Date(r.ts).toISOString().replace('T', ' ').replace('Z', ' UTC')}</time
            >
            <b class="level${r.level}">${r.level}</b>
            <span><em>${r.label}</em>${r.text}</span>
          </div>`,
      )}`,
    );
    const anchor = first && box.querySelector('[data-seq="' + first.dataset.seq + '"]');
    box.scrollTop = atBottom
      ? box.scrollHeight
      : original + (anchor ? anchor.getBoundingClientRect().top - top : 0);
    status();
  }
  function cancel(r) {
    r.stop?.();
    r.stop = null;
    r.fragment = '';
  }
  function remove(r) {
    readers.delete(logId(r.s));
    r.abort.abort();
    cancel(r);
    r.rows = [];
  }
  function denied(r) {
    revocations.add(logId(r.s));
    remove(r);
    choice.replace(choice.items.filter((s) => logId(s) !== logId(r.s)));
    if ($('#modal[open] [data-form=download-logs]')) close();
    notice = 'Доступ к одному из источников отозван. Его строки и выгрузка удалены из выбора.';
    groupRows();
    show();
  }
  function remember(r, line) {
    const row = parseLogLine(r.s, line, ++seq);
    if (row.ts != null && row.ts < r.from * 1000) return;
    if (row.ts != null && r.replay?.get(row.raw)) {
      r.replay.set(row.raw, r.replay.get(row.raw) - 1);
      return;
    }
    r.rows.push(row);
    if (r.rows.length > tail) {
      r.rows.splice(0, r.rows.length - tail);
      r.partial = true;
    }
  }
  function replay(r) {
    r.replay = new Map();
    for (const row of r.rows)
      if (row.ts != null) r.replay.set(row.raw, (r.replay.get(row.raw) || 0) + 1);
  }
  function streams() {
    const targets = running();
    const enabled =
      follow &&
      !paused &&
      !document.hidden &&
      targets.length <= 4 &&
      $('#log-duration').value !== 'event';
    for (const r of readers.values()) {
      if (!enabled || !r.s.running || r.rejected) {
        cancel(r);
        continue;
      }
      if (!r.loaded || r.stop || r.ended) continue;
      replay(r);
      r.stop = stream(
        'logs/' + encodeURIComponent(r.s.id) + '?container=' + logId(r.s),
        (frame) => {
          if (!live(r) || !r.stop) return;
          if (frame.end) {
            if (r.fragment) remember(r, r.fragment);
            cancel(r);
            r.ended = true;
            r.error = frame.error || 'Поток остановлен. Сверьте состав.';
            show();
            return;
          }
          if (frame.gap) {
            r.partial = true;
            r.fragment = '';
          }
          const lines = (r.fragment + (frame.text || '')).split('\n');
          r.fragment = lines.pop().slice(0, 8192);
          for (const l of lines) remember(r, l);
          if (!timer) timer = setTimeout(show, 200);
        },
        (error) => {
          if (!live(r)) return;
          if ([401, 403].includes(error.status)) return denied(r);
          r.error = error.message;
          r.partial = true;
          r.fragment = '';
          replay(r);
          if (error.status && error.status < 500) {
            cancel(r);
            r.ended = true;
          }
          status();
        },
        node,
      );
    }
    status();
  }
  async function load(r) {
    active++;
    r.loading = true;
    const period = $('#log-duration').value;
    try {
      const data = await call(
        'service-log-read',
        {
          id: r.s.id,
          container: logId(r.s),
          period: period === 'event' ? 900 : Number(period),
          ...(period === 'event' ? { at: scope.at } : {}),
        },
        r.abort.signal,
        node,
      );
      if (!live(r)) return;
      if (!Array.isArray(data.lines)) throw Error('Обновите агент для чтения истории.');
      r.from = data.from;
      r.partial = !!data.partial;
      free = data.free ?? free;
      for (const line of data.lines) remember(r, line);
      r.loaded = true;
    } catch (error) {
      if (!live(r)) return;
      if ([401, 403].includes(error.status)) {
        denied(r);
        return;
      }
      r.rejected = true;
      r.error = error.message;
    } finally {
      active--;
      if (live(r)) {
        streams();
        show();
      }
      pump();
    }
  }
  function pump() {
    if (disposed) return;
    for (const r of readers.values()) {
      if (active >= 3) break;
      if (!r.loading && !r.rejected) void load(r);
    }
  }
  function sync(force = false) {
    const picked = choice.selected();
    if (!picked.length) follow = false;
    const ids = new Set(picked.map(logId));
    tail = Math.max(1, Math.min(1500, Math.floor(6000 / Math.max(1, picked.length))));
    for (const [key, r] of readers)
      if (force || !ids.has(key)) {
        if ($('#modal[open] [data-form=download-logs]')) close();
        remove(r);
      }
    for (const s of picked) {
      const key = logId(s);
      if (!readers.has(key))
        readers.set(key, { s, abort: new AbortController(), rows: [], fragment: '' });
      const r = readers.get(key);
      if (r.s.running !== s.running) r.ended = false;
      r.s = s;
      if (r.rows.length > tail) {
        r.rows = r.rows.slice(-tail);
        r.partial = true;
      }
    }
    groupRows();
    streams();
    show();
    pump();
  }
  async function reconcile(manual = false) {
    if (disposed || document.hidden || controller) return;
    controller = new AbortController();
    try {
      const latest = await scope.refresh(controller.signal);
      if (disposed || state.node !== node) return;
      if (manual) revocations.clear();
      latest.items = latest.items.filter((s) => !revocations.has(logId(s)));
      const prior = choice.selected();
      const changed = prior.some((old) => !latest.items.some((s) => logId(s) === logId(old)));
      notice = changed
        ? 'Состав изменился. Для нового ID нужна сверка. Выбор целого сервиса следует за его репликами.'
        : latest.warning || '';
      free = latest.free ?? free;
      const same =
        choice.items.length === latest.items.length &&
        latest.items.every(
          (s, i) =>
            logId(s) === logId(choice.items[i]) &&
            s.id === choice.items[i].id &&
            s.running === choice.items[i].running,
        );
      if (!manual && same) {
        status();
        return;
      }
      choice.replace(latest.items);
      for (const r of readers.values()) if (r.rejected || r.ended) remove(r);
      sync();
    } catch (e) {
      if (disposed) return;
      if ([401, 403].includes(e.status)) {
        choice.replace([]);
        if ($('#modal[open] [data-form=download-logs]')) close();
      }
      notice = 'Не удалось сверить состав. ' + e.message;
      sync();
    } finally {
      controller = null;
    }
  }
  function visibility() {
    streams();
    if (!document.hidden) void reconcile();
  }
  return {
    view,
    mount() {
      const box = $('#log-window');
      box.classList.add('projectJournal');
      box.onscroll = () => {
        atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 30;
      };
      $('#log-picker').onchange = (e) => {
        const { pick, role } = e.target.dataset;
        if (pick === 'all') choice.all(e.target.checked);
        else choice.toggle(role || pick, role ? pick : null);
        sync();
      };
      $('#log-rescan').onclick = () => reconcile(true);
      $('#log-follow').onchange = (e) => {
        follow = e.target.checked;
        streams();
      };
      $('#log-duration').onchange = () => sync(true);
      $('#log-search').oninput = show;
      $('#log-level').onchange = show;
      $('#pauseBtn').onclick = (e) => {
        paused = !paused;
        paint(
          e.currentTarget,
          html`${icon(paused ? 'play' : 'pause', 16)}${paused ? 'Продолжить' : 'Пауза'}`,
        );
        clearTimeout(timer);
        timer = undefined;
        streams();
      };
      $('#bottom').onclick = () => {
        atBottom = true;
        box.scrollTop = box.scrollHeight;
      };
      if ($('#save-logs'))
        $('#save-logs').onclick = () => {
          const selected = choice.selected().filter((s) => readers.get(logId(s))?.loaded);
          if (selected.length)
            downloadDialog(
              selected.map((s) => s.id),
              '',
              node,
              Object.fromEntries(selected.map((s) => [s.id, logId(s)])),
            );
        };
      document.addEventListener('visibilitychange', visibility);
      polling = setInterval(reconcile, 30000);
      sync();
    },
    dispose() {
      disposed = true;
      clearTimeout(timer);
      clearInterval(polling);
      controller?.abort();
      document.removeEventListener('visibilitychange', visibility);
      for (const r of readers.values()) remove(r);
    },
  };
}
