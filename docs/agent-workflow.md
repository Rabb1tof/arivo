# From a request to a reviewed change

<!-- arivo-languages -->
**English** · [Русский](agent-workflow.ru.md)
<!-- /arivo-languages -->

[Arivo project rules](../AGENTS.md) · [Contributing](../CONTRIBUTING.md) · [Operations](safe-operations.md) · [Interface writing](ux-writing.md)

## Understand the request in the user's terms

Read the whole request and relevant earlier decisions. Start from the problem the person experiences. Reconstruct the path from their starting point to the result they expect. If they propose a solution, check which part is required and which part is an example. Keep the person's own names, numbers, versions and corrections. Do not silently substitute a similar server, branch or product.

For an ambiguous task, write down four short items before committing to a direction.

| Item | What belongs here |
|---|---|
| Explicit request | The user's own goal, constraints, exclusions and authorized actions, with their source. |
| Verified context | What the code, documentation, examples, reproduction or earlier decision actually establishes. |
| Hypotheses | Possible causes or interpretations, evidence for and against each and how to distinguish them. |
| Success and open choices | What the person should be able to do afterward, what must stay unchanged and what still needs their decision. |

Try a counterexample. Could an implementation pass the proposed tests and still disappoint the person? Could it satisfy the literal wording while changing something they rely on? Refine the acceptance criteria. Trace each meaningful behavior back to a stated need, a verified constraint or an explicitly approved choice. Drop invented requirements. Keep unrelated ideas separate.

If evidence resolves the ambiguity, proceed within authority. If plausible interpretations lead to different user-visible results, costs, privacy, data loss or access changes, briefly restate the intended result and ask about that difference. Give the reasonable options and their consequences. Avoid asking the user to repeat facts already supplied. A new correction updates the affected assumption while the rest of the agreed task stays in force.

| What the person said | Unsupported inference | Better analysis |
|---|---|---|
| “Why does protection show port 22?” | Change the server's SSH port. | Determine whether the display, listener or protection rule is responsible. Explain the evidence and respect the diagnostic scope. |
| “The restore button is unavailable.” | Grant all roles access to every backup. | Trace the restore flow, account role, server policy and backup state. Clarify the intended scope if a choice remains. |
| “The import succeeded. We'll discuss speed later.” | Tune the import now. | Record the corrected result and keep performance work separate. |
| “Include CSV export in the same release.” | Replace the earlier JSON export. | Keep existing commitments and constraints. Add CSV to the acceptance criteria and update the estimate. |

## Decide how far to go

First check the current branch, the issue and its discussion, the actual implementation, existing tests and relevant guides. Look for an existing solution and constraints imposed by older installations. Treat examples and attached files as evidence. Verify which instructions the user actually gave.

| Request | Good next step | Avoid |
|---|---|---|
| “Can we simplify this flow?” | Trace it, show alternatives and consequences, recommend one and wait for a decision. | Editing the flow during discussion. |
| “Find out what happened. Read only.” | Use authorized read-only evidence. Separate observations from hypotheses. | Restarting a service or retrying a failed write to see what happens. |
| “Fix this failure.” | Reproduce it safely, fix the cause, verify and review. | Asking again for permission to perform routine implementation steps. |
| “Use your judgment.” | Choose a solution inside the delegated scope. Report material choices. | Extending a local fix into an unrequested rollout. |
| “Proceed with option B.” | Record the agreed scope and act. Revisit only material new risks or unresolved choices. | Treating silence on a later proposal as agreement. |

Ask a focused question if research leaves materially different outcomes. For example, “Should changing the delivery language affect pending messages? I recommend preserving queued content so retries match the original.” Continue independent authorized work while a decision is pending. A sound objection explains the impact, the evidence and a safer alternative.

## Issue standard

A reporter can file a useful observation before the cause or solution is known. The maintainer or agent preparing the work owns the remaining analysis. Keep the agreed outcome and subsequent decisions together in the issue or a linked plan. Respect publishing permissions. Draft a proposed update locally when posting is outside scope.

Start the title with the observable failure or intended outcome and identify its scope. “Keep queued email in its original language after a preference change” gives a reviewer a concrete behavior. “Fix notifications” leaves the direction open.

