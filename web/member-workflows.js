import { phrase } from './language.js';
// A restricted session never needs the fleet directory, shared jobs or
// deployment history to work with its own event rules and maintenance.
import { html, button, heading, segmented, empty, on } from './components.js';
import { state, panel, go } from './client.js';
import { nodeName } from './targets.js';
import { rulesView, attachRules } from './triggers.js';
import { profiles } from './profiles.js';
import { care } from './care.js';
import { memberWorkflow, workflowAreas, canRule, updateRequests } from './workflow-access.js';

on('member-workflow', (id) => go('workflows', id));
export async function memberWorkflows(signal) {
  const areas = workflowAreas();
  if (!memberWorkflow() || !areas.length)
    return {
      view: empty(
        phrase('team.automation'),
        button('go', phrase('navigation.to_overview'), { id: 'overview' }),
      ),
    };
  const tab = areas.some(([id]) => id === state.id) ? state.id : areas[0][0];
  const node = state.node;
  let result;
  if (tab === 'care') result = await care(signal);
  else if (tab === 'profiles') result = await profiles(state.nodes, signal);
  else {
    const { items } = canRule('list')
      ? await panel('trigger-list', { node }, signal)
      : { items: [] };
    result = { view: rulesView(items), mount: () => attachRules(items) };
  }
  const box = await panel('inbox', { action: 'list' }, signal);
  updateRequests(box.items);
  const pending = box.items.filter(
    (row) => row.state === 'pending' && /^panel\.(trigger|profile|care)-/.test(row.operation),
  );
  return {
    ...result,
    view: html`<div class="col" id="member-workflows">
      ${heading(
        nodeName(state.nodes.find((n) => n.id === node) || { id: node }),
        html`<div class="actions">
          ${button('go', phrase('navigation.to_overview'), { id: 'overview' })}${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}
        </div>`,
      )}
      ${areas.length > 1 ? segmented(phrase('navigation.automation'), 'member-workflow', areas, tab) : ''}
      ${
        pending.length
          ? html`<div class="spread wrap grant-row" data-workflow-pending role="status">
              <b>${phrase('team.awaiting', { count: pending.length })}</b
              >${button('inbox', phrase('team.mine'))}
            </div>`
          : ''
      }
      ${result.view}
    </div>`,
  };
}
