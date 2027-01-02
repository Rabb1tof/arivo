<a id="работа-с-сервером"></a>

# Operate a server

<!-- arivo-languages -->
**English** · [Русский](operations.ru.md)
<!-- /arivo-languages -->

<a id="что-внутри"></a>

## What’s available

- **Monitoring.** In Services, select **CPU**, **Memory**, **Read** or **Write** to find the busiest systemd services and Docker containers. A second selection reverses sorting and a third restores the original order. The list refreshes with metrics. Rates appear after two readings. A dash indicates a counter is unavailable. Arivo continuously records history for the VPS and projects. Enable it separately for other services. Restart requires separate permission.
- **Logs.** Server logs shows recent system journal entries for the current boot and live updates. Open individual streams for services and apps. Use search, filters and pause. **Download logs** saves the last 500, 2,000 or 10,000 lines without current filters. Arivo logs includes the panel and certificate issuance in either installation mode. Find container logs in the service menu and the latest image build log in the project or failure event. Size is limited, and truncated files are marked. Check for personal data and secrets before sharing.
- **Service messages.** By default, the system journal view hides routine systemd messages about Arivo executor startup and successful shutdown. Errors and UFW entries stay visible. Choose **Show service messages** to include ordinary starts. Search includes them automatically. The switch leaves retention and downloads unchanged. **Disks and cleanup** links to storage settings. New installations use [systemd log level](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#LogLevelMax=) `notice` for the executor service. Other services retain their levels. Binary-only updates keep the previous unit file.
- **Security.** The home page shows successful and denied sign-ins over 24 hours. Events include the result, reason, username, IP and sign-in method when available. Denials display the entered username. Behind managed Caddy or Traefik, the log shows the client address that reached the proxy. Through an SSH tunnel or external proxy, it shows the nearest connection. Older entries may lack these fields.
- **[Domains and HTTPS](domains.md).** Under **Domains**, store unassigned names, choose a subdomain zone and assign addresses in batches. In **Domains → Panel**, connect names for Arivo sign-in. The panel and each instance support up to 128 domains, a primary name and redirects. When ports 80 and 443 are free, the selected proxy requests certificates for bound domains automatically. The guide covers DNS examples, moving a live site, external proxies and the local `.test` zone.
- **[Network → Ports](ports.md).** View listening TCP and UDP ports, addresses, processes, Docker mappings and active UFW rules. Before changes, verify SSH access, read the warning and confirm the plan. If connectivity drops, the server rolls back an unconfirmed change.
- **[Proxies and routes](proxy.md).** Assign domains to projects and selected external containers or services. Traefik can pass encrypted TLS through using an exact SNI name. The destination service supplies the certificate.
- **Alerts.** Configure Telegram, Discord, SMTP and HTTPS webhooks. Set load thresholds, traffic limits, scheduled reports and retries per server. Daily reports require at least one connected recipient. In Telegram send the bot `/start`. Buttons open sections in the same message. Event notifications arrive separately. The menu is read-only and available only in the specified private chat. Send `/help` for commands.
- **Maintenance.** Preview cleanup, select report mode, schedule runs and protect active releases. Sign-in and firewall events depend on sources available in the system journal.

<a id="проверить-операцию-после-потери-связи"></a>

### Verify an operation after losing connectivity

Open **Operations** in the header. For the selected node, owners see the latest object receipts and shared plans. Members see requests they can access. Awaiting approval differs from command acceptance. If a response goes missing, open the same panel from another device and select **Check result**. This rereads the saved outcome. If still unknown, verify object state and events before starting again. Review each node’s row separately.

Under **Notifications → Problems**, repeated container failures are grouped by node, ID and check type. Expand markers to see timestamps. Reading a notification leaves incident state unchanged. History is also available on another device. External channels retain their own delivery rules. Matching times alone cannot confirm delivery.

The timeline separates Docker observations from Arivo actions. For panel launches, compare operation and container IDs. Engine history is limited, so disconnections or overflow can leave gaps. The timeline omits app log contents.

<a id="telegram-и-discord"></a>

### Telegram and Discord

Edit settings in **Integrations → Telegram → Settings** without reentering the token.

- **Menu.** Send `/start` to open a new menu even after clearing the chat. Buttons and other commands update the current message. To move from an image to text, Arivo first sends a new menu. Handled errors, events and daily reports remain separate messages.
- **Delete commands after replying** is on by default. Arivo requests deletion only after confirming the reply. In private chat it removes recognized commands without arguments. Forwarded messages and messages with extra text remain. On menu replacement, the bot also tries to remove the old menu. [Telegram restrictions](https://core.telegram.org/bots/api#deletemessages) may prevent cleanup.
- Enable **Server card and charts** separately for Telegram and Discord. In Telegram, `/start` displays a card with current load. `/status` and the daily report include CPU, memory and disk. `/cpu`, `/ram`, `/disk` and `/traffic` have individual charts. The traffic chart shows receive and transmit rates. Its text also includes the 30-day total.
- In **Integrations → Discord → Settings**, enable images and choose **Send test** to see a card. For a daily chart select Discord as a summary recipient under **Alerts**. The integration uses a [Discord webhook with delivery confirmation](https://docs.discord.com/developers/resources/webhook#execute-webhook).

In Telegram, open **Servers** or send `/nodes`. The first lines show overall load, followed by each node’s details and selection buttons. After selecting a server, commands `/status`, `/cpu`, `/ram`, `/disk`, `/traffic`, `/top`, `/projects`, `/deploys`, `/alerts` and `/security` apply to it. Arivo saves the choice for that chat. If connectivity drops, the bot explains and offers another node.

The panel and reports default to **6 hours**. Available periods are one hour, six hours, one day and one week. Under **Integrations**, set the daily chart period separately for Telegram and Discord. In Telegram you can change the viewing period below the chart while preserving the report setting.

Arivo builds PNG charts from the selected node’s history. Charts use the destination’s display time zone. Weekly charts group readings into 10-minute intervals. On new servers the scale adapts to the available history. Missing readings leave gaps. The offset under each tick in a selected time zone distinguishes repeated hours during clock changes.

Server summaries can include a chart. Disk scans, cleanup previews and maintenance reports use text. If readings are stale, history is too short or the service rejects the picture, the report arrives without the picture or its legend.

<a id="доставка-уведомлений"></a>

### Notification delivery

Starting in 0.20.0-rc.3, each destination has a separate **Message language** and **Message time zone**. The settings apply to new messages and charts. Existing destinations keep **Original times (UTC or MSK)** after the upgrade. For example, SSH alerts use UTC and daily summaries use Moscow time. Changing the display zone leaves **Time · MSK** under **Integrations → Alerts** and each job’s schedule unchanged.

1. Open **Integrations**, select the destination and open **Settings**. Choose a language and a zone such as `Europe/Moscow`. The preview shows the local time and UTC offset without sending anything.
2. Save the settings and reopen the same destination to verify the choice. Other destinations keep their own settings. [Example with four destinations](languages.md).
3. For an end-to-end check, use a test destination you control. **Send test** contacts the saved recipient after confirmation. Compare the time zone in the received message with the saved choice. Then check **Log → Deliveries**. Retrying a queued message preserves its original text, language and time.

Each channel has its own queue. A slow webhook leaves other channels unaffected. Expand a delivery history entry to read its text and retry a failed delivery. If you add a recipient while a threshold is exceeded, that recipient gets a warning on the next confirmed high reading. Existing recipients get no duplicate.

If a queue is full when a job or rule finishes, check the operation result and **Log → Events**. The log identifies the affected channels. A delivery warning leaves the action’s result intact. Check that result before deciding whether the action itself needs to run again.

An availability alert identifies the monitored server, site and time. On recovery it shows the duration if measurements were continuous. The panel log retains the IDs of both the target and the observer. The external alert omits the observer’s identity.

After restart, the panel resumes reading error and deployment history from the last processed event for each recipient and server, as long as that server retains the events. New subscriptions start from the current end of the journal. For remote servers, the panel identifies that point on the first successful read after subscription.

An Arivo update message names the server when known and shows the installed and available panel versions, or says that an update is available for agents. A verified official check can include the release link and up to two items from the signed notes for that exact version in the destination language. Review the selected nodes in **Overview → Quick actions → Update Arivo**. The check installs nothing.

Software checks and update rules show up to eight offers, with important packages first. For an instance, distinguish a new tag from a changed image under the same tag. Open **Maintenance → Updates** for the full list. A catalog notice includes the revision and up to eight changed template IDs. Select **New catalog available** under **Projects → Templates** to review them.

**Detected** shows when the panel first recorded the available update. If a message combines checks made at different times or the original event is missing, Arivo omits that line. A delayed delivery keeps the original detection time when available.

If a queue fills during a version check, the next check queues a still-available update only for missed recipients. For a missed one-off rule report, check the log. When a scheduled check and a general scan find the same panel version or template catalog revision, each recipient sees one message. Arivo tracks agent and catalog notifications per server.

If an instance image check fails, the panel waits for a successful check before retrying delivery. A replacement recipient never receives the previous recipient’s messages.

**Skip** and **Remind me tomorrow** apply to the selected catalog revision. A new revision with the same display label still produces a notification.

If both main and deferred urgent notification queues are full, a summary with the number of missed events arrives when space becomes available. Check the selected server’s event log for details.

- **Email.** Messages include a subject and HTML and plain-text alternatives. Sent status means the SMTP server accepted the message. Retries preserve `Message-ID`.
- **HTTPS webhook.** The JSON body contains `source`, `ts` and `message`. Retries preserve creation time and the `Idempotency-Key` header. Recipients can use this key to avoid processing an event twice. Respond with HTTP 2xx, for example 204 without a body. Arivo retries if the response contains JSON with `ok`, `accepted` or `success` set to `false`. For HTTP 429 and 503 it respects `Retry-After`.

<a id="состояние-сервера-и-расписания"></a>

## Server status and schedules

In **Services → Components**, collect a software snapshot. Open **Maintenance** for version checks and scheduling. Enable incoming HTTP request collection with masked IPs separately under **Log → Requests**.

[Inventory, update center, schedules, notification channels and request log settings](maintenance.md).

**Services → Components → Install** offers permitted system packages. Under **Maintenance → Updates**, agree on a window for OS updates or select apps to update in sequence with verification after each installation. [Steps and API permissions](system-updates.md).

Check vendor advisories and support dates under **Maintenance → Updates → Security**. The instance card shows the contents of a specific image or commit. To check from a different machine, open **Overview → Availability**. [Build contents, events, availability checks and diagnostics](diagnostics.md).

Under **Services → System services**, find out why a systemd service stopped or change autostart and limits. In **Maintenance → Disks and cleanup**, identify growing volumes, schedule measurements and inspect the deletion list. [Services, disk capacity forecasts and safe cleanup](services-storage.md).

Open the infrastructure map or Linux users from **Servers**. On the instance card, choose **Connections** to review dependents. [Map, temporary SSH access and permissions](infrastructure-ssh.md).

<a id="обновление-панели-и-ключи"></a>

### Panel updates and keys

Open **Overview → Quick actions**. The menu groups server tools, keys and updates. Select the view next to the Overview tabs. On a project page, choose the instance beside the project name and check the branch before opening the service. **Update Arivo** focuses **Panel and agents**. **Linux user SSH key** opens the user selection for server sign-in. **Git repository key** opens a single-repository form. **API and MCP keys** automate the panel. Navigation alone creates no key and installs no update. Before configuring, verify the selected server name and permissions.

<a id="что-вернётся-в-работу"></a>

### What will come back online

Open **Maintenance → Updates → System packages** and choose **Reboot server…**. Before confirming, expand **What will come back online**. Clear **Only items needing review** to see everything checked. **Details** opens details. Reopen the summary to recheck after editing settings.

For the panel, agent and selected systemd services, check current state, startup mode and known activation triggers. A running service marked `disabled` may stay stopped after reboot. A stopped service marked `enabled` is configured to start. A timer waits for its due time, a socket for a request. For Docker, check engine startup, container policy and state before shutdown. `always` and `unless-stopped` differ after a manual stop. `on-failure` depends on the exit result and offers no guarantee after reboot.

For limited data or older agents, check autostart on the node itself. An enabled service might start before the database or network is ready. Preview leaves settings intact and never reboots the server. Reboot requires separate confirmation. Once connected again, [verify the new boot and kernel](system-updates.md).

<a id="каталог-и-резервные-копии"></a>

## Catalog and backups

Check the signed catalog under **Projects → Templates → Catalog status**. To update an installed app, open its card. Compare changes, create a backup and test restoration in an isolated network.

[Catalog and app updates](catalog.md) · [Backups and restore](backups.md).

<a id="внешние-сервисы"></a>

## External services

In the list, [find a container](services-storage.md#find-a-container-and-open-its-log) by port or image. Start is available only for created or exited containers. Diagnose containers that are restarting, paused, being removed or unhealthy. If the ID or phase changed since opening the card, refresh and reselect the target.

Manual container restart permission belongs to a full Docker ID. Review and reissue these permissions as needed after upgrading. Automatic Docker startup requires management of that particular container, local `auto-restart` capability and a separately confirmed rule.

On the container card choose **Log retention** to see effective Docker settings and where to change them. See [Docker and Compose log rotation](deploy.md#docker-and-compose-log-rotation).

Arivo automatically discovers running and stopped containers and loaded systemd services. For a service open **Services → … → Service settings → Resource access**. The owner chooses **View only**, **Restart only** or **Management**. The narrow Docker mode permits only restarting a running container with the approved ID. It excludes stopping, image replacement, route configuration and automatic startup. Node and user permissions further restrict access. Review dependent routes and rules before revoking. Load history is independent of this grant. Critical system services and the panel itself have restricted controls.

- **Start and stop.** Use the service menu or card. If another tool recreates a container under the same name, grant management again.
- **Check for updates.** Arivo compares the running image with the local tag or a manifest in an accessible registry. For custom builds, build a new version with the same tag. Checking never restarts the container or downloads layers. An image pinned by digest tracks no other versions.
- **External Compose.** By default only the selected container updates. **Check Compose project** shows group membership. Installation requires permission on every container. Arivo replaces only changed images, using current settings from Docker. The panel neither runs third-party Compose files nor creates services absent from Docker.

> [!IMPORTANT]
> Back up data before replacement. Updating recreates the container with its existing volumes, ports and settings. Files in the writable container layer may be lost. If the new version fails to start, Arivo tries to restore the previous container. This cannot reverse data migrations in volumes. Use the original tool to update privileged containers, temporary containers with `--rm` and Swarm services.

<a id="связать-внешний-compose"></a>

### Link external Compose

1. Select the server and open **Services → Containers → Group by project**. Expand the group and select **Manage in Arivo**. Linking requires owner access and local `compose-link` permission. The agent must allow management.
2. Select **Compare files**. The executor checks the entire group, including stopped replicas. Opening the main list never reads YAML or environment files. For unavailable paths, specify an [allowed source](deploy.md#external-compose-source). You can copy a summary without variable values.
3. Compare project and server names, service and container counts, full IDs, ports and actual storage. Leave the project under observation on mismatch. For example, a new physical volume may be empty even if the short name in the file is unchanged.
4. Choose **Link without restarting**. Only the record on the selected Arivo node changes. Linking performs no start, stop, image change, download, build, label or file edit. It preserves prior permissions and creates no automatic deployments.
5. If the response goes missing, open **Projects** on the same server. The link in the container group leads to the same card marked **Linked, started externally**. Reconcile again before editing. A replacement container, file, network or volume invalidates the plan.

After confirmation, **Unlink without stopping** removes the link and its draft. The project, files and independently granted permissions remain. Stopping, deleting an app and cleaning disk space are separate operations. After changing the group with the original tool, reconcile its new state before linking again.

<a id="обновление-и-восстановление"></a>

## Update and recovery

**About → Update Arivo · panel and agents** shows the installed version, channel and [change history](../CHANGELOG.md). A stable installation defaults to stable versions. A prerelease installed through a release link stays pinned to that version. Choose **Prereleases** to follow newer previews. The panel checks available versions. Neither a channel change nor a daily check starts installation.

Select nodes and confirm an exact version. Prereleases are marked and may be unstable. Arivo updates the panel first, then agents one at a time. Before switching it verifies package source, signature, platform and version again. History has a separate signature. Missing descriptions leave binary verification available. If a new version fails to start, Arivo restores the previous build and stops the queue.

Channel selection arrived in 0.11.0. For the first upgrade from an older version, use the signed installer for the desired [prerelease](https://github.com/Rabb1tof/arivo/releases). Select your existing role and launch mode. Agents older than 0.11.0 also need an initial upgrade through the installer. Switching to stable keeps a newer installed version. [Details and API examples](release-channels.md).

| Task | Command on the server |
| --- | --- |
| Check the service | `systemctl status arivo` |
| Show recent entries | `sudo journalctl -u arivo -n 100 --no-pager` |
| Get a fresh code before owner registration | `sudo arivo setup-code` |
| Replace sign-in methods after losing access | `sudo arivo setup-code --recover` |
| Check the signed channel | `sudo arivo update check` |
| Install a signed update on this machine | `sudo arivo update` |
| Show update status | `sudo arivo update status` |
| Show server permissions | `sudo arivo settings --show` |
| Change local permissions | `sudo arivo settings` |
| Restore a compatible version with current permissions and tasks | `sudo arivo rollback` |
| Check for leftovers after interrupted removal | `sudo arivo removals` |

Manual rollback preserves the current database and agent registration. Unknown compatibility stops it before restart. Installing through the installer rules out rollback to an older bundle that would skip the most recent version. Protect backups of `/etc/arivo`, `/var/lib/arivo` and `/var/lib/arivo-executor`. These directories contain secrets. After an interrupted launch or removal, see the [recovery procedure](deploy-recovery.md).

On startup and after losing an operation result, the panel reconciles instance records with executor manifests. On write failure, first check free space and refresh the project list. A separate executor record confirms deletion. App rollback preserves current domains and IP publication mode. If the previous version lacks support, rollback stops before switching.

Cleanup removes the internal Arivo tags of old or incomplete builds when image IDs are verified. Original user tags and volumes remain. Older Compose builds may lack recorded IDs. In that case their tags stay intact.

<a id="удаление"></a>

## Removal

> [!WARNING]
> By default, removal deletes **the panel or agent, all Arivo apps on this server and their data**, including managed Compose volumes. It also deletes settings, history, keys and local panel backups. Copy everything you need first.

On version 0.1.1 or later run `sudo arivo uninstall`. Add `--dry-run` to preview the list or `--keep-apps` to retain apps. To confirm in the terminal, enter `DELETE`.

The equivalent curl commands also work on 0.1.0. Start with a preview.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/uninstall.sh | sh -s -- --dry-run
```

Remove the panel and its apps

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/uninstall.sh | sh
```

Remove the panel and keep the apps

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/uninstall.sh | sh -s -- --keep-apps
```

With `--keep-apps`, Arivo keeps the apps, their routes, launch files, data and project settings including environment variables. Removal disables the Traefik Dashboard and deletes panel and Dashboard routes, [external port grants](proxy.md#authorize-an-external-port) and every Traefik rule that uses those grants. This includes REALITY routes to an external Xray. Save the settings first if you intend to recreate them. The external services keep running.

To remove retained apps later, run the script again without `--keep-apps`. The `--yes` option skips confirmation.

In container mode, removal also deletes the panel container and local base image. Docker stays installed. Granting control over an external service keeps that service separate from the removed project.

Removal affects only the current machine. Uninstall agents separately on other VPSs. Discovered external services, source files under `/srv/arivo/sources`, user images and Docker stay intact. If an unrelated container uses a managed volume, full removal stops before shutting down services.

[← All guides](README.md) · [Home](../README.md)
