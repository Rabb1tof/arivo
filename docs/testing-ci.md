<a id="как-поддерживать-быстрые-тесты-и-ci"></a>

# Keep tests and CI fast

<!-- arivo-languages -->
**English** · [Русский](testing-ci.ru.md)
<!-- /arivo-languages -->

Start with the [test map](../tests/README.md) and the [job graph](../.github/workflows/ci.yml). Aim for a reliable result on the commit and the proposed merge as soon as possible. Compare elapsed time to `Arivo CI gate` and runner usage separately.

<a id="куда-добавить-проверку"></a>

## Where to add a check

| What might break | Simplest way to reproduce it |
|---|---|
| Condition, permission, name boundary, data format or state transition | Table-driven Rust cases or a Node component test. Use one set of inputs for adjacent boundaries. |
| API contract, cross-node permissions or error handling | An HTTP scenario with a temporary panel. Verify the response and the resulting state. |
| User actions, navigation or duplicate form submissions | Playwright. Control rare server responses. Exercise the live API to verify that the interface and server work together. |
| OS permissions, restart, real TLS, Docker, SSH or restored database contents | An installation scenario on a separate machine. Verify an external result such as a PID, service response, SQL row or denied second sign-in. |

Before adding a full deployment, look for a scenario with the same initial state. Add a short check there if it leaves the next check’s preconditions intact. For a single faulty condition, you can often reproduce the failure at a lower level and retain one end-to-end path above it. When moving a test, confirm that it still catches the original bug.

<a id="как-писать-сценарии"></a>

## Write a scenario

- Wait for a specific event with an overall deadline. For example, a [build marker](../tests/lab_deploy.py) holds an operation while the test checks a concurrent request. You can poll read-only state. If you lose the response to a write, check the operation ID and status first.
- When testing actual OpenSSH key expiry, keep the real clock and sign-in attempts before and after the deadline. For routine boundary checks, inject fixed times.
- Give test containers `init: true`, `--init` or a [TERM handler](../tests/lab_services.py). Check normal exit and keep a separate forced-stop case. Preserve production timeouts.
- Browser suites share [one Chromium process](../tests/ui_runner.cjs) and isolate contexts. Separate owners, directories, ports and project names. Release resources on failure. Within a group, run checks that share Docker, systemd or mutable panel state in sequence.
- Wait for the intended page state before taking a screenshot. Use `captureScreen` for normal captures. It hides the toast only in the image and returns immediately when capture is off. When testing the toast itself, verify its text and visibility on the page.
- Check for required tools before starting. Some Rust tests can run locally without Restic. In CI, a missing Restic must fail the check.
- For a new expensive step, use `with measure("fixed_name"):` from [ci_timing.py](../tests/ci_timing.py). Save timings and counters. Keep arguments, addresses, request bodies, logins and secrets out of the report.

<a id="как-меняется-граф"></a>

## Change the job graph

1. Find the job that finished just before the gate started. If it was a report, identify the profile it awaited. Separate build waits, matrix queues, package installation and scenario execution.
2. First redistribute work across [existing groups](../tests/README.md#parallel-checks). Preserve dependencies. For example, `domains` prepares Caddy for `remove_instance`, and `services` creates `weather-api` for the installed browser test. Git, systemd and maintenance permission checks need their real environment.
3. If isolation or shortening the final long job requires a new group, update both matrices, [installation routing](../tests/ci_install.sh), the [profile list](../tests/coverage.sh), [membership checks](../tests/test_ci_workflows.py) and the test map. Preserve the standalone `all` order. Measure repeated VM setup and check overlapping push and PR runs. More parallel slots do not guarantee an earlier finish.
4. Add [packages](../tests/ci_packages.sh) only to groups that need them. Reuse verified inputs from the same run after checking the SHA and revision. Document how to check each new tool works. Avoid copying entire `target` directories, workspaces or executables from other runs. Keep cold builds on tags.
5. The [Rust split](../tests/ci_rust.py) runs the same test binary in two processes with one thread each so child processes cannot inherit each other’s open descriptors. The groups must be nonempty and disjoint, and together cover the entire `--list` output. Keep separate `--ignored` runs mandatory in their respective environments.
6. Add each new mandatory job to `gate.needs` and update the result count check. A matrix contributes one aggregate result. Retain checks of the PR merge and parents, both architectures, installation artifact, upgrades, rollback, full LLVM/V8 coverage and `--require-all`. Releases still run after the gate on the corresponding tag.

For LLVM coverage in CI, only the uninstrumented third-party libraries listed in [tests/coverage.sh](../tests/coverage.sh) use size optimization. This flag applies only while preparing the instrumented pair. Recheck size after changes to handlers or embedded interface files. Arivo itself keeps its debug profile. Measure after `tests/coverage_copy.sh` has checked all counter sections. For the file installed by the user, see the signed release manifest. The download size refers to the gzip archive.

<a id="что-приложить-к-pr"></a>

## What to include in a PR

Supplement the local [project commands](development.md) with short CI checks on Linux using PyYAML, ShellCheck and a version of actionlint that supports YAML anchors.

```bash
set -e
actionlint -shellcheck= -pyflakes= .github/workflows/*.yml
shellcheck -S warning tests/ci*.sh tests/coverage*.sh
for check in tests/test_ci_*.py; do python3 -B "$check"; done
```

Installation checks change services and data. Use disposable GitHub-hosted machines or the isolated VM designated by the scenario.

For each comparison, link the original and new runs and include the SHA, event and attempt. You can list every job, including those on subsequent pages, with the GitHub CLI.

```bash
gh api --paginate "repos/Rabb1tof/arivo/actions/runs/$RUN_ID/jobs?per_page=100" \
  --jq '.jobs[] | [.name,.conclusion,.created_at,.started_at,.completed_at] | @tsv'
```

- Compare pushes, PRs and tags separately. Note whether the push and PR ran concurrently. For multiple comparable runs, report the median and spread. Identify retries and cancellations.
- Time to the gate starts at run creation. Total time on a tag includes publishing. Sum executed job durations for runner time, excluding queue waits. A job may wait for a matrix slot before it starts.
- Inspect `arivo-timings-*`, `arivo-cargo-timings-*` and the installation steps. Operation durations can overlap. Python CPU excludes child processes. Request elapsed time includes waiting for the server.
- Compare executed tests, checkpoints, required artifacts and coverage. Show which chain finished last. If a skipped check accounts for the improvement, correct it before reporting results.
