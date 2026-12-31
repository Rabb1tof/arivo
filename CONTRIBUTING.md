# Contributing to Arivo

<!-- arivo-languages -->
**English** · [Русский](CONTRIBUTING.ru.md)
<!-- /arivo-languages -->

To translate guides or messages, follow [Add a language](docs/add-language.md). Update English source and Russian guides together. Review stale translations before recording new revisions.

## Report a problem or propose a change

[Search existing issues](https://github.com/Rabb1tof/arivo/issues) and [choose a form](https://github.com/Rabb1tof/arivo/issues/new/choose). The default forms cover bugs, features, setup and documentation. Choose a form marked **Русский** to discuss the issue in Russian. The panel language is independent. Add a short English summary for cross-team work. A maintainer can supply it during triage.

[Report security issues privately](SECURITY.md). Remove passwords, keys, personal information, real server addresses and setup codes from all examples, attachments and screenshots.

- **Bug** — Give the panel and agent versions, environment, starting state, steps, frequency, expected and actual result. Include the last working version and workaround if known.
- **Feature** — Describe the person, the problem and a typical task. Show what should happen and what must remain unchanged. Mark suggestions and alternatives explicitly.
- **Setup** — Say what you want to configure, what you tried, the last successful step and how you can verify success safely.
- **Documentation** — Link the version, language and section. Describe what a reader cannot do and the outcome to check.

## Prepare an issue for implementation

Use the [issue standard and worked examples](docs/agent-workflow.md#issue-standard). A report can start with an observation. During triage, the person preparing the change completes the analysis.

1. Check the original request, evidence and user workflow. Keep hypotheses separate. Resolve material ambiguities before choosing behavior.
2. Define normal, denied and interrupted scenarios, scope, exclusions and invariants. Compare alternatives and record the reason for the choice.
3. For each indirect effect, identify the affected people or component, prevention, recovery and a test. Keep open risks visible. Link explicit acceptance to its owner, limits and decision.
4. Give acceptance checks stable IDs, starting conditions, actions, observable results and evidence. Include what stays unchanged. Agree on delivery, stop conditions and rollback when relevant.

## Submit a change

1. Confirm the target and current revision. Check the base of the active release before opening a PR. Use the agreed working branch or start one from the relevant current code.
2. Keep the PR focused on the agreed scope. For a bug, demonstrate the regression and its fix. Update affected guides, translations and release notes.
3. Read [Testing and CI](docs/testing-ci.md) before changing tests or GitHub Actions. Choose checks using the [development guide](docs/development.md) and [test map](tests/README.md). Installation scenarios change system services and data. Run them only in designated disposable environments.
4. Review each stage. Fix findings, repeat affected checks and review again. In the PR, link the issue, summarize the result, map criteria to evidence and record what remains unverified. Use synthetic data for UI screenshots.
5. Review the combined diff, compatibility, permissions, upgrade and rollback. Resolve review threads before merging. Changes to `main` go through a PR.

Use English by default for branch names, commit subjects and bodies, issues, PRs, reviews, merge and squash messages, automation output, comments and public documentation. Preserve language-specific content, original identifiers, names and past discussions. Agents should read [the project rules](AGENTS.md).

**Example commit** — `Preserve the queued email body when a destination language changes`

**Example PR** — `Keep delivery retries consistent across language changes`. Explain which deliveries change, how retries were tested, whose preferences are unaffected and what the reviewer should check.
