<a id="переход-на-arivo-0180-rc2"></a>

# Upgrade to Arivo 0.18.0-rc.2

<!-- arivo-languages -->
**English** · [Русский](review-0.18-rc2.ru.md)
<!-- /arivo-languages -->

This prerelease includes the [rc.1 changes](review-0.18.md). Update a running panel through **About → Updates · Panel and agents → Prereleases**. For a first installation see the [installation guide](installation.md).

> [!IMPORTANT]
> Before upgrading, make an independent backup of the panel configuration and database. The data format changed. Manual rollback to rc.1 is blocked. Emergency recovery after startup failure is separate. [Update and recovery steps](release-channels.md).

<a id="сразу-после-обновления"></a>

## Immediately after upgrading

1. **Check versions.** Update the panel first, then the agents. On servers still running older versions, some actions remain unavailable until you update their agents.
2. **Resume required backups.** Open **Maintenance → Jobs**. For each existing job marked **Verification required**, verify the instance, destination and consent to downtime. Save to bind it to a specific installation. Active schedules start working after save. For paused jobs, select **Resume** separately. If an app was deleted and recreated under the same name, verify again. [Schedules and restore checks](backups.md).
3. **Choose cleanup sources.** Prior permissions persist. The new `host-cleanup` permission defaults to off for existing servers. To manage Linux logs, the APT cache or app folders, enable it locally on the intended machine with `sudo arivo settings --enable host-cleanup`. Deletion also requires `cleanup`, with `auto-cleanup` for scheduled deletion. [Check permissions](server-permissions.md).

<a id="как-освободить-место"></a>

## Free up space

Under **Maintenance → Disks and cleanup → Configure cleanup**, start in **Report only** mode. Enter Moscow time, for example **17:47**, choose sources and select **Check without saving**. Once saved, the card shows the next run and latest result, including when there is nothing to delete.

| Log location | Management |
| --- | --- |
| Program writes to a systemd service’s standard output | **System journal**. Rotation and retention affect all services on the server, including SSH. |
| Service writes to `/var/log` | **Service logs**. Old rotated files qualify, including uncompressed ones. |
| Program writes a separate file | **App folders → Add folder**. Enter a directory such as `/srv/shop/logs`. Arivo skips links and files open during verification. |
| Docker or Compose | **Services → Containers → Log retention**. For a managed container verify driver, size and file count. New limits apply on confirmed recreation. Downtime is possible. |

For one-time deletion, choose **Manual, no schedule**, save rules and open **Preview cleanup**. Select the desired rows. Saving rules again invalidates prior confirmation. For regular deletion, choose the separate **Automatic cleanup** mode.

[Retention and exclusions](services-storage.md#selective-cleanup) · [Docker and Compose log rotation](deploy.md#docker-and-compose-log-rotation)

<a id="как-дать-доступ-к-серверу"></a>

## Grant server access

- In **Servers → Linux users** select **Add SSH key** beside the user. When creating a Bash user, you can choose **Add an SSH key after creation** immediately. Paste the public line or upload `.pub`. Leave the private key with the recipient.
- If Arivo is not configured for key issuance, the wizard helps connect a separate key source. Keep a working SSH session open until you verify sign-in in another window. [When root can perform initial setup](ssh.md#prepare-the-server).
- Use a server IP and port reachable from your device for the connection command. Rule diagnostics account for client address without starting a session. For browser access, open **Servers → SSH access → Web terminal**. [Sign-in requirements](ssh.md#terminal).
- Before recreating an empty group whose deletion Arivo confirmed, review rules referencing its name. The new group gets a different GID. For deletion on an earlier version without confirmation, choose a different name. [Users and groups](accounts.md#linux-users).

<a id="где-увидеть-обращения-и-уведомления"></a>

## View requests and notifications

Under **Log → Requests**, expand a group of similar requests. Each retains its time, status and duration. Partial address and path masking can make different requests look alike. Enable client recognition for program, version and platform details. The owner separately enables User-Agent string storage. The client itself supplies these details. [Recognition and retention limits](maintenance.md#request-log).

Under **SSH access → Open SSH protection → SSH notifications**, select successful sign-in alerts. Event time can differ from delivery time. Show routine executor starts in the system journal separately. Errors remain visible.

<a id="что-входит-в-проверку"></a>

## What the checks cover

- Launch from a verified commit, restart after interruption, preservation of published paths and restoration of Compose addresses during backup.
- Rechecking existing snapshots and protecting the latest usable backup and volumes during an incomplete move.
- Rereading operator and owner permissions, two-tab conflict on key edits, cleanup rule confirmation through API and MCP.
- Real OpenSSH sessions and Linux journal in disposable Ubuntu. Browser checks against a running panel and controlled responses run separately.

[Issues](roadmap.md) · [Reproducible checks](../tests/README.md) · [Release history](../CHANGELOG.md) · [Stable channel restriction](https://github.com/Rabb1tof/arivo/issues/116)
