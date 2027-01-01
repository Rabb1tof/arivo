<a id="пользователи-ключи-api-и-mcp"></a>

# Users, API keys and MCP

<!-- arivo-languages -->
**English** · [Русский](automation.ru.md)
<!-- /arivo-languages -->

For repeat app installations, see [personal template and launch profile operations](project-templates.md).

<a id="доступ-для-человека"></a>

## Grant a person access

Invite a user in **Settings → Access → Arivo users and groups**. Select a role, servers and optionally a project and one instance. For project load metrics, select Servers and Apps. Assign log access separately. The installation owner keeps their existing password, second factor and passkeys.

Send the panel address, username and one-time code over a secure channel. The recipient has 24 hours to select **I have an invitation** and set a password. Reissuing an invitation invalidates the previous code. Changing rights or revoking access ends the member’s sessions. Users cannot grant themselves rights. You cannot delete the primary owner.

You can assign permissions through groups. On the member card, use **Effective permissions → Review action** for a particular server, project or instance. [Assign group permissions and distinguish Linux users](accounts.md).

<a id="диагностика-одного-проекта"></a>

## Diagnose a single project

In **Settings → Access → API and MCP keys**, choose **Diagnostics**. Specify expiry, node and project. For a single instance, enter its name. For multiple projects, enter comma-separated names. The scope applies to every selected server.

Select **Preview access examples**. The panel computes permissions from current rules without sending trial commands. The profile includes state, diagnostics and metric history for accessible services. Reading log contents requires a separate checkbox and node permission. The profile excludes log exports, restarts, configuration changes and other projects. For a different task, open detailed settings and review permissions again.

Copy the connection example without the key and store the key separately. Keep it out of correspondence and reports. HTTP API and MCP apply the same scope even when displaying the full specification. Expiry, permission changes and revocation apply to the next request.

<a id="подключить-агента"></a>

## Connect an agent

Check the server’s [local permissions](server-permissions.md). Even a full-access key stays within node permissions. The specification shows call formats, and `capabilities` lists available operations on selected targets. Registering a new instance and changing its launch conditions require the owner’s decision.

1. Open **Settings → Access → API and MCP keys**, also available from **Integrations → API and MCP → Configure access**. Create a key, identify who will use it and choose targets. Start with a test server.
2. Select areas and actions. **Select all areas** preserves selected servers and actions. **Full access** enables currently delegable operations on selected targets. New servers and actions require explicit addition. Connected agent restrictions remain in effect.
3. Choose how to handle changes. **Disabled** retains permitted reads only. **With approval** sends a request to the owner. **Immediately** starts the action after checks. High-risk operations still require approval. Advanced rules allow exceptions for a specific action and instance.
4. If necessary, specify allowed templates such as `uptime-kuma`. To expose all documentation, enable **Send full specification**. This leaves permissions unchanged.
5. The key appears once. Store it in the client’s secure storage. Use a separate key per agent. Connect over HTTPS externally or through a secure tunnel to the local address of a private panel. Keep keys out of chat and URL parameters.

Renaming a key or adjusting only its expiry preserves the operation list. If the key changed in another tab, reopen it and review permissions. When expanding access, check the added operations.

If the response to a key replacement is lost, check its version in the list. You cannot retrieve an issued value again. If the version changed, review the history and replace it again if you need a working key. If the panel failed to record the replacement event, the previous key stays valid until expiry or revocation.

New keys default to 90 days. Read-only keys may omit the expiry date. Write access without expiry requires the local panel administrator to grant `unlimited-writes`. Existing keys stay valid. Replacing a nonexpiring write key without this permission sets a 90-day lifetime on the new key.

**MCP address** — `https://panel.example.org/api/v1/mcp`

Arivo supports Streamable HTTP with JSON responses and the `Authorization: Bearer <key>` header. After initialization, call `capabilities` for targets and modes. The `arivo://openapi` resource returns the full contract or the permitted subset. `arivo://openapi/applications` opens the apps section. Tools such as `node_projects` accept `node`, set to `local` for the local machine. Panel operations use the `panel_` prefix. Pass the operation ID to `operation_result`.

You can select a response language for an individual HTTP API or MCP request. Send one header, `X-Arivo-Language: de` for German, `X-Arivo-Language: ru` for Russian or `X-Arivo-Language: en` for English. An API key client without this header receives English text. Unsupported or multiple languages also fall back to English. `Accept-Language` does not affect this choice.

The response language leaves profiles, destination settings, permissions and available operations intact. For example, `node_templates` returns translated descriptions with the same template ID, configuration and hash. Preserve tool names and parameter values exactly as specified.

