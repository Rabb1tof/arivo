import { phrase, translated, setText, MessageError } from './language.js';
import {
  $,
  html,
  paint,
  button,
  on,
  onChange,
  dialog,
  close,
  segmented,
  field,
} from './components.js';
import { state, mutate } from './client.js';
import { nodeName } from './targets.js';

const root = '/srv/arivo/sources/';
const server = (f) => f.elements.destination?.value ?? state.node;
export const serverTitle = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const local = (f) => !f.recipe && f.dataset.source !== 'git';
export const usesYaml = (f) =>
  local(f) && f.elements.method.value === 'compose' && f.dataset.compose === 'inline';
export const keepYaml = (f) => usesYaml(f) && f.savedYaml && !f.elements.yaml.value;

export function sourceSelector(p, edit, fork) {
  const sources = [
    ['docker', phrase('delegation.image'), 'projects'],
    ['compose', 'Docker Compose', 'layers'],
    ['systemd', phrase('build.program'), 'services'],
    ['git', phrase('build.git'), 'branch'],
    ...(!edit && !fork ? [['templates', phrase('build.template'), 'overview']] : []),
  ].filter(([id]) => !edit || id === p.method || id === 'git');
  return segmented(
    phrase('build.source'),
    'source-kind',
    sources,
    p.repo ? 'git' : p.method,
    'source-list',
  );
}

export function sourceFields(p) {
  return html` <div id="compose-origin" class="col field-source" hidden>
      ${segmented(
        phrase('build.compose_location'),
        'compose-kind',
        [
          ['server', phrase('build.server')],
          ['inline', phrase('build.inline')],
        ],
        p.inline_compose ? 'inline' : 'server',
      )}
    </div>
    <div id="server-file" class="col" hidden>
      <div class="spread wrap">
        <small id="source-server"></small>
        ${button('browse-source', phrase('build.browse'))}
      </div>
      <code class="break" id="source-path"></code>
    </div>
    <div id="source-input" class="col">
      ${field('source', phrase('traffic.source'), p.inline_compose ? '' : p.source, { hint: phrase('build.source_hint') })}
      <small id="source-help" class="break"></small>
    </div>
    <div class="col" id="source-yaml" hidden>
      <div class="spread wrap">
        <label for="inline-yaml">${phrase('build.yaml')}</label>
        ${button('load-compose', phrase('build.choose'))}
        <input type="file" accept=".yaml,.yml" data-change="load-compose" hidden />
      </div>
      <textarea
        id="inline-yaml"
        name="yaml"
        rows="8"
        spellcheck="false"
        maxlength="262144"
        placeholder="services:&#10;  web:&#10;    image: nginx:alpine"
      ></textarea>
      <small data-saved-yaml hidden>${phrase('build.stored')}</small>
      <small>${phrase('build.upload')}</small>
      <small>${phrase('build.secrets')}</small>
    </div>
    <div id="file-guide" hidden>
      <details>
        <summary>${phrase('build.copy')}</summary>
        <p>${phrase('build.copy_here', { root })}</p>
        <p id="file-example"></p>
        <p>${phrase('build.same_path')}</p>
      </details>
    </div>`;
}

// The browser holds a plain string for custom validity. Refresh only
// the current validation message, without re-reading files or changing inputs.
const invalidPath = () => translated('build.inside', { root });
window.addEventListener('language-changed', () => {
  const input = $('#deploy-form [name=source]');
  if (input?.validity.customError) input.setCustomValidity(invalidPath());
});
export function syncSources(f) {
  const method = f.elements.method.value;
  const fromServer = local(f) && method !== 'docker' && !usesYaml(f);
  $('#compose-origin').hidden = !local(f) || method !== 'compose';
  $('#source-yaml').hidden = !usesYaml(f);
  $('#source-input').hidden = usesYaml(f);
  $('#server-file').hidden = $('#file-guide').hidden = !fromServer;
  f.elements.method.closest('label').hidden = local(f) && !f.existing;
  f.elements.yaml.required = usesYaml(f) && !f.savedYaml;
  f.elements.source.required = local(f) && !usesYaml(f);
  $('[data-saved-yaml]').hidden = !keepYaml(f);
  const input = f.elements.source;
  input.setCustomValidity('');
  const hint = $('#source-help');
  hint.hidden = !local(f) || usesYaml(f);
  if (!local(f) || usesYaml(f)) return;
  if (method === 'docker') {
    setText(hint, phrase('build.image_hint'));
    return;
  }
  const compose = method === 'compose';
  input.placeholder = compose ? 'shop/compose.yaml' : 'bot/bot-linux-amd64';
  if (input.value.startsWith(root)) input.value = input.value.slice(root.length);
  const path = input.value.trim();
  const invalid = path && (path.startsWith('/') || path.split('/').includes('..'));
  if (invalid) input.setCustomValidity(invalidPath());
  setText(
    input.closest('label').querySelector('span'),
    phrase(compose ? 'build.compose_folder' : 'build.program_folder', { root }),
  );
  setText($('#source-server'), phrase('build.server_name', { server: serverTitle(server(f)) }));
  paint('#source-path', html`${root}<wbr />${invalid ? '' : path}`);
  setText(hint, compose ? phrase('build.build_directory') : phrase('build.program_hint'));
  setText(
    $('#file-example'),
    compose ? phrase('build.compose_example') : phrase('build.program_example'),
  );
}

on('load-compose', (_, b) => b.form.querySelector('[data-change=load-compose]').click());
onChange('load-compose', async (_, input) => {
  const f = input.form;
  const file = input.files[0];
  if (!file) return;
  input.value = '';
  if (!/\.ya?ml$/i.test(file.name) || file.size > 262144)
    throw new MessageError(phrase('build.file_limit'));
  const before = f.elements.yaml.value;
  let yaml;
  try {
    yaml = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer());
  } catch {
    throw new MessageError(phrase('build.encoding'));
  }
  if (!f.isConnected || !usesYaml(f) || f.elements.yaml.value !== before) return;
  if (!yaml.trim()) throw new MessageError(phrase('build.empty_file'));
  f.elements.yaml.value = yaml;
  f.elements.yaml.dispatchEvent(new Event('input', { bubbles: true }));
  f.elements.yaml.focus();
});

on('browse-source', async (directory, b) => {
  const f = $('#deploy-form');
  const id = server(f);
  const method = f.elements.method.value;
  const result = await mutate('source-files', { directory, method }, id);
  if (
    !b.isConnected ||
    !f.isConnected ||
    id !== server(f) ||
    method !== f.elements.method.value ||
    !local(f) ||
    usesYaml(f)
  )
    return;
  const parent = directory.split('/').slice(0, -1).join('/');
  dialog(
    phrase('build.file'),
    html`<div class="col">
      <small>${serverTitle(id)}</small><code class="break">${root}${directory}</code>
      ${directory ? button('browse-source', phrase('build.up'), { id: parent }) : ''}
      <div class="col source-files">
        ${result.entries.map(({ file, name }) => button(file ? 'pick-source' : 'browse-source', name + (file ? '' : '/'), { id: directory ? directory + '/' + name : name }))}
        ${result.entries.length ? '' : html`<small>${method === 'compose' ? phrase('build.no_yaml') : phrase('build.no_files')} ${phrase('build.reopen')}</small>`}
      </div>
      ${result.truncated ? html`<small>${phrase('build.truncated')}</small>` : ''}
    </div>`,
  );
  $('#modal .source-files button')?.focus();
});
on('pick-source', (path) => {
  const input = $('#deploy-form').elements.source;
  close();
  input.value = path;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});
