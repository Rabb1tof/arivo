<a id="службы-диски-и-очистка"></a>

# Services, disks and cleanup

<!-- arivo-languages -->
**English** · [Русский](services-storage.ru.md)
<!-- /arivo-languages -->

<a id="включить-историю-без-управления"></a>

## Enable history without control

Under **Services**, open the menu for the container or service and select **Configure monitoring**. If management is also available, open **Service settings**. Enable **Record resource history** and choose **Save**. Arivo apps get history automatically. The **Monitoring** tab lists selected objects.

For history on a connected agent, enable management when connecting and grant only local `monitoring` permission. `services` already includes this capability. Recording history grants no permission to issue commands. Restarting also requires `services` on the node and permission for that specific object.

For a disabled action, expand the explanation beside it or select **?** near the button. If a local permission is missing, the owner sees the server name and exact command. Select **Check again** after a permission change. For missing role permissions, contact the panel owner.

<a id="найти-контейнер-и-открыть-журнал"></a>

## Find a container and open its log

In **Services → Containers**, enter a name, tagged image, ID prefix, domain of a verified route or exact port. For example, `8080/tcp` matches `127.0.0.1:8080 → 80/tcp`. Select **Logs** beside the desired replica. Pausing stops reading and keeps your selection. **All services** and browser Back restore the list selection. Download permission is checked separately.

The time above the list indicates when Docker was queried. After a disconnect or partial response, refresh before making changes. An older agent may omit exact IDs or health results. Update the agent before managing containers. “Running” describes a process. Docker may still be waiting for readiness, reporting a failure or have no health check. External domain checks appear separately on the card.

