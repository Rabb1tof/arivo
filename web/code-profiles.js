// Presets only populate the normal editor. They never start a deployment.
import { $, button, html, paint, segmented, toggle } from './components.js';

export function offerProfiles(f, result) {
  f.codeChoices = Array.isArray(result.profiles) ? result.profiles : [];
  if (f.elements.method.disabled && f.elements.method.value !== 'systemd') f.codeChoices = [];
  return f.codeChoices.length
    ? html`<div class="col" id="code-choices">
        <strong>Настройки запуска</strong>
        <div class="actions">
          ${f.codeChoices.map((item) => button('apply-profile', item.label, { id: item.id }))}
        </div>
        <small>Выберите профиль. Перед запуском проверьте команды и адрес.</small>
      </div>`
    : '';
}
export function clearProfile(f) {
  if (!f.code) return;
  f.elements.domains.required = false;
  for (const item of f.querySelectorAll('[data-action=apply-profile]'))
    item.setAttribute('aria-pressed', 'false');
  delete f.code;
  $('#code-profile').replaceChildren();
}
export const background = (f) => ['polling', 'worker'].includes(f.code?.mode);
export function useProfile(f, item, mode) {
  const bot = item.mode === 'bot';
  const previous = f.code;
  const external = !!f.direct;
  f.code = { item, mode, external };
  if (!previous || previous.item !== item) {
    f.elements.build.value = item.build;
    f.elements.start.value = item.start;
  }
  f.elements.expose.checked = false;
  if (background(f)) {
    f.elements.port.value = '';
  } else if (!f.elements.port.value) {
    f.elements.port.value = String(item.port || 8080);
  }
  const message =
    mode === 'polling'
      ? 'Бот сам получает сообщения через API. Домен, HTTPS и входящий порт не нужны.'
      : mode === 'worker'
        ? 'Фоновый обработчик без сайта. Порт и домен не публикуются.'
        : mode === 'webhook'
          ? external
            ? 'Укажите порт приложения и настройте свой HTTPS-прокси. Входящий адрес должен передавать запросы на этот порт.'
            : 'Укажите основной домен HTTPS и порт приложения. Путь вебхука задайте в коде и у поставщика.'
          : 'Для сайта укажите порт приложения и при необходимости домен.';
  paint(
    '#code-profile',
    html`<div class="launch-profile col">
      <div class="spread wrap">
        <b>${item.label}</b>${button('clear-profile', 'Настроить вручную')}
      </div>
      <small class="break">Файл · ${item.reason} · systemd</small>
      ${
        bot
          ? segmented(
              'Получение событий',
              'bot-delivery',
              [
                ['polling', 'Опрос API'],
                ['webhook', 'Вебхук'],
              ],
              mode,
            )
          : ''
      }
      <p role="status">${message}</p>
      ${bot ? html`<small>Выберите режим, который поддерживает код бота. Токен добавьте в переменные окружения в «Профи».</small>` : ''}
      ${item.id === 'static' ? html`<small>При развёртывании Arivo при необходимости скачает и проверит Caddy для раздачи файлов. Режим прокси сервера сохранится. Проверьте список публичных расширений в команде сборки.</small>` : ''}
      ${mode === 'webhook' && external ? toggle('external_https', 'Мой HTTPS-прокси направит запросы на порт приложения.', false) : ''}
      <div>${button('code-profile-edit', 'Команды и переменные')}</div>
    </div>`,
  );
  for (const b of f.querySelectorAll('[data-action=apply-profile]'))
    b.setAttribute('aria-pressed', String(b.dataset.id === item.id));
}
export function syncProfile(f) {
  const bg = background(f),
    webhook = f.code?.mode === 'webhook';
  if (f.code && f.dataset.mode === 'simple') {
    $('#source-input').hidden = true;
    f.elements.method.closest('label').hidden = true;
  }
  $('#domain-fields').hidden = bg;
  for (const control of f.querySelectorAll('#domain-fields input,#domain-fields select')) {
    if (bg && !control.disabled) {
      control.disabled = true;
      control.dataset.bgDisabled = '';
    } else if (!bg && 'bgDisabled' in control.dataset) {
      delete control.dataset.bgDisabled;
      if (control.name !== 'publish') control.disabled = false;
    }
  }
  f.elements.health.closest('label').hidden = bg;
  if (!f.recipe) f.elements.expose.closest('label').hidden = webhook;
  if (webhook) {
    f.elements.domains.required = !f.direct;
    f.elements.port.required = true;
    $('#launch-port').hidden = false;
  }
}
export function profileRequest(f) {
  const delivery = f.code?.mode;
  if (!delivery || delivery === 'web') return {};
  return {
    delivery,
    ...(delivery === 'webhook' && f.direct
      ? { external_https: !!f.elements.external_https?.checked }
      : {}),
  };
}

export function checkDelivery(f) {
  if (f.code?.mode !== 'webhook') return;
  if (f.direct && !f.elements.external_https?.checked)
    throw Error('Для вебхука подтвердите настройку внешнего HTTPS-прокси.');
  if (!f.direct && !f.elements.domains.value.trim())
    throw Error('Укажите основной домен HTTPS для вебхука.');
  if (!f.elements.port.value) throw Error('Для вебхука нужен порт приложения.');
}