<a id="предложение-изменений-зависимостей"></a>

## Propose dependency changes

Grant read permission in `dependencies` and `integrations` on the selected server. To propose writes, also grant change permission in `git-write`. You need a managed agent. A grant limited to one project is insufficient. The owner approves every write in panel notifications.

1. Call `node_dependencies` for the current Git `release` and `artifact`. Select packages marked `editable: true`. The executor also checks them against repository files.
2. Pass `node_dependency_branch_plan` the `node`, `id`, `release`, `artifact`, `base` with the source branch name and `changes`. A sample list item is `{"source":"requirements.txt","name":"example","version":"1.0.1","target":"1.0.2"}`. For npm, also consent to public metadata requests with `public_npm: true`. [Supported formats and restrictions](diagnostics.md#propose-an-update-on-a-new-branch).
3. Review `diff`. Pass `node_dependency_branch` the previous parameters, the unchanged `approval` object from the response, `confirm: true` and a new UUID in `request_id`. Reuse that UUID when repeating the same request. Only the owner enters the write token in the panel. Keep it out of HTTP API and MCP requests.
4. Read the result through `operation_result` using `operation_id`. On success, check `verified`, `base_current`, `branch` and `commit`. The plan’s `compare` field leads to PR or MR creation for a recognized provider. Reviewing and deploying the commit take separate actions.

The corresponding HTTP operations are `dependencies`, `dependency-branch-plan` and `dependency-branch` under `/api/v1/control/nodes/{node}/`. Specify the server ID only in the path.

<a id="прямой-вызов-api"></a>

## Call the API directly

In these examples, `ARIVO_URL` contains the panel address without a trailing slash. The client’s secure storage supplies `ARIVO_TOKEN`. Keep the token out of the example itself and leave request tracing off.

```sh
curl -fsS -H "Authorization: Bearer $ARIVO_TOKEN" "$ARIVO_URL/api/v1/control/capabilities"
curl -fsS -H "Authorization: Bearer $ARIVO_TOKEN" "$ARIVO_URL/api/v1/openapi.json"
curl -fsS -H "Authorization: Bearer $ARIVO_TOKEN" -H 'Content-Type: application/json' \
  -d '{}' "$ARIVO_URL/api/v1/control/nodes/local/projects"
```

Commands use the same handlers as the panel. Use `POST /api/v1/control/nodes/{node}/{action}` for a server and `POST /api/v1/control/panel/{action}` for the panel. Send JSON, including `{}` for calls with no parameters.

Changes require a unique UUID in `request_id` or `Idempotency-Key`. Reusing the ID with identical parameters returns the saved state. Use a new ID for a different action. After disconnection, check `GET /api/v1/control/operations/{id}`. Resolve the previous attempt before resubmitting a command under a new ID.

For `job-save`, `job-pause` and `job-delete`, the same request returns a receipt even after the job changes revision or is deleted. Reading the result requires the original authority and the same key generation. This also applies to the member inbox. After an individual permission or group change, inaccessible receipts disappear from the list and count. The owner can still verify results, including older receipts without permission details.

Arivo saves the owner’s decision and journal entry together. If the write fails before launch, the request remains `pending`. Fix the cause and return to the request under the bell. Once a command has gone out, the panel retries only saving the result. A status of `unknown` requires manual reconciliation. Check the object and log before any further action. Repeating the request with its original UUID never restarts the action.

For `panel_invite`, check the connection address and port, monitoring or management mode and agent update permission. The owner receives the approval request. Only the owner sees the one-time code in the decision dialog. API and MCP receive operation status. For `panel_invite` and `panel_disable_fleet`, the panel captures the connection list when creating the request and rechecks it on approval. If the list changes, create a new request.

[Request log settings](maintenance.md#request-log) require reading the current revision. Git connections and dependency branch creation require `node_source_access` read permission on the selected target.

For `node_bind_domains`, pass `config_version` from `node_projects` in `expected_config`. When running [without a proxy](ports.md#publish-a-container-port), check `runtime.unknown` and `runtime.running`. If the state is unknown, stop until you verify it. Set `direct_running` to the confirmed `runtime.running` value. `true` allows immediate restart. `false` permits changes only to a stopped instance. With Caddy or Traefik, omit `direct_running`. Update older agents before enabling automation.

<a id="пример-установки-uptime-kuma"></a>

## Install Uptime Kuma

- Allow reading and installation in the Apps area on a test VPS. If needed, restrict templates to `uptime-kuma` and require approval.
- List templates with `node_templates`. Use `config` from the selected entry and specify the project and instance. Check required variables, address availability and port conflicts. Enable external network access separately.
- Call `node_preview` with the target and `config`. Check `changes`, `missing` and the selected service. Preserve the template hash exactly.
- For `node_deploy`, pass the same target and `config`, the returned `hash` in `preview` and a new `request_id`. For private sources, use previously authorized connection IDs. The owner enters secrets directly in Arivo.
- On `pending`, wait for a human decision. The owner opens the bell and selects **Needs a decision**, checks the server and parameters, then approves or declines one launch. **Mark all as read** leaves requests undecided.
- After completion, check the instance through `node_projects` and `node_verify_instance` with its ID and release. Verify any external address separately.

The [VPN and proxy clients](clients.md) area supports requests to issue and revoke access. Only the owner who approved the action sees the new secret.

<a id="подтвердить-план-запуска"></a>

## Confirm the launch plan

To change settings on an existing instance, request `preview` with `edit: true`. To review a new version while retaining settings, use `project-version` with `review_targets: true`. Both workflows support the API and corresponding MCP tools. Review `launch_plan` and return `launch_guard` unchanged when confirming through `deploy`. For Compose, keep `hash` in `preview`. For updates by `update_id`, pass the returned `check`. If the contents are unconfirmed or `blocked` is `true`, resolve the issue and recalculate the plan.

The owner approves settings changes. The panel rechecks the proposal before execution. Replacing the instance or changing sources invalidates the plan. Check the previous operation’s status before trying again.

<a id="повторное-развёртывание"></a>

## Redeploy

For a new instance or settings change, send `config` and a new UUID. First call `node_preview` and review `deployment_review`. The owner sees addresses, commands, volumes, services and revision details with secret values omitted. If anything changes between review and decision, prepare a new plan.

For an update with existing settings, request `node_project_version`. For an available verified update, pass `update_id` and the exact `check` value to `node_deploy`. A `kind=settings` response requires reviewing launch parameters. The `panel_placement_review` preview accepts an optional UUID in the body or `Idempotency-Key` HTTP header. For `panel_placement_start` use a separate UUID and wait for owner approval.

When moving a background task, check `parallel_required`. If the original task keeps running, a second copy may process the same data twice. Permit concurrent execution with `confirm_parallel` only after checking queues and shared resources. Stopping the source through `panel_placement_stop` with `confirm_stop` is a separate action. Both requests show the owner the source server, destination and instance.

To edit a job, pass the latest `job.id` and `job.revision` from `panel_jobs`. If an older version returned the job without a revision, use 0. Only `panel_job_pause` changes the paused state of an existing job. When editing, starting or deleting after review, pass the current `revision`. On conflict, read the job again.

<a id="правила-очистки"></a>

## Cleanup rules

These operations require scope over the entire selected server. Fetch current rules and their revision with `node_cleanup_policy`. For a draft, send the changed `policy` to `node_cleanup_preview`. Previewing a draft leaves settings intact and gives no authorization to delete.

To save, use `node_save_cleanup` or `POST /api/v1/control/nodes/{node}/save-cleanup`. Pass `policy`, the current `revision` in `expected_revision` and a new `request_id`. Selecting `mode: "auto"` requires owner approval even in Immediate mode. Before approving, compare old and new retention periods, folders, days and times in Moscow time. Once enabled, the schedule deletes matching files without separate confirmation on each run.

For one-time deletion, request a fresh preview of the saved rules without `policy`. For a subset, first get a separate preview with `only`. Send `node_cleanup_run` the issued `confirmed`, the same `only` list if supplied, and a new `request_id`. A change to the list or saving the rules again invalidates confirmation. [Sources and limits](services-storage.md#selective-cleanup).

<a id="состояния-операций"></a>

## Operation states

If you receive `state: "unknown"`, the executor has not confirmed the result. Request operation status with the saved ID, then check the result on the server. Reconcile before creating another request for the same change. A server may already have executed a command when connectivity failed.

| Response | What to do |
|---|---|
| 200 | Read the result or the state of a previously accepted request. |
| 202 | Wait for approval or completion. Save `operation_id`. |
| 400 | Check parameters, server state, version or approval expiry. |
| 401 | Check key expiry. After rotation the old value stops working immediately. |
| 403 | Check access to the operation, area and target, including the agent mode. |

A plan lasts 15 minutes. Unapproved requests expire on panel restart. Check the server and journal for interrupted operations with unknown outcomes. History retains operation details without the original request, passwords or variable values. Sign-in, owner credential changes, issuing panel keys and approvals use the human interface.