The [basic profile](server-permissions.md#whats-available-after-installation) lets you read logs for apps started through Arivo. Container checks compare the full ID, image and installed release. System service checks compare the file and release command. On mismatch, refresh inventory and verify the app. For logs of third-party resources, the server and panel itself, a local administrator separately enables `logs`. Linking external Compose grants no log access.

<a id="разобрать-внешний-compose"></a>

## Inspect external Compose

In **Services → Containers**, choose **Group by project**. Arivo groups by server, engine and Compose labels. Names may differ from YAML service names. Similar names without labels cannot establish membership. Stopped replicas remain listed. Expand a project to open the whole service log or one replica. Search shows matching counts alongside group totals. Return to **List all** to sort by resource use.

Reasons appear per replica. A service counts once even with multiple reasons. One-time commands, uncertain roles and missing information never create artificial failures. Code 137 alone cannot establish memory exhaustion. **Nearby logs** shows retained lines for the selected ID from five minutes before to five minutes after exit. Events open over a wider interval.

On the card, compare the internal port, node binding and domains. Opening a published port checks ID, address, protocol and both port numbers. An image-declared port alone provides no external access. Addresses 0.0.0.0 and :: refer to server interfaces and say nothing about internet reachability.

Under **Container data**, expand a volume, directory or temporary storage. The consumer list includes stopped containers. For a local volume, look up its latest disk measurement by storage identity. Reading the card starts no disk scan. Lack of other visible consumers cannot prove a volume is unused. A successful restore test for a matching instance name cannot verify this exact volume.

<a id="сопоставить-журналы"></a>

## Compare logs

Compose **Project logs** starts with no selection. Select frontend, then db. Both services appear in one stream. Select frontend again to keep only the database. Clearing the last selection stops reading. Opening from a particular replica selects only its ID. A service group offers all its replicas, removable individually. **Check containers** refreshes an entire service to include new replicas. Individually selected replicas are never replaced automatically.

Choose an interval, message level and text. The combined feed uses UTC. History returns up to 250 recent lines and 96 KiB per source, with up to three concurrent reads. The feed shows up to 1,000 filtered lines from a bounded buffer. **Follow** connects to running containers. A node supports up to four distinct live streams. Readers of one source can share a stream. Beyond the limit, history remains available for the full selection. Completed jobs consume no live stream.

Pausing or hiding the tab suspends new stream reads. Entries written only to an app’s own file may be absent from Docker. External drivers and rotation can also limit history. Exports require separate permission. Arivo creates a fresh file for the selected sources and line count, without applying the on-screen interval or text filter.

<a id="служба-не-поднялась-после-перезагрузки"></a>

## A service failed to start after reboot

1. Select the server, open **Services → System services** and find the service by name. This filter also shows installed services that systemd has yet to load.
2. Select the name and compare **Now** and **Start at boot**. A running process with autostart off may stay down after reboot. Enabling autostart leaves the current process state unchanged.
3. Check the last exit code or signal and open **All logs**. The card shows related TCP/UDP ports, dependencies and the timer’s last and next runs. A listening port alone tells you nothing about access from the internet.
4. For third-party services the owner selects **Settings → Resource access → Management**. Resolve the cause, start the service, check its state and configure autostart. A `static` service has no separate switch. Check which dependency, socket or timer starts it.
5. For resource restrictions, open **Edit limits**. Compare previous and proposed values. After applying, Arivo rereads systemd properties. **Action history** stores results and confirmed changes.

| Field | Meaning |
| --- | --- |
| CPU | 100% equals one core. Allowed range 5–102400%. |
| Memory threshold | `MemoryHigh` in MiB, minimum 32 MiB. The system throttles memory use. Hard limit `MemoryMax` stays unchanged. |
| Tasks | `TasksMax` limits processes and threads. Minimum 16, above the current task count and no more than 4 million. |

An empty field keeps the existing value. Zero removes the selected limit. Changes take effect immediately and persist across reboots. Reducing limits can slow an app. Counter availability depends on systemd and cgroup controllers. Missing counters have no numeric estimate.

Timers are read-only. Systemd timers continue independently of Arivo scheduling. Manage Arivo instances on the project card. Regular service control is blocked for critical services including SSH, networking and the panel itself.

<a id="куда-делось-место"></a>

## Find what used the space

Open **Maintenance → Disks and cleanup** and select **Measure**. The first reading shows size. A comparison appears after the next successful measurement of the same object. **Measurement schedule** opens the standard scheduler with **Measure disk usage growth** selected. Start with one run every few hours. You can enable result notifications in the job itself.

Free space thresholds in rules and maintenance plans use the host root partition `/`. A Docker panel gets this reading from the host executor. Arivo and Docker data directories are listed separately. They may share a partition or use different ones. Without a current host reading, the panel warns and pauses maintenance that depends on free space.

- **Partitions** lists mount points, filesystem types, available bytes and inodes. Exhausting inodes can prevent file creation even with free bytes remaining. The system may reserve some space.
- **Docker volumes** are measured separately from release directories. Arivo checks instance association using the current Compose manifest, volume name and both Docker labels. A name prefix alone is insufficient. External drivers and nonstandard mounts are skipped.
- **App files** lists working directories and releases. An image with no local working files may lack a directory.
- **Logs** includes `/var/log`, its `journal` subdirectory separately and any in-memory journal. The parent size already includes the subdirectory. Avoid summing every report row.

Arivo excludes home directories, network storage and arbitrary request paths. Scans run at low CPU and I/O priority, one directory at a time, for up to 3 seconds per directory and 12 seconds overall. A pass checks up to 12 directories from a list of up to 256 objects, prioritizing managed volumes. The next measurement continues any remaining queue. Until a new result is available, the previous successful size and timestamp remain visible. Missing counters never appear as zero.

Growth history uses the last reading per hour, capped at 240 points over the last 30 days. A rate estimate requires at least four readings spanning at least 24 hours. Time to a full partition appears with steady growth over at least three intervals and a good linear fit (R² of 0.7 or higher). Predictions beyond 3,650 days are hidden. The estimate never triggers cleanup.

<a id="выборочная-очистка"></a>

## Selective cleanup

**Measure** records readings without deleting anything. **Free up space** shows candidates and estimates. Review the server, scope, age and list before confirming. Arivo calculates changes in free space from filesystem readings that concurrent writes can affect. After an error, open history and measure again. **Limit growth** explains where to configure Docker, systemd and app file rotation.

**Show measurement schedule** displays the time zone, next run and latest result of a separate task. Cleanup rules use Europe/Moscow. **Report only** saves details about eligible files. Automatic cleanup requires explicit selection and local permission.

Open **Maintenance → Disks and cleanup → Configure cleanup**. Choose the server at the top of the menu. Existing Arivo rules never select new system files automatically.

You can also start on an app card or the **All logs** page. Select **Log retention**. For systemd services, Arivo explains the system journal and individual files. For containers, it shows Docker settings. In **Services → Containers**, find a managed instance by project name or technical container name.

![Select sources and retention for a daily report](cleanup.png)

*Russian interface from an earlier build.*

| What takes space | Where to configure it and what happens |
| --- | --- |
| Linux services and apps running under systemd | **System journal**. The server closes current journals, creates new ones and removes old archives with [journalctl](https://www.freedesktop.org/software/systemd/man/latest/journalctl.html#--vacuum-size=). |
| Regular service logs | **Service logs**. Checks `/var/log` and its immediate subdirectories. Examples include `syslog.2.gz`, `access.log.1`, `app.log.old` and `app.log-20261215`. Compression is optional. Excludes active `.log` files, binary sign-in logs, authentication and audit files. |
| App logs written to files | **Add folder → Logs including .log**. For example, `/srv/shop/logs`. Checks old rotated files and closed `.log` files. For continuous writes configure rotation in the app or via [logrotate](https://manpages.ubuntu.com/manpages/noble/man8/logrotate.8.html). |
| Temporary app files | **Add folder → Temporary files** in `/srv/shop/tmp` for `.tmp`, `.part` and `.temp`. For `.cache` files choose **.cache files** and folder `/opt/shop/cache`. |
| Downloaded OS packages | **APT package cache**. Removes old `.deb` files from `/var/cache/apt/archives`. Installed packages stay on the server. Cleanup may be unavailable while APT runs. |
| Container logs | **Services → Containers → Log retention**. For `json-file` and `local` set [file size and count](deploy.md#docker-and-compose-log-rotation). [Docker](https://docs.docker.com/engine/logging/drivers/json-file/) manages these logs. Limit changes apply upon container recreation. For `journald`, use the system journal. |
| Arivo files and builds | **Arivo archives** covers only `.log.gz` and `.log.old` in `/var/lib/arivo-executor/archives`. **Temporary Arivo files** includes `.part` and `.tmp` in the internal cache and incomplete builds. Select images and old app releases separately. |

> [!IMPORTANT]
> System journal cleanup affects **the entire server**, including SSH and networking. Choose retention according to audit requirements. Systemd deletes entire files. Total journal size differs from the space you will recover. Even after rotation, the space recovered can be zero.

<a id="проверить-и-удалить-вручную"></a>

### Review and delete manually

1. Select **Manual, no schedule**. Choose sources and set how many full days of files to retain. For new system sources on an existing installation, the local administrator enables `host-cleanup` through `sudo arivo settings`. Deletion also requires `cleanup`.
2. Select **Check without saving**. Expand the list. This calculates a draft. To proceed, select **Save**, then **Preview cleanup**.
3. Review names, ages and sizes. Keep only the desired objects selected. The system journal row represents a separate action on logs from all services. Each pass offers up to 1,000 actions.
4. Select **Clean up…** and review the confirmation list. The server rechecks objects and rules. If the set changes or rules are saved again, obtain a new preview. Deletion is irreversible.

**Continue review** opens the next part of the list. Each pass checks up to 10,000 entries in each Arivo archive and temporary file directory. For Docker, the executor first excludes images protected by saved releases, then checks use and age for up to 64 remaining images per pass. Even if the first page is empty, subsequent pages may contain eligible objects. Selections apply only to the current page. Restart browsing after deletion or changes to the image list or bindings.

After losing a response, select **Refresh state**. Check cleanup history, files and the system journal. Confirm another deletion only after a new preview.

Specify up to 12 individual app directories under `/srv` or `/opt`. A directory must end with `logs` or `log`, `tmp` or `temp`, or `cache` according to its selected type. Choose a local directory. Checks stop at an intervening disk or directory mount between `/srv` or `/opt` and that directory. Subdirectories are excluded. Arivo skips links, files open at check time and unsuitable names. Select only directories where the app can recreate removed files. Path patterns and arbitrary disk deletion are unsupported.

Application version cleanup preserves the running, previous and three most recent releases. It excludes systemd working directories that may contain user data. Untagged, unused Docker images are eligible only when confirmed to belong to Arivo. Shared image layers may stay on disk. Manage volumes and backups separately.

<a id="назначить-ежедневный-отчёт-или-автоочистку"></a>

### Schedule a daily report or automatic cleanup

For the first run, select **Report only → Daily**, enter a time such as **17:47 MSK** and select **Save**. The schedule card shows the next date. All times on this card use Moscow time (UTC+3) regardless of device time zone. Saving at 17:47:02 schedules the next 17:47 run for tomorrow. You can close the browser.

Review **Cleanup schedule** and **Cleanup history**. They show the time, result or reason for a skip. No eligible files is a distinct outcome. A missed report can run later within 24 hours. Reports delete nothing. Switch to manual mode for one-time cleanup.

For a partial scan, the automatic job handles only the first page. Review remaining files manually. The panel distinguishes rejection before deletion, interrupted cleanup and a lost response. None triggers an automatic retry. Turning off scheduling preserves the previous time for future setup.

Regular deletion requires `cleanup` and `auto-cleanup` plus `host-cleanup` for system sources. Enable only necessary [local permissions](server-permissions.md). Select **Automatic cleanup**, time and sources. Choose **Review automatic cleanup**. After review, select **Save automatic cleanup**. Each run rechecks the contents. A missed window never authorizes late deletion. If execution already started, wait for the result. For an unknown outcome, check files and the journal first.

**Measurement schedule** updates disk usage. [One-time maintenance](workflows.md#maintain-multiple-servers) combines checks, backups and updates across multiple servers. Both are separate from cleanup rules.

<a id="расширенные-настройки"></a>

## Advanced settings

If the utility is missing, open **Drives and SMART → Install smartmontools**. Verify server and dependencies in the [installation plan](system-updates.md), then confirm changes. Arivo requests SMART again after installation. Reinstalling the package cannot expose physical disks hidden by the hypervisor. Automation needs separate permissions for disk diagnostics and installing `smartmontools`.

**Drives and SMART** requests available SMART details from the server. This requires `smartctl` from `smartmontools` and device support. Information may be missing on VMs, behind RAID controllers or for sleeping disks. Missing data leaves drive health unconfirmed. Arivo omits serial numbers and raw tool output.

The same dialog supports a read-only mount of an ext4 partition already prepared by an administrator. The following format works in `/etc/fstab`. The UUID and directory are examples.

```text
UUID=<partition-uuid> /mnt/archive ext4 noauto,ro,nosuid,nodev,noexec,noload 0 0
```

Use an empty root-owned directory with no links and no write access for group or others. Choose a simple name of Latin letters, digits and underscores. After the configuration change, the administrator reloads systemd units. Arivo checks the inactive unit created by the standard generator from `/etc/fstab` and verifies the actual device by UUID. Starting requires confirmation. Afterward, Arivo checks the mount point, device and flags.

Use this mode only on a known healthy partition. `noload` prevents ext4 journal replay. After an unclean unmount, the administrator handles filesystem checks and recovery separately. The panel never edits `fstab`, formats or repartitions disks or unmounts active volumes.

<a id="права-api-и-mcp"></a>

## API and MCP permissions

See the [automation guide](automation.md) for authorization and approvals. HTTP uses `/api/v1/control/nodes/{node}/<action>`. MCP names start with `node_` and replace hyphens with underscores. Use your key to read the exact OpenAPI schema and required fields, including `request_id`. Retain the original ID when repeating the same action.

| Operations | Area and permission | Conditions |
| --- | --- | --- |
| `unit-info` | `services / read` | `id` such as `systemd:worker.service` |
| `unit-plan` | `systemd / read` | For an authorized service choose `enable`, `disable` or `limits` with numeric `cpu_percent`, `memory_high_mib` and `tasks_max` |
| `unit-apply` | `systemd / change` | Same request with `plan`, `confirm=true` and human approval |
| `disk-overview`, `disk-history` | `disks / read` | For history pass `key` from the report |
| `disk-scan` | `disks / change` | A job with `action=disks` also requires scheduler permission |
| `disk-devices` | `disks / read` | Manually request SMART data and prepared mount points on a managed node |
| `disk-mount-plan`, `disk-mount` | `mounts / read`, `mounts / change` | `target` from the prepared list. Mounting also requires `plan`, `confirm=true` and human approval |
| `cleanup-policy`, `save-cleanup` | `servers / read`, `servers / change` | Verify `policy` and `revision`. For changes, pass `policy` and current `expected_revision`. Automatic deletion requires owner approval. |
| `cleanup-preview`, `cleanup-run` | `servers / read`, `servers / delete` | For a subset, pass an identical `only` array during review and execution, then `confirmed` from the selected preview. Deletion requires human approval |

If `cleanup-preview` returns `incomplete=true`, pass `next_cursor` unchanged as `cursor` for the next page. Use that same `cursor` when checking the selection and in `cleanup-run` for this page. After deletion, request the first page again. Update the agent and executor before using pagination.

Disk and system service actions require scope over the entire server. A project-specific key grants no access beyond that project. For new operations on remote servers, update the agent to a compatible version.
