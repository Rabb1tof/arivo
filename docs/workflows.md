<a id="подготовка-серверов-и-автоматизация"></a>

# Server setup and automation

<!-- arivo-languages -->
**English** · [Русский](workflows.ru.md)
<!-- /arivo-languages -->

Use a profile for a one-time review of differences from desired settings. A rule waits for a condition. A plan runs tasks in order and stops on problems. All three record history under **Log → Events**.

<a id="работа-участника-команды"></a>

## As a team member

Open **Overview → Automation**. This button appears when permissions allow it. Select a server in the overview. The page shows only sections covered by your assignment. Members cannot open the overall task list or owner’s journal.

- **On an event** shows your rules. For a disk check, one assignment must include server status reading and permission to test the condition. Restart also requires access to the service and permission to restart it. With test-only access, the check saves no rule and starts no action.
- **Profiles** shows the owner’s shared definitions and your own profiles. To compare a profile without access to the entire catalog, request its code from the owner’s profile editor. Specify a server and optionally an instance. Backup choices exclude hidden instances. Approve changes separately if they rely on different group grants.
- **Maintenance** shows your plan or indicates that the slot is occupied. Only the author and owners see a plan’s contents and result. For a shared plan, one assignment must cover every server in the panel. With read access only to a node’s settings you can check readiness.

All necessary permissions, including nested actions, must come from one individual assignment or group. The owner receives requests for risky operations. The panel shows pending status until a decision. Open **My requests** or the bell and select **Refresh** after the decision. Repeating the same command in the same form after a lost response reuses the original request ID.

<a id="применить-профиль-после-подключения-сервера"></a>

## Apply a profile after connecting a server

1. Select **Servers → Profiles → New profile**. Include only required settings. You can add up to 12 catalog components, history recording interval, retention and load thresholds.
2. For backups, set the schedule and time zone. Review upcoming runs. Configure storage and access on the destination server separately. Applying the profile checks the target, release and running state. Save the [backup schedule](backups.md) again after changing storage or operating mode.
3. Open **Apply profile** on the connected server card. Check the name and select **Compare**. For backups specify a Compose instance on this machine.
4. Under **Local exceptions**, select settings the profile should leave alone on this server. Save your selection. Exceptions apply only to this profile and server pair.
5. Select changes, choose **Review selection** and check the effects. Upon confirmation, Arivo applies the selected steps in order, then compares values again.

Another comparison reveals differences after manual edits. Changing settings, packages or exceptions invalidates the previous comparison. On error, completed changes remain. Open a fresh comparison to continue.

Before writing retention settings, the panel verifies the cleanup rule revision. If someone saves the rules again while the profile runs, even with identical values, Arivo stops further steps and reports how many have been verified.

Profiles exclude SSH keys, invitations, passwords, recipient addresses and instance IDs. Change retention manually when automatic cleanup is active. Existing backup schedules stay intact. Proxy configuration and temporary SSH access have separate workflows with connection checks. Applying a profile never grants access or switches networking automatically. Removing a profile keeps existing server settings and tasks.

<a id="действие-после-события"></a>

## Act on an event

Select an event and action under **Maintenance → Jobs → Add job → On an event**, or use **Create rule** directly. Start with **Check without running**.

| Event | Available actions | What to check |
| --- | --- | --- |
| External service or container stopped | Notify or attempt one restart | The owner must allow restart or management for that specific service |
| Disk usage reaches the configured percentage | Notify or request cleanup | The owner decides on deletion under the bell. Report only mode blocks deletion |
| Updates available | Notify | Requires a recent snapshot from the update center. Deferred versions are excluded |

Checks run once per minute. The wait starts with the first reading. Missing samples cannot establish a lasting failure. For example, choose a two-minute wait and 60 minutes between triggers. A prolonged failure requests one restart. To trigger again, the service must recover and then stop again after the interval. Update checks track changes in the set of available versions.

Disk checks use measurement time. Rereading a summary with the same sample leaves the time above threshold unchanged. A reboot, gap of more than 90 seconds between readings or clock adjustment backward resets the timer. If the cleanup list is incomplete, open the preview manually.

Test and live triggers are tracked separately. Editing a rule keeps the restriction from its last live run. When upgrading from a build that counted both modes together, the previous interval may remain in effect until it expires.

For new installations choose **Notify**. If automatic restart is needed, the target server’s administrator enables it with `sudo arivo settings --enable auto-restart`. If service management is off too, specify `--enable services,auto-restart`. The owner then enables restart for that service in its settings and saves the rule. To confirm each attempt, keep **Ask for approval first** on.

If inventory is partial, the agent is unavailable or status is unknown, the active rule reports a missed sample. On confirmed failure, the executor rechecks the exact target and starts the stopped service. An already running service keeps running. Successful exit is expected for a systemd one-time service (`oneshot`). It can start again only on explicit failure.

**Test mode** defaults to on. It records the trigger decision without performing the action or sending external messages. Manual checks respect both wait time and frequency limits. The rule card shows the trigger reason and result. For external delivery, enable relevant categories on this server under **Integrations → Alerts**. Failed attempts appear under the bell and in configured urgent alerts.