### Before implementation

1. **Problem and impact.** Who is affected, what are they trying to do, how often does it happen, and why does it matter? Separate observed behavior, suspected cause and desired outcome. Include the relevant version, role, environment and starting state.
2. **Use cases.** For each affected actor, describe preconditions, action and observable result. Cover the normal path and relevant denial, cancellation, offline, retry and recovery paths. State what another user or server should see.
3. **Boundaries.** List permitted changes, explicit exclusions and invariants. Specify which records, permissions, versions, interfaces and servers may change. Identify unacceptable outcomes and when to stop.
4. **Approach and alternatives.** Explain how the proposal solves the problem. Compare credible options against the same constraints. Record the chosen approach, why it wins and what remains undecided. Keep implementation details open when several options satisfy the contract.
5. **Indirect effects.** Trace the action through UI, API, MCP, CLI, storage, agents, scheduled jobs and delivery where relevant. Check upgrades, rollback, access, resource costs, translations, documentation and tests. For each affected neighbor, pair the expected impact with a mitigation and a check.
6. **Risks and decisions.** Describe failure, likelihood and impact with their basis, prevention, detection, recovery and residual exposure. Mark each risk as mitigated, explicitly accepted, avoided or open. Record who accepted a trade-off, where and when, its limits and any follow-up. Never invent consent or treat an untested assumption as acceptance.
7. **Acceptance.** Give each criterion a stable ID. Specify starting state, action, observable outcome, unchanged state and evidence. Use concrete thresholds where agreed. Include at least the relevant failure path and a check for indirect regressions. Link each criterion to its test or manual procedure.
8. **Delivery and recovery.** Name dependencies, sequencing, migration, rollout checks, stop conditions and the safe return path. Record which decisions require authority. Resolve material blockers before the dependent step.

For a small fix these can be a few sentences and two checks. State why an apparently relevant risk does not apply. Unknowns stay visible. A setup question can end with a verified answer. If it reveals a product defect, link a focused bug report.

### What changes by issue type

| Type | Include | Example of completion |
|---|---|---|
| Bug | Exact steps, expected and actual state, frequency, regression window, redacted evidence and workaround if known. | A regression test reproduces the failure before the fix and verifies state after it. |
| Feature | Actor, goal, current workaround, examples, alternatives, constraints, excluded behavior and effect on existing users. | A permitted user reaches the goal while another user's settings remain intact. |
| Setup | Goal, relevant versions, deployment mode, last successful step, attempts, limits and a safe way to confirm success. | The reporter can check the intended state without disclosing credentials. |
| Documentation | Versioned page and section, audience, confusing or missing step, correct behavior and related pages or languages. | A reader can follow the corrected steps and reach the named outcome. |
| Maintenance or CI | Baseline, scope, cost, dependencies, comparable measurements and coverage to preserve. | The same required tests run and the report separates elapsed time from runner usage. |

Use [private reporting](../SECURITY.md) for security issues. Public reports and examples must contain only synthetic or redacted data.

### Reusable planning outline

Copy the relevant sections into an issue or a linked plan. Keep the public report understandable to someone who has never seen the chat.

```markdown
## Problem and intended outcome
Who is affected? What happens today? What should they be able to do?
What evidence supports this? Which details are still hypotheses?

## Scenarios and boundaries
- Actor, starting state, action and expected result
- Denial, interruption, recovery and what must remain unchanged
- Included changes, exclusions and constraints

## Decision and indirect effects
- Chosen approach, alternatives and reasons
- Affected component or user → possible consequence → prevention → verification
- Remaining risk → decision → authority and source → limits and follow-up
- Open question → who can resolve it → which step depends on it

## Acceptance
- [ ] AC1 — Given …, when …, then … Verify with …
- [ ] AC2 — Given …, when … fails, then … remains unchanged. Verify with …

## Delivery and recovery
Dependencies, upgrade path, stop conditions, rollback and evidence to collect.
```

### Worked bug example

**Too vague** — “The SSH screen is wrong. Make it work.”

**Actionable** — “Show the difference between the listening SSH port and the port covered by the active rule.” In this fictional fixture the owner sees an SSH listener on TCP 2222 and a protection rule for TCP 22. The screen only says “Running”. The owner cannot tell whether the rule covers the listener.

