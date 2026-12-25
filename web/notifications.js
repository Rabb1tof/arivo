import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  icon,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  stamp,
  tabs,
  status,
  help,
} from './components.js';
import { state, panel, refresh, go } from './client.js';
import { periods } from './charts.js';

const names = { telegram: 'Telegram', discord: 'Discord', mail: 'Почта', webhook: 'Webhook' };
const visuals = {
  telegram: ['telegram', 'blue'],
  discord: ['discord', 'violet'],
  mail: ['mail', 'gold'],
  webhook: ['hook', 'green'],
};
const topics = { urgent: 'Срочные', load: 'Нагрузка', deploy: 'Деплой', summary: 'Сводка' };
const channelHelp = {
  telegram:
    'Укажите токен бота и ID личного чата. Отправьте /start для входа в меню. В /nodes есть общая сводка и выбор сервера. Команды доступны только для чтения. Команда /start открывает новое меню даже после очистки чата. Кнопки обновляют текущее сообщение. Оповещения приходят отдельно.',
  discord:
    'Подключите вебхук текстового канала Discord. Arivo ждёт подтверждения отправки. Упоминания отключены.',
  mail: 'Письма отправляются через SMTP с TLS на порту 465 или STARTTLS на 587.',
  webhook: 'Укажите HTTPS-адрес. Arivo отправит JSON с полями source, ts и message.',
};
const links = () =>
  tabs(
    'Интеграции',
    [
      ['integrations', 'Подключения'],
      ['deliveries', 'Журнал доставки'],
    ],
    state.route,
  );
