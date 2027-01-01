# Safe operations and cleanup

<!-- arivo-languages -->
**English** · [Русский](safe-operations.ru.md)
<!-- /arivo-languages -->

[Arivo project rules](../AGENTS.md) · [Decision and review examples](agent-workflow.md) · [Server permissions](server-permissions.md)

## Before a change

Identify the actor, the exact resource, the server that owns it and the component that executes the action. Record what you can read or change, the desired final state and how you will verify it. Use a disposable fixture with synthetic data whenever the operation affects services, storage, network access or login.

| Check | Good | Unsafe |
|---|---|---|
| Authority | Verify the session or token scope, role, target and local server policy where the action runs. | Assume that an authenticated panel user can change every connected server. |
| Identity | Resolve the approved object again before a delayed write. Reject a replacement with the same name. | Reuse a list index after refresh. |
| Separation | Keep privileged operations in the authorized executor with a narrow, validated request. | Give the web process broad OS privileges for convenience. |
| Input | Validate types, sizes, paths and allowed values. Pass explicit arguments and render external text as text. | Treat a remote reply as trusted markup or a command. |
| Exposure | Check listeners, affected interfaces, permissions and dependencies against the intended deployment. | Expose a private service to simplify a test. |
| Evidence | Use synthetic tokens and addresses. Record the operation ID, outcome and relevant redacted state. | Publish a complete request, environment, database, session cookie, private key or raw diagnostic archive. |

Review data flow through logs, errors, traces, test fixtures, screenshots, saved browser state, build artifacts and release notes. Check what each role can see. Keep secrets out of command lines. Use the approved secret store when persistence is required. Follow [private reporting](../SECURITY.md) for sensitive findings.

## Change and recovery

1. **Check the starting state.** Verify that the target still matches the reviewed object and the caller retains permission. Confirm the local policy and supported version pair. Exercise allowed, denied and revoked access in isolated tests.
2. **Prepare recovery.** For access changes, verify an independent way back and a bounded rollback before applying the change. For data changes, check the relevant backup and restoration path. Identify what cannot be undone and who may accept that risk.
3. **Apply the smallest authorized change.** Keep unrelated options and existing grants intact. Preserve operation identity across reconnects. Bound waits and concurrency. Keep cancellation and recovery reachable when supported.
4. **Verify the effect.** Check actual state on the intended target. A queued job proves submission. To prove an SSH change, establish a separate new session in the disposable guest and check effective settings. Keep the original session open through verification.
5. **Handle uncertain outcomes.** After a timeout, read the operation status and resulting state. Retry a read within a bound. Repeat a write only when its semantics and observed state make that safe. If the result is still ambiguous, report it and preserve the recovery path.
6. **Test failure.** Disconnect a simulated agent or stop the disposable test panel during the operation. Check rollback and state after restart. Never interrupt a user's server for a test.

**Example** — An SSH port change loses its response. A second write could replace a pending recovery plan. Check the original operation, the listener and access from an independent connection. If access cannot be confirmed, follow the verified rollback plan and confirm the restored state before reporting recovery.

## Cleanup

A rented VPS or an existing server is never a disposable test VM. Permission to diagnose a server gives no authority to remove its files, stop its services or “clean up” its resources.

**At creation**, keep a task-local inventory. Record the resource type, exact ID or canonical path, creator, purpose, lifetime, dependency and planned cleanup. Keep sensitive details private. Reuse an existing toolchain when safe. Prefer a unique directory, a disposable overlay over a shared base image, unique container names and isolated browser profiles. Arrange cleanup in a finalizer or trap and keep enough ownership information for interrupted runs.

**During work**, retire obsolete builds, scratch exports and guests as soon as evidence has been saved. Avoid accumulating duplicate build trees. Recheck ownership after a restart. A directory name, file age, ignore rule or reused process ID alone cannot establish ownership.

**At the end, including failure**, work through the inventory in dependency order.

1. Save requested artifacts and sufficient redacted diagnostics outside disposable storage.
2. Stop only the task's temporary workers, listeners, test agents, containers and VM processes. Check process identity, start time and working directory before stopping a stale entry.
3. Verify resolved paths against the dedicated root. Check for links, junctions, mounts, shared backing images and child worktrees before removing owned overlays, snapshots, images, seed files, profiles, builds and scratch data. Preserve pre-existing caches.
4. For a temporary Git worktree, check tracked, untracked and ignored files, publication state and the reachability of commits. Keep it when it holds the user's working copy, unpublished work or requested evidence. Use Git's worktree commands for a verified disposable checkout.
5. Recheck owned IDs, paths, active listeners and repository status. Report anything retained, why and how to identify it safely. If ownership is uncertain, leave the resource in place and flag it.

| Situation | Correct handling | Avoid |
|---|---|---|
| The QEMU test fails during boot. | Confirm the guest identity, stop that guest, preserve the redacted failure and remove its owned overlay and seed. | Deleting the base image or stopping every VM. |
| Docker leaves a test container running. | Verify its ID and task label. Remove only that container and its task-owned resources after checking references. | A global prune or removal by a broad name prefix. |
| The build directory contains other worktrees. | Remove only verified scratch files under the isolated task root. | Deleting the entire ignored directory. |
| A clean checkout is ahead of its remote. | Preserve it and report the unpublished commits. | Assuming a clean status proves delivery. |
