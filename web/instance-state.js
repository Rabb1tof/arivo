// A pending recovery must be reconciled before choosing a lifecycle action.
export function instanceState(project) {
  const runtime = project?.runtime;
  if (runtime?.recovery || runtime?.publication_pending) return 'recovery';
  if (runtime?.unknown || typeof runtime?.running !== 'boolean') return 'unknown';
  return runtime.running ? 'running' : 'stopped';
}
