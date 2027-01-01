// Unit tests render the checked-in catalogs without a web server.
// Callers choose a language explicitly. Other test files have separate workers.
import fs from 'node:fs';
import { activateLanguage } from '../web/language.js';

const load = (name) =>
  JSON.parse(fs.readFileSync(new URL('../i18n/' + name, import.meta.url), 'utf8'));
const registry = load('registry.json');
const contracts = load('contracts.json');
const catalog = (tag) =>
  Object.assign(
    Object.create(null),
    ...registry.surfaces.panel.map((name) => load('locales/' + tag + '/' + name + '.json')),
  );
const english = catalog('en');

export function usePanelLanguage(tag) {
  const entry = registry.locales.find(
    (item) => item.tag === tag && item.surfaces.includes('panel'),
  );
  if (!entry) throw Error('Missing panel language ' + tag);
  activateLanguage({
    tag,
    direction: entry.direction,
    surface: 'panel',
    contracts,
    english,
    messages: catalog(tag),
  });
}