Rules depend on their author’s current authority and local server permissions. A permission change, key expiry or revocation stops the action. Arivo checks current state and permissions before approval. Stopping a rule cancels pending requests. Rules cannot approve on the owner’s behalf.

When disconnecting an agent, the panel lists associated rules. Revoking access stops them and cancels outstanding requests. Owners can remove these records under **Maintenance → Jobs → Rules for disconnected servers**. For a new connection, even one with the same name, create a new rule on the intended server.

<a id="обслуживание-нескольких-серверов"></a>

## Maintain multiple servers

1. Open **Maintenance → Jobs → One-time maintenance**. Choose up to eight connected servers. Use **Move up** and **Move down** to reorder them.
2. For each server, select services to monitor, backup and restore checks, system packages, app updates and recipients. With no actions selected, Arivo only checks connectivity and free space. Routine tasks and manual controls remain available.
3. Specify minimum free space on the server’s root partition (`/`) and the window for starting steps. A blank date means start on confirmation. The window can last up to four hours within the next seven days. Deferred maintenance appears in the main task list and runs through the panel scheduler.
4. Select **Review plan**. The preview shows package dependencies, order, recipients and possible downtime. Installation, backups and restarts wait for your confirmation.
5. If you select both backup and update for an app, Arivo first backs up the current release and tests data recovery. Only then can it recheck versions and update the app. This plan needs agent 0.18 or later. Prepare a new plan if storage, release or running state changes before execution.
6. On failure, open the step, inspect the log and resolve the cause. **Resume** rechecks the current state. After a confirmed installation, only verification repeats. After a lost response, Arivo identifies the request by its saved ID. If versions, recipients or permissions change, or the window ends, cancel the remaining work and recalculate.

When paused, check the current step’s result.

- **Command never sent** (`recovery: not_started`). After fixing the cause, select **Resume**. Arivo creates a new request only after reviewing the plan again and confirming continuation.
- **Result unconfirmed** (`recovery: unknown`). Select **Verify and resume**. The panel only reads the saved result using the previous ID and verifies the parameters. It never resends that step’s command. If the server or agent cannot confirm the outcome, check manually, cancel remaining steps and approve a new plan separately.
- **Action already applied** (`recovery: applied`). On resumption, Arivo verifies the result without repeating installation, backup creation or app update.

An action already in progress finishes normally. **Pause** prevents the next step from starting. Always request reboots separately through **Maintenance → Updates → System packages**. The panel waits for the server to return when necessary. Incompatible database and OS changes have no automatic rollback.

Choose recipients from configured summary channels. Each server sends its result only to the selected recipients. If an address or access changes, the panel never forwards details to a new address automatically. The summary remains in the journal.

<a id="доступ-из-api-и-mcp"></a>

## API and MCP access

The [access guide](automation.md) covers connection and one-time decisions. For HTTP use `/api/v1/control/panel/<action>`. In MCP, prefix the operation name with `panel_` and replace hyphens with underscores.

| Area | Reads | Writes |
| --- | --- | --- |
| `profiles` | `profile-list`, `profile-review` | `profile-save`, `profile-exceptions`, `profile-apply`, `profile-delete` |
| `triggers` | `trigger-list`, `trigger-test` | `trigger-save`, `trigger-check`, `trigger-pause`, `trigger-delete` |
| `maintenance` | `care-options`, `care-plan`, `care-status` | `care-start`, `care-resume`, `care-stop` |

Automation access alone grants no permission for services, package installation, backups or updates. Nested operations also require authorization, including allowed components and all selected servers. For key-based control, the panel sends risky changes for human approval. Give each change a distinct `request_id` and retain it until you get a result. If the response goes missing, request operation status.

- For `profile-apply`, pass `id`, `node`, `created` and `plan` from the comparison, an `only` array of keys and `confirm=true`. If needed, use the same `instance`. To change local exceptions, pass `exceptions` to `profile-exceptions` and compare again.
- For `trigger-test` and `trigger-save`, supply `node` and `rule`. For later actions, get current `id` and `generation` from `trigger-list`. You can check a real node condition without running the action even with test mode off.
- For `care-plan`, pass an array of `servers`. To start, return the fields from `spec` unchanged, the plan `id` and `confirm=true`. If service may be affected, also pass `impact=true`. To resume or stop, use current `id` and `cycle` from `care-status`. The preview lasts 15 minutes.
- `care-stop` pauses an active plan. Entering a paused state changes `cycle`, including after a failure, panel restart or end of the window. To cancel remaining steps, request status again and separately confirm `care-stop` with the new `cycle`.

Example of a read-only disk rule check with `panel_trigger_test`

```json
{
  "node": "local",
  "rule": {
    "name": "Low disk space",
    "signal": "disk",
    "threshold": 85,
    "action": "notify",
    "delay": 2,
    "cooldown": 60,
    "dry_run": true
  }
}
```

Example of a space check on one node through `panel_care_plan`

```json
{
  "servers": [{"node": "local"}],
  "min_free_mib": 512
}
```
