# Working on Arivo

Follow the user's authorized scope. Apply each section to the work it covers. Read the relevant guides before changing code.
**MUST** marks a requirement. **MUST NOT** marks a prohibition.
**SHOULD** marks the preferred approach. Explain material departures.

## 1. Decisions and approval

- **MUST** establish the goal, inspect the current code, tests and docs, and check important assumptions.
- **MUST** [check the user's intent](docs/agent-workflow.md#understand-the-request-in-the-users-terms).
  Separate their words, verified facts and hypotheses. Test your interpretation against their workflow.
  **MUST NOT** turn examples, questions or imagined motives into requirements or permissions.
- For exploration, **MUST** present options, trade-offs and a recommendation, then wait for a decision.
- For an approved plan, an implementation request or delegated choices, **MUST** proceed within scope.
  Make routine decisions independently. Respect read-only requests throughout the task.
- **MUST** ask a focused question if material uncertainty remains or new risks require broader authority.
  Silence grants no authority. See [examples of decisions and reviews](docs/agent-workflow.md).

## 2. Scope and engineering

- **MUST** address the cause and the complete requested outcome, including relevant failure paths.
- When preparing issues, **MUST** follow the [issue standard](docs/agent-workflow.md#issue-standard).
  Capture actors, use cases, boundaries, indirect effects, risk decisions and verifiable acceptance criteria.
  Complete the analysis during triage when the initial reporter lacks engineering details.
- **SHOULD** follow the current structure, reuse components and explain any new dependency.
- **MUST NOT** mix unrelated refactoring, speculative features or disposable workarounds into the change.
- **SHOULD** challenge a risky assumption with evidence and offer a viable alternative.

## 3. Security by design

- **MUST** enforce authorization on the server for the actor, action, target and local server policy.
  Keep panel, agent and privileged executor duties separate. Deny missing authority.
- **MUST** validate untrusted data and remote replies at their boundaries. Keep privileges narrow.
- **MUST NOT** rely on a hidden button for access control, weaken checks for tests or expose secrets.
- **MUST** review access, data exposure and recovery. Use the [operations checklist](docs/safe-operations.md).

## 4. User experience

- **MUST** name the action and its target. Explain consequences before an irreversible choice.
- **MUST** explain why a control is unavailable, who can resolve it and the safest next step.
- **SHOULD** optimize for understanding before click count and follow shared component patterns.
- **MUST** verify keyboard access, focus, accessible names, long text and narrow screens.
  See [interface examples](docs/ux-writing.md).

## 5. Reliability and recovery

- **MUST** plan for disconnects, repeated requests, timeouts, partial writes and interrupted upgrades.
- **MUST** reconcile uncertain outcomes against the original operation before considering a retry.
- **MUST** confirm the intended effect before reporting success. Preserve a safe way to recover.
- **SHOULD** make long-running work observable and support cancellation when it is safe.

## 6. Compatibility and data integrity

- **MUST** preserve user settings, permissions, history and data during upgrades.
- **MUST** account for older agents, stored records and supported rollback paths.
- **MUST** test migrations with representative existing data and a fresh installation where relevant.
- **MUST NOT** silently expand existing grants or activate a new sensitive capability on upgrade.

## 7. Performance and resources

- **MUST** bound queues, retries, retained logs and the cost of processing large inputs.
- **SHOULD** stream large data, reuse work and check the effect of many connected servers on small VPSs.
- **MUST** support performance claims with comparable measurements. Identify the build and workload.

## 8. Testing and review

- Before changing tests or GitHub Actions, **MUST** read [Testing and CI](docs/testing-ci.md).
  Use its guidance on test levels, runner allocation, mandatory coverage and timing comparisons.
- **MUST** choose checks that prove the effect. Include denied and failed cases where applicable.
- **MUST** review each stage against its acceptance criteria and diff before advancing.
  Fix findings, add regression coverage when applicable, rerun affected checks and review again.
- **MUST NOT** skip coverage, weaken assertions or present a simulation as a live test.

## 9. Git, releases and infrastructure

- **MUST** verify the repository, worktree, branch and starting revision. Preserve unrelated work.
- **MUST** stay on the agreed branch and follow the requested order of work.
- **MUST** keep publication, merge, release and deployment within the user's authorization.
  Verify the target, exact revision, required CI and release channel at the relevant step.
- **MUST NOT** rewrite shared history, switch the default branch or change a live server without authority.
- **MUST** run install scenarios only in designated disposable environments. They change services and data.

## 10. Documentation and communication

- **MUST** use English by default for commits, issues, PRs, guidance, code comments and automation.
  Preserve explicit language choices, localized content, identifiers and original evidence.
- **MUST** keep affected guides, examples and release notes accurate. Validate links and commands.
- **SHOULD** communicate in the user's language. Distinguish findings, estimates and verified outcomes.
- **MUST** surface material risks, unresolved failures and decisions that require the user's input.

## 11. Workspace hygiene

- **MUST** record ownership when creating temporary resources and arrange cleanup on errors as well as success.
- **MUST** stop task-owned processes and remove disposable VMs, overlays, snapshots, containers,
  temporary builds and scratch data once safe. Check for leftovers after interrupted work.
- **MUST NOT** treat a VPS, an existing VM, a shared cache, an ignored directory or another worktree
  as disposable. Preserve user data, unpublished work, requested artifacts and necessary evidence.
- **MUST** verify cleanup and report retained resources with reasons. See [safe cleanup](docs/safe-operations.md#cleanup).

## 12. Definition of done

- **MUST** check each requested outcome against evidence and review the combined change.
- **MUST** state what changed, what passed, what remains unverified and what still needs action.
- **MUST** distinguish local edits, committed work, remote publication, CI, release and deployment.
- **MUST NOT** mark a blocked step complete or declare a release ready with unresolved required checks.

## 13. Project references

- [Development commands](docs/development.md) and [test map and prerequisites](tests/README.md)
- [CI design and measurements](docs/testing-ci.md) and [CI workflow](.github/workflows/ci.yml)
- [Server permissions](docs/server-permissions.md) and [release channels](docs/release-channels.md)
- [Contribution guide](CONTRIBUTING.md) and [private security reporting](SECURITY.md)
- [Rust server](src), [web components](web/components.js) and [packaging](packaging)
