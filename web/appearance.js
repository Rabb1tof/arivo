import { phrase, translated } from './language.js';
import {
  $,
  html,
  help,
  paint,
  icon,
  segmented,
  field,
  on,
  onChange,
  dialog,
  close,
  toast,
  toggle,
} from './components.js';
import { state, refresh } from './client.js';
import { panorama } from './scene.js';

const palettes = [
  [phrase('appearance.mint'), '#61e5b7', '#087b59'],
  [phrase('appearance.ice'), '#86c2ff', '#1763b5'],
  [phrase('appearance.lavender'), '#b99bff', '#7043ba'],
  [phrase('appearance.peach'), '#ff9773', '#b83f1a'],
  [phrase('appearance.honey'), '#ffd272', '#8d5904'],
  [phrase('appearance.rose'), '#fb98cb', '#aa2e74'],
  [phrase('appearance.orange'), '#ff8a4c', '#b74c10'],
];
const bases = [
  [phrase('appearance.slate'), '#0e1015', '#161920', '#fff', '#f4f6f9'],
  [phrase('appearance.graphite'), '#101010', '#1c1c1c', '#fff', '#f6f6f6'],
  [phrase('appearance.indigo'), '#0b1124', '#151e34', '#f8faff', '#eef1ff'],
  [phrase('appearance.coffee'), '#191613', '#24201d', '#fffdf8', '#f8f4eb'],
];
const graphKeys = [
  phrase('chart.cpu'),
  phrase('chart.ram'),
  phrase('chart.disk'),
  phrase('chart.in'),
  phrase('chart.out'),
];
const valid = (s) => /^#[0-9a-f]{6}$/i.test(s);
function rgb(hex) {
  return hex
    .slice(1)
    .match(/../g)
    .map((c) => parseInt(c, 16));
}
function lum(hex) {
  const a = rgb(hex)
    .map((x) => x / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2];
}
function legible(hex, light) {
  let n = lum(hex);
  while (light ? n > 0.175 : n < 0.31) {
    hex =
      '#' +
      rgb(hex)
        .map((c) =>
          Math.round(0.89 * c + (light ? 0 : 28))
            .toString(16)
            .padStart(2, '0'),
        )
        .join('');
    n = lum(hex);
  }
  return hex;
}
const defaults = {
  theme: 'dark',
  mode: 'panorama',
  slim: false,
  word: true,
  palette: 6,
  base: 0,
  colors: {},
  images: {},
};
export let theme = { ...defaults };
try {
  theme = { ...defaults, ...JSON.parse(localStorage.getItem('arivo-appearance') || '{}') };
} catch {}
state.mode = theme.mode;
export function saveAppearance() {
  localStorage.setItem('arivo-appearance', JSON.stringify(theme));
  applyAppearance();
}
function accent() {
  return valid(theme.accent)
    ? theme.accent
    : (palettes[theme.palette] || palettes[6])[theme.theme === 'light' ? 2 : 1];
}
export function applyAppearance() {
  const root = document.documentElement,
    light = theme.theme === 'light',
    sheet = root.style;
  root.dataset.theme = light ? 'light' : 'dark';
  document.body.classList.toggle('slim', theme.slim);
  document.body.classList.toggle('noCaption', !theme.word);
  document.body.classList.toggle('compact', state.mode === 'compact');
  const a = accent(),
    fg = legible(a, light);
  const set = (key, v) => sheet.setProperty('--' + key, v);
  const base = bases[theme.base] || bases[0];
  set('bg', base[light ? 4 : 1]);
  set('panel', base[light ? 3 : 2]);
  if (theme.base) set('side', 'color-mix(in srgb,var(--panel),var(--bg) 62%)');
  else sheet.removeProperty('--side');
  set('identity', fg);
  set('accent', 'var(--idTint)');
  set('cta', a);
  set('ctat', lum(a) > 0.18 ? '#070a10' : '#ffffff');
  graphKeys.forEach((g, i) => {
    const v = theme.colors[i];
    if (valid(v)) set('graph' + i, legible(v, light));
    else sheet.removeProperty('--graph' + i);
  });
  $('meta[name=theme-color]').content = base[light ? 4 : 1];
}
export function appearanceSettings() {
  const style = getComputedStyle(document.documentElement);
  return html`<div class="col">
    <div class="spread wrap">
      ${segmented(
        phrase('appearance.theme'),
        'theme',
        [
          ['dark', phrase('appearance.dark'), 'moon'],
          ['light', phrase('appearance.light'), 'sun'],
        ],
        theme.theme,
      )}
      ${toggle('word', phrase('appearance.wordmark'), theme.word, 'word')}
    </div>
    <div class="col">
      <h3>${phrase('appearance.accent')}</h3>
      <div class="row wrap">
        ${palettes.map(([name, d, l], i) => html`<button aria-label="${name}" title="${name}" data-action="palette" data-id="${i}" class="choice-color" style="--choice:${theme.theme === 'light' ? l : d}" aria-pressed="${String(!theme.accent && i === theme.palette)}"></button>`)}
        <input
          type="color"
          data-change="accent"
          aria-label="${phrase('appearance.custom')}"
          value="${accent()}"
        />
      </div>
    </div>
    <div class="col">
      <h3>${phrase('appearance.background')}</h3>
      <div class="row wrap">
        ${bases.map(([name], i) => html`<button data-action="base" data-id="${i}" class="btn ${theme.base === i ? 'selected' : ''}">${name}</button>`)}
      </div>
    </div>
    <div class="col">
      <h3>${phrase('appearance.lines')}</h3>
      <div class="row wrap">
        ${graphKeys.map((g, i) => html`<label class="picker"><input type="color" value="${style.getPropertyValue('--graph' + i).trim()}" data-change="line" data-id="${i}" />${g}</label>`)}
      </div>
    </div>
    <div class="actions">
      <button type="button" class="btn" data-action="choose-image">
        ${icon('scenic')} ${phrase('appearance.server')}
      </button>
      <button class="btn" data-action="reset-colors">${phrase('appearance.reset')}</button>
    </div>
  </div>`;
}
async function customImage(mode, file) {
  const db = await new Promise((ok, fail) => {
    const req = indexedDB.open('arivo-pictures', 1);
    req.onupgradeneeded = () => req.result.createObjectStore('images');
    req.onsuccess = () => ok(req.result);
    req.onerror = () => fail(new Error(translated('appearance.storage_failed')));
  });
  try {
    return await new Promise((ok, fail) => {
      const tx = db.transaction('images', mode === 'get' ? 'readonly' : 'readwrite');
      const store = tx.objectStore('images');
      const r = mode === 'get' ? store.get(state.node) : store.put(file, state.node);
      tx.oncomplete = () => ok(r.result);
      tx.onabort = () =>
        fail(
          new Error(
            mode === 'get'
              ? translated('appearance.read_failed')
              : translated('appearance.write_failed'),
          ),
        );
    });
  } finally {
    db.close();
  }
}
export async function showScene() {
  const canvas = $('#scene');
  if (!canvas) return;
  const { image = 0, fit = 'cover' } = theme.images[state.node] || {};
  if (!image) return panorama(canvas);
  let src;
  try {
    if (image === 'custom') src = URL.createObjectURL(await customImage('get'));
    else if (Number.isInteger(image) && image > 0 && image <= 10)
      src = '/landscapes/' + image + '.webp';
    else return panorama(canvas);
    const pic = new Image();
    pic.src = src;
    await pic.decode();
    // Let the browser sample the original once at the final layout size,
    // including after a sidebar resize or a change in display density.
    if (!canvas.isConnected || canvas !== $('#scene')) return;
    pic.id = 'scene';
    pic.alt = '';
    pic.setAttribute('aria-hidden', 'true');
    pic.classList.add('selectedArt');
    if (fit === 'stretch') pic.classList.add('stretched');
    else if (image !== 'custom') pic.classList.add('landscape');
    canvas.replaceWith(pic);
  } catch {
    panorama(canvas);
  } finally {
    if (src?.startsWith('blob:')) URL.revokeObjectURL(src);
  }
}
on('theme', (id) => {
  theme.theme = id || (theme.theme === 'dark' ? 'light' : 'dark');
  saveAppearance();
  refresh();
});
on('palette', (id) => {
  theme.palette = Number(id);
  theme.accent = '';
  saveAppearance();
  refresh();
});
on('base', (id) => {
  theme.base = Number(id);
  saveAppearance();
  refresh();
});
on('reset-colors', () => {
  theme.palette = 6;
  theme.base = 0;
  theme.accent = '';
  theme.colors = {};
  saveAppearance();
  refresh();
});
onChange('line', (v, el, id) => {
  theme.colors[id] = v;
  saveAppearance();
});
onChange('accent', (v) => {
  theme.accent = v;
  saveAppearance();
  refresh();
});
onChange('word', (_, el) => {
  theme.word = el.checked;
  saveAppearance();
});
on('choose-image', () => {
  const { image = 0, fit = 'cover' } = theme.images[state.node] || {};
  dialog(
    phrase('appearance.server'),
    html`<div class="col">
      <div class="galleryPicks">
        ${Array.from(
          { length: 11 },
          (_, i) =>
            html`<button
              class="picBtn"
              aria-label="${i ? phrase('appearance.numbered', { index: i }) : phrase('appearance.sunset')}"
              aria-pressed="${String(image === i)}"
              data-action="picture"
              data-id="${i}"
            >
              ${i ? html`<img width="100%" height="100%" src="/landscapes/${i}.webp" alt="" />` : html`<canvas id="original"></canvas>`}
            </button>`,
        )}
      </div>
      <div class="field-help">
        <label class="field"
          ><span>${phrase('appearance.custom_image')}</span
          ><input
            type="file"
            accept="image/png,image/webp,image/jpeg"
            data-change="upload" /></label
        >${help(phrase('appearance.local'), phrase('appearance.requirements'))}
      </div>
      <div class="row wrap">
        ${segmented(
          phrase('appearance.fit'),
          'fit',
          [
            ['cover', phrase('appearance.cover')],
            ['stretch', phrase('appearance.stretch')],
          ],
          fit,
        )}${image === 'custom' ? html`<button class="btn" data-action="use-current">${phrase('action.apply')}</button>` : ''}
      </div>
    </div>`,
  );
  $('#modal').classList.add('landDialog');
  $('#modal').addEventListener('close', () => $('#modal').classList.remove('landDialog'), {
    once: true,
  });
  panorama($('#original'));
});
on('fit', (id, b) => {
  for (const t of b.parentNode.children) {
    t.classList.toggle('on', t === b);
    t.setAttribute('aria-pressed', String(t === b));
  }
});
function changeImage(image) {
  theme.images[state.node] = { image, fit: $('#modal [data-action=fit].on').dataset.id };
  state.mode = theme.mode = 'panorama';
  saveAppearance();
  close();
  refresh();
}
on('picture', (id) => changeImage(Number(id)));
on('use-current', () => changeImage('custom'));
onChange('upload', async (_, input) => {
  const file = input.files[0];
  if (!file) return;
  if (file.size > 5 * 1024 * 1024 || !['image/png', 'image/webp', 'image/jpeg'].includes(file.type))
    throw Error(translated('appearance.format'));
  const bitmap = await createImageBitmap(file);
  const size = bitmap.width * bitmap.height;
  bitmap.close();
  if (size > 24000000) throw Error(translated('appearance.too_large'));
  await customImage('put', file);
  changeImage('custom');
});
