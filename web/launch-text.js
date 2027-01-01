// Bind the public, validated presentation separately from the launch plan.
// Neither the labels nor their current language participate in any decision.
import { displayFields, eventCaption, separateText, phrase, Phrase } from './language.js';

export function reviewText(row, ...names) {
  const view = displayFields(row, ...names);
  if (!row?.parts) return view;
  const result = { ...view };
  for (const name of names) {
    const parts = row.parts[name];
    if (!Array.isArray(parts) || !parts.length) continue;
    const values = parts.map((presentation) =>
      typeof presentation?.key === 'string' && presentation.key.startsWith('server.')
        ? eventCaption({ presentation })
        : null,
    );
    if (values.every(Boolean)) result[name] = separateText(values, '');
  }
  return result;
}

export function deploymentSummary(result) {
  return Object.entries(result.deployment_review || {}).map(([name, value]) => {
    const view = reviewText(result.deployment_display?.[name], 'name', 'value');
    return [view?.name ?? name, view?.value ?? value];
  });
}

export function removedPorts(change) {
  const ports = change.removed_ports;
  if (!Array.isArray(ports) || !Array.isArray(change.hidden_ports)) return JSON.stringify(ports);
  const hidden = new Set(change.hidden_ports);
  const label = phrase('server.compose.hidden');
  return new Phrase(() =>
    JSON.stringify(ports.map((p, index) => (hidden.has(index) ? String(label) : p))),
  );
}