const pad = (v) => String(v).padStart(2, '0');
let channels;
export async function integrations(signal) {
  const res = await panel('channels', { node: state.node }, signal);
  channels = res.channels;
  return {
    view: html`${links()}
      <section>
        ${heading('Каналы', html`<small>Подключено · ${Object.keys(channels).length} из 4</small>`)}
        <div class="connectorgrid">
          ${Object.entries(names).map(([id, name]) => {
            const enabled = channels[id]?.enabled;
            return html`<article class="card pad channel">
              <div class="spread wrap">
                <div class="row">
                  ${badge(...visuals[id])}
                  <h2>${name}</h2>
                  ${help(channelHelp[id])}
                </div>
                ${status(enabled, 'Подключён', 'Отключён')}
              </div>
              <div class="actions">
                ${button('channel', enabled ? 'Настроить' : 'Подключить', { id, symbol: enabled ? 'settings' : 'plus' })}
                ${enabled ? button('test-channel', 'Отправить тест', { id, symbol: 'check' }) : ''}
              </div>
            </article>`;
          })}
        </div>
      </section>
      <div class="card pad spread wrap">
        <h2>Правила для ${state.snapshot?.host?.name}</h2>
        ${primary('go', 'Оповещения', 'alerts', 'alerts')}
      </div>`,
  };
}
on('channel', (id) => {
  const c = channels[id] || {};
  dialog(
    names[id],
    form(
      'channel',
      html`
        ${id === 'telegram' ? field('address', 'ID личного чата', c.address, { required: true, placeholder: 'Числовой ID' }) : ''}
        ${
          id === 'mail'
            ? html` <div class="grid2">
                  ${field('server', 'SMTP-сервер', c.server, { required: true })}${select(
                    'port',
                    'Порт',
                    [
                      [465, '465 · TLS'],
                      [587, '587 · STARTTLS'],
                    ],
                    c.port || 465,
                  )}
                </div>
                ${field('user', 'Логин', c.user, { required: true })}
                ${field('from', 'Отправитель', c.from, { type: 'email', required: true })}
                ${field('address', 'Получатель', c.address, { type: 'email', required: true })}`
            : ''
        }
        ${field('secret', { telegram: 'Токен бота', mail: 'Пароль', discord: 'URL вебхука', webhook: 'HTTPS-адрес' }[id], '', { type: 'password', maxLength: 2048, autocomplete: 'new-password', required: !c.has_secret, placeholder: c.has_secret ? 'Оставьте пустым, чтобы сохранить' : '' })}
        ${
          id === 'telegram'
            ? html`<div class="col telegram-settings">
                <div class="col">
                  ${toggle('delete_commands', 'Удалять команды после ответа', c.delete_commands !== false)}
                  <small
                    >Только распознанные команды в личном чате. Сообщения с дополнительным текстом
                    сохраняются.</small
                  >
                </div>
                <div class="col">
                  ${toggle('charts', 'Карточка сервера и графики', !!c.charts)}
                  <small
                    >Обложка в /start и графики нагрузки. Период для просмотра можно менять кнопками
                    под графиком. Это не меняет расписание сводок.</small
                  >
                </div>
              </div>`
            : ''
        }
        ${
          id === 'discord'
            ? html`<div class="col telegram-settings">
                <div class="col">
                  ${toggle('charts', 'Карточка сервера и графики', !!c.charts)}<small
                    >Тест отправляет карточку сервера, а ежедневный отчёт — график CPU, памяти и
                    диска.</small
                  >
                </div>
              </div>`
            : ''
        }
        ${
          ['telegram', 'discord'].includes(id)
            ? html`<div class="col">
                ${select(
                  'chart_hours',
                  id === 'telegram' ? 'Период графиков по умолчанию' : 'Период графика в сводке',
                  periods.map(([seconds, title]) => [seconds / 3600, title]),
                  c.chart_hours || 6,
                )}
                <small
                  >Применяется к сводкам по всем серверам. Если измерений недостаточно, придёт
                  текст.</small
                >
              </div>`
            : ''
        }
        ${c.enabled ? html`<div>${button('disconnect', 'Отключить', { kind: 'danger', id })}</div>` : ''}
      `,
      c.enabled ? 'Сохранить' : 'Подключить',
      id,
    ),
  );
});
onForm('channel', async (data, f, channel) => {
  const config = { ...data, enabled: true, port: Number(data.port || 0) };
  if (channel === 'telegram') {
    config.delete_commands = f.elements.delete_commands.checked;
  }
  if (channel === 'telegram' || channel === 'discord') {
    config.charts = f.elements.charts.checked;
    config.chart_hours = Number(data.chart_hours);
  }
  await panel('channel-set', { channel, config });
  close();
  refresh();
});
on('disconnect', (channel) =>
  confirmAction(
    'Отключить ' + names[channel] + '?',
    'Канал будет удалён из правил всех серверов. Запланированные отправки будут отменены.',
    'Отключить',
    async () => {
      await panel('channel-set', { channel, config: { enabled: false } });
      refresh();
    },
  ),
);
on('test-channel', (channel) =>
  confirmAction(
    'Отправить тест в ' + names[channel] + '?',
    'Получателю придёт сообщение «Arivo · Проверка подключения».',
    'Отправить',
    async () => {
      await panel('test-channel', { channel, node: state.node });
      go('deliveries');
    },
  ),
);
export async function deliveries(signal) {
  const items = await panel('deliveries', {}, signal);
  const labels = {
    waiting: 'В очереди',
    sent: 'Отправлено',
    failed: 'Ошибка',
    cancelled: 'Отменено',
  };
  return {
    view: html`${links()}${card(
      'Последние отправки',
      items.length
        ? html`<div>
            ${items.map(
              (item) =>
                html`<div class="deliveryrow">
                  ${badge(...visuals[item.channel])}
                  <div class="grow break">
                    ${
                      item.message.includes('\n')
                        ? html`<details class="delivery-body">
                            <summary>
                              <b>${names[item.channel]}</b> · ${item.message.split('\n')[0]}
                            </summary>
                            <div>${item.message.slice(item.message.indexOf('\n') + 1).trim()}</div>
                          </details>`
                        : html`<b>${names[item.channel]}</b> · ${item.message}`
                    }
                    <div class="subtle">${stamp(item.ts)} · попыток ${item.tries}</div>
                  </div>
                  <span
                    class="${item.state === 'sent' ? 'good' : item.state === 'failed' ? 'bad' : 'muted'}"
                    >${labels[item.state]}</span
                  >
                  ${item.state === 'failed' ? button('retry-delivery', 'Повторить', { id: item.channel + ':' + item.id }) : ''}
                </div>`,
            )}
          </div>`
        : empty('История отправок пуста.'),
      button('retry', 'Обновить', { symbol: 'rotate' }),
    )}`,
  };
}
on('retry-delivery', async (key) => {
  const [channel, id] = key.split(':');
  await panel('retry-delivery', { id: Number(id), channel });
  refresh();
});
export async function alerts(signal) {
  const { channels, rules: r } = await panel('channels', { node: state.node }, signal);
  const active = Object.keys(channels);
  const thresholds = ['CPU', 'ОЗУ', 'Диск'].map((name, i) =>
    field('value-' + i, name + ', %', r.thresholds[i], {
      type: 'number',
      min: 0,
      max: 100,
      required: true,
    }),
  );
  const route = ([topic, label]) =>
    html`<section class="col routeLine">
      <h3>${label}</h3>
      <div class="row wrap">
        ${active.map((k) => toggle(topic + '-' + k, names[k], (r.routes[topic] || []).includes(k), topic === 'summary' ? 'summary-route' : ''))}
      </div>
    </section>`;
  return {
    view: html`${heading(state.snapshot?.host.name || 'Узел', button('go', 'Интеграции', { id: 'integrations', symbol: 'integrations' }))}
    ${form(
      'rules',
      html`<div class="split setup">
        <div class="col">
          ${card(
            'Пороги нагрузки',
            html`<div class="grid2">
                ${thresholds}
                ${field('minutes', 'Длительность, мин', r.minutes, { type: 'number', min: 1, max: 1440, required: true })}
              </div>
              ${field('traffic_gb', 'Лимит трафика за месяц, ГБ', r.traffic_gb, { type: 'number', min: 0, max: 1000000 })} `,
            '',
            'Укажите 0, чтобы отключить порог. При восстановлении придёт одно уведомление.',
          )}
          ${card(
            'Ежедневная сводка',
            html`${toggle('daily', 'Отправлять по расписанию', r.daily, 'daily-toggle')}
              <small id="summary-reason"
                >${active.length ? 'Выберите получателя в разделе «Сводка».' : 'Сначала подключите канал в разделе «Интеграции».'}</small
              >
              ${field('at', 'Время · МСК', pad(r.hour) + ':' + pad(r.minute), { type: 'time', required: true })}`,
          )}
        </div>
        ${card('Получатели', active.length ? html`<div>${Object.entries(topics).map(route)}</div>` : empty('Подключите первый канал уведомлений.', button('go', 'Подключить', { id: 'integrations', symbol: 'plus' })))}
      </div>`,
      'Сохранить правила',
    )}`,
    mount: syncSchedule,
  };
}
function syncSchedule() {
  const form = $('[data-form=rules]');
  const enabled = !!form.querySelector('[data-change=summary-route]:checked');
  const toggle = form.elements.daily;
  toggle.disabled = !enabled;
  if (!enabled) toggle.checked = false;
  form.elements.at.disabled = !toggle.checked;
  $('#summary-reason').hidden = enabled;
}
onChange('summary-route', syncSchedule);
onChange('daily-toggle', syncSchedule);
onForm('rules', async (data, f) => {
  const [hour, minute] = f.elements.at.value.split(':').map(Number);
  const routes = Object.fromEntries(
    Object.keys(topics).map((t) => [t, Object.keys(names).filter((k) => data[t + '-' + k])]),
  );
  await panel('rules-set', {
    node: state.node,
    rules: {
      routes,
      thresholds: [0, 1, 2].map((i) => Number(data['value-' + i])),
      minutes: Number(data.minutes),
      traffic_gb: Number(data.traffic_gb),
      daily: !!data.daily,
      hour,
      minute,
    },
  });
  toast('Правила сохранены');
});