- Reproduce on a disposable two-server fixture. Select the first server, open SSH protection, then select the second server with a matching rule. Record the service and rule state separately.
- Show the mismatch and a next step when both facts are known. Keep diagnostics read-only. Exclude firewall edits, port changes and automatic repair.
- A cached response could attach a warning to the wrong server. Associate results with the selected server and test a late response. A missing rule value could look safe. Show “Coverage unknown” and provide a refresh action.
- A user could still misread a stale check. Show its age and allow a fresh read. Record the remaining risk as open until a reviewer evaluates the warning. Stop if the design needs write access.

| ID | Given and when | Expected result and evidence |
|---|---|---|
| B1 | Listener 2222, rule 22, open protection | Both ports and the mismatch are visible. Check the browser and verify zero configuration writes. |
| B2 | The rule cannot be read, refresh | Coverage stays unknown. No false success or automatic change appears. Verify the denied response and UI. |
| B3 | Switch servers before the first reply arrives | Only the second server's facts remain. Delay the first response in a controlled browser test. |

### Worked feature example

**Too vague** — “Add German everywhere. Accept the risks.”

**Actionable** — “Let an owner change email language without changing other deliveries.” An operator wants German email while the team keeps English chat messages. The current workaround requires translating each email by hand. A shared account setting would affect other people, so the proposed scope is one saved destination. Keep the recipient, secrets, schedule, permissions and event identity unchanged.

| Indirect effect or risk | Response and evidence | Decision in this fictional example |
|---|---|---|
| A retry could render new text under an old delivery ID. | Keep the queued payload. Compare its body and timestamp before and after restart. | Mitigated when F2 passes. |
| Recipients may briefly receive two languages. | Explain that queued messages keep their original language. Count pending deliveries in a test. | Accepted only for existing deliveries by the example product owner in planning record D1, 2026-01-10. Revisit if new messages use the old language. |
| A partial save might clear a credential. | Update one field atomically. Compare configuration with synthetic fixtures and verify a delivery. | Data loss is unacceptable. Stop on any unrelated change. |
| An older agent might lack the locale. | Check fallback on the supported version pair and preserve the preference through rollback. | Open pending the compatibility test. |

- **F1** — Given English email and chat, save German for email. Send a synthetic event. Observe one German email and one English chat message, with unchanged routes and schedule.
- **F2** — Queue an English email, change the setting, restart and retry. Compare delivery ID, timestamp and body with the queued copy. Check that the next new event uses German.
- **F3** — Attempt the save with a role lacking permission. Verify the denial and identical stored configuration. Interrupt an authorized save and read back the destination before any retry.

This example illustrates a decision record. Real acceptance needs a traceable decision for the actual issue. A failing safeguard requires a fix or an authorized change of scope.

## Review each stage

1. Capture the starting revision and worktree changes. Agree on ordering, dependencies and the expected evidence. Follow the [test map](../tests/README.md) and [CI guide](testing-ci.md).
2. Implement one coherent stage. Exercise the original failure, relevant boundaries and affected neighbors. Review the full diff, including configuration, generated files, translations, tests and docs.
3. For each finding, explain its consequence and reproduction. Fix the cause, add an appropriate regression check, rerun affected tests and review the new diff. Keep the stage open while a required check is unresolved.
4. Record the revision, criterion IDs, expected and actual results, evidence, remaining risks and verdict. Distinguish a controlled fixture, a real disposable installation and a live observation. Identify skipped prerequisites.
5. Review the combined result before delivery. Recheck changed inputs, target revision, required CI and release conditions. If the reviewed code changes, revisit the affected checks and review the resulting revision again.
6. Verify [cleanup](safe-operations.md#cleanup). Report where the work exists and what the user can safely rely on.

**Useful review record** — “B1 and B2 passed in a controlled browser. B3 failed with a delayed reply, so the stage stayed open. After the selection check, B1–B3 passed on the revised commit. Installed-server behavior remains unverified.” Include the actual commit and evidence links in a real record.

**Insufficient** — “Looks fine. Tests green.” This omits the tested revision, cases, boundaries and remaining risk.
