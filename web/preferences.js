import {
  html,
  form,
  field,
  on,
  onForm,
  button,
  card,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  segmented,
} from './components.js';
import { state, panel, call, mutate, refresh } from './client.js';
import { zoneForm } from './domains.js';

const labels = {
  local: 'Только через SSH',
  private: 'Частная сеть',
  direct: 'Прямой HTTPS',
  domain: 'По домену',
};
export async function serverSettings(signal) {
  const [addr, storage] = await Promise.all([
    panel('access', {}, signal),
    call('storage', {}, signal),
  ]);
  const actions = html`<div class="actions">
    ${Object.entries(labels)
      .filter(([id]) => id !== 'domain' && (id === 'local' ? addr.local_port : addr.tls))
      .map(([id, label]) =>
        button('access-mode', label, { id, kind: addr.mode === id ? 'selected' : '' }),
      )}
  </div>`;
  const pending = addr.pending
    ? html`<div class="col">
        <p>
          Проверьте вход на
          <a href="https://${addr.pending}/#settings" target="_blank" rel="noopener noreferrer"
            >${addr.pending}</a
          >. До подтверждения сохранится прежний адрес.
        </p>
        <div class="actions">
          ${location.hostname === addr.pending ? button('access-confirm', 'Подтвердить новый адрес', { kind: 'primary' }) : ''}
          ${button('access-mode', 'Отменить смену', { id: 'cancel' })}
        </div>
      </div>`
    : '';
  return html`<div class="split setup">
    ${card(
      'Адрес панели',
      html`${facts([
        ['Доступ', labels[addr.mode]],
        ['Домен', addr.domain || '—'],
        ['Локальный вход', addr.local_port ? 'localhost:' + addr.local_port : '—'],
      ])}
      ${actions}${pending}
      ${addr.managed && addr.local_port ? form('access-stage', field('domain', 'Домен панели', addr.pending || addr.domain, { placeholder: 'panel.example.org', required: true }), 'Подготовить адрес') : ''} `,
      '',
      'Локальный вход остаётся доступен через SSH. При смене домена зарегистрируйте новый ключ и подтвердите вход на новом адресе. Доступ агентов настраивается отдельно.',
    )}
    <div class="col">
      ${card(
        'История метрик',
        html`
          ${segmented(
            'Интервал записи',
            'storage',
            [
              [1, 'Каждую минуту'],
              [5, 'Раз в 5 минут'],
            ],
            storage.minutes,
            'configSeg',
          )}
          ${facts([
            ['База данных', 'SQLite · локально'],
            ['Детализация', '1 мин · 7 дней'],
            ['Архив', '1 час · 90 дней'],
          ])}
        `,
        '',
        'При записи раз в пять минут минутная детализация сохраняется. В случае внезапной остановки можно потерять до пяти минут истории. События записываются сразу.',
      )}
      ${card('Адреса приложений', zoneForm(), '', 'Arivo будет предлагать редактируемые адреса новым инстансам. Домен панели настраивается отдельно.')}
    </div>
  </div>`;
}
on('storage', async (id) => {
  await mutate('save-storage', { minutes: Number(id) });
  refresh();
});
onForm('access-stage', async (data) => {
  const domain = data.domain.toLowerCase().trim();
  const r = await panel('access-stage', { domain });
  dialog(
    'Проверьте новый адрес',
    html`<div class="col">
      ${r.external ? html`<p>Для существующего прокси настройте передачу на <code>127.0.0.1:${r.port}</code> с исходным заголовком Host.</p>` : ''}
      <a target="_blank" rel="noopener noreferrer" href="https://${r.domain}/#settings"
        >https://${r.domain}</a
      >
      <span>Код перехода действителен 10 минут</span><code class="break">${r.code}</code>
      <p>
        Откройте настройки на новом адресе и подтвердите вход. Не вводите код при предупреждении о
        сертификате.
      </p>
      ${button('close', 'Закрыть')}
    </div>`,
  );
  document.querySelector('#modal').addEventListener('close', refresh, { once: true });
});
on('access-mode', (mode) =>
  confirmAction(
    'Изменить доступ к панели?',
    mode === 'cancel'
      ? 'Смена адреса будет отменена.'
      : 'Действующие сеансы на других адресах будут остановлены.',
    'Применить',
    async () => {
      await panel('access-mode', { mode });
      refresh();
    },
  ),
);
on('access-confirm', async () => {
  await panel('access-confirm');
  refresh();
  toast('Домен панели подтверждён');
});
